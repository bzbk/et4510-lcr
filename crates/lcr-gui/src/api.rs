//! HTTP API of the LCR dashboard.
//!
//! The JSON shapes here are a public contract: the embedded single-page UI in
//! `web/app.js` is written against them and so can be any other client.

use std::convert::Infallible;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use et4510::{
    Aperture, BeepTone, ComparatorChannel, DisplayPage, Equivalent, Et4510, ListMode, ListPoint,
    MainParameter, MaxMinAvg, Reading, SecondaryParameter, Settings, SettingsPatch, Status,
    SweepRequest,
};
use futures::stream::Stream;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio_stream::StreamExt;
use tokio_stream::wrappers::BroadcastStream;

use crate::web;

/// Shared state for every handler.
///
/// The handle is optional: the dashboard starts (and serves its UI plus a clear
/// "instrument not connected" error) even when the USB cable is unplugged or the
/// SSH transport is down, and the supervisor fills it in once the meter answers.
#[derive(Clone)]
pub struct AppState {
    pub handle: Arc<std::sync::RwLock<Option<et4510::DeviceHandle>>>,
    pub version: &'static str,
    pub sweep_busy: Arc<AtomicBool>,
    pub read_only: bool,
}

impl AppState {
    /// Returns the live device handle or a 503 error envelope.
    pub fn device(&self) -> Result<et4510::DeviceHandle, ApiError> {
        self.handle
            .read()
            .ok()
            .and_then(|guard| guard.clone())
            .ok_or_else(|| {
                ApiError::unavailable("仪表未连接：等待 USB 串口 / SSH 链路恢复（后台每 3 秒重试）")
            })
    }

    #[allow(dead_code)]
    pub fn has_device(&self) -> bool {
        self.handle.read().map(|g| g.is_some()).unwrap_or(false)
    }
}

/// Uniform error envelope: `{"ok":false,"error":"…"}`.
#[derive(Debug)]
pub struct ApiError {
    status: StatusCode,
    message: String,
}

impl ApiError {
    fn bad_request(message: impl Into<String>) -> Self {
        Self {
            status: StatusCode::BAD_REQUEST,
            message: message.into(),
        }
    }

    fn internal(message: impl Into<String>) -> Self {
        Self {
            status: StatusCode::INTERNAL_SERVER_ERROR,
            message: message.into(),
        }
    }

    fn conflict(message: impl Into<String>) -> Self {
        Self {
            status: StatusCode::CONFLICT,
            message: message.into(),
        }
    }

    fn forbidden(message: impl Into<String>) -> Self {
        Self {
            status: StatusCode::FORBIDDEN,
            message: message.into(),
        }
    }

    fn unavailable(message: impl Into<String>) -> Self {
        Self {
            status: StatusCode::SERVICE_UNAVAILABLE,
            message: message.into(),
        }
    }
}

impl From<et4510::Error> for ApiError {
    fn from(error: et4510::Error) -> Self {
        match &error {
            et4510::Error::InvalidArgument(_) => ApiError::bad_request(error.to_string()),
            _ => ApiError::internal(error.to_string()),
        }
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let body = json!({"ok": false, "error": self.message});
        (self.status, Json(body)).into_response()
    }
}

type ApiResult = Result<Json<Value>, ApiError>;

fn ok(value: Value) -> ApiResult {
    Ok(Json(value))
}

/// Builds the API router.
pub fn router(state: AppState) -> Router {
    Router::new()
        .route("/api/v1/health", get(health))
        .route("/api/v1/device", get(device))
        .route("/api/v1/status", get(status))
        .route("/api/v1/reading", get(reading))
        .route("/api/v1/stream", get(stream))
        .route("/api/v1/capabilities", get(capabilities))
        .route("/api/v1/settings", post(settings))
        .route("/api/v1/main-parameter", post(main_parameter))
        .route("/api/v1/secondary-parameter", post(secondary_parameter))
        .route("/api/v1/equivalent", post(equivalent))
        .route("/api/v1/frequency", post(frequency))
        .route("/api/v1/level", post(level))
        .route("/api/v1/bias", post(bias))
        .route("/api/v1/aperture", post(aperture))
        .route("/api/v1/range", post(range))
        .route("/api/v1/deviation", post(deviation))
        .route("/api/v1/max-min-avg", post(max_min_avg))
        .route("/api/v1/display-page", post(display_page))
        .route("/api/v1/comparator", post(comparator))
        .route("/api/v1/list", post(list))
        .route("/api/v1/beep", post(beep))
        .route("/api/v1/trigger", post(trigger))
        .route("/api/v1/remote", post(remote))
        .route("/api/v1/correction", post(correction))
        .route("/api/v1/sweep", post(sweep))
        .route("/api/v1/sweep/stream", post(sweep_stream))
        .route("/api/v1/raw", post(raw))
        .route("/api/v1/scpi", post(scpi))
        .route("/", get(index))
        .route("/{*path}", get(static_file))
        .with_state(state)
}

// ---------------------------------------------------------------------------
// static assets
// ---------------------------------------------------------------------------

async fn index() -> impl IntoResponse {
    static_body(web::INDEX, "text/html; charset=utf-8")
}

async fn static_file(Path(path): Path<String>) -> Response {
    match web::lookup(&path) {
        Some((body, content_type)) => static_body(body, content_type),
        None => (StatusCode::NOT_FOUND, "not found").into_response(),
    }
}

fn static_body(body: &'static str, content_type: &'static str) -> Response {
    let mut response = body.into_response();
    response.headers_mut().insert(
        axum::http::header::CONTENT_TYPE,
        axum::http::HeaderValue::from_static(content_type),
    );
    response.headers_mut().insert(
        axum::http::header::CACHE_CONTROL,
        axum::http::HeaderValue::from_static("no-cache"),
    );
    response
}

// ---------------------------------------------------------------------------
// read endpoints
// ---------------------------------------------------------------------------

async fn health(State(state): State<AppState>) -> ApiResult {
    // Always answers 200: clients use it to distinguish "dashboard down" from
    // "dashboard up, meter unplugged".
    if let Ok(handle) = state.device() {
        return ok(json!({
            "ok": true,
            "version": state.version,
            "uptime_s": handle.uptime().as_secs_f64(),
            "connected": handle.is_connected(),
            "simulated": handle.is_simulated(),
            "waiting_for_device": false,
            "rate_hz": handle.rate_hz(),
            "rate_target_hz": handle.rate_target_hz(),
        }));
    }
    ok(json!({
        "ok": true,
        "version": state.version,
        "uptime_s": 0.0,
        "connected": false,
        "simulated": false,
        "waiting_for_device": true,
        "rate_hz": 0.0,
        "rate_target_hz": 0.0,
    }))
}

async fn device(State(state): State<AppState>) -> ApiResult {
    let info = state
        .device()?
        .call(|d: &mut Et4510| d.info())
        .await
        .map_err(ApiError::from)?;
    let status = state.device()?.last_status();
    let transport = status
        .as_ref()
        .and_then(|s| s.transport.clone())
        .unwrap_or_else(|| "unknown".to_string());
    ok(json!({
        "ok": true,
        "device": {
            "manufacturer": info.manufacturer,
            "model": info.model,
            "firmware": info.firmware,
            "hardware": info.hardware,
            "serial": info.serial,
            "transport": transport,
            "simulated": state.device()?.is_simulated(),
            "connected": state.device()?.is_connected(),
        }
    }))
}

async fn status(State(state): State<AppState>) -> ApiResult {
    // Serve the cached snapshot; the actor refreshes it every few seconds and a
    // dashboard refresh should never hammer the serial link.
    if let Some(status) = state.device()?.last_status() {
        return ok(serde_json::to_value(status).map_err(|e| ApiError::internal(e.to_string()))?);
    }
    let status = state
        .device()?
        .call(|d| d.snapshot())
        .await
        .map_err(ApiError::from)?;
    ok(serde_json::to_value(status).map_err(|e| ApiError::internal(e.to_string()))?)
}

async fn reading(State(state): State<AppState>) -> ApiResult {
    let settings = state
        .device()?
        .last_status()
        .map(|s| s.settings)
        .unwrap_or_default();
    let reading = state
        .device()?
        .call(move |d| d.reading(&settings))
        .await
        .map_err(ApiError::from)?;
    ok(json!({"ok": true, "reading": reading}))
}

async fn capabilities(State(state): State<AppState>) -> ApiResult {
    let commands: Vec<Value> = et4510::COMMAND_DOCS
        .iter()
        .map(|c| json!({"name": c.name, "scpi": c.scpi, "description": c.description}))
        .collect();
    ok(json!({
        "ok": true,
        "simulated": state.device()?.is_simulated(),
        "read_only": state.read_only,
        "limits": et4510::Limits::default(),
        "features": {"sweep": true, "list": true, "comparator": true, "correction": true},
        "commands": commands,
    }))
}

/// Server-sent events: live readings plus the occasional status frame.
async fn stream(
    State(state): State<AppState>,
) -> Result<Sse<impl Stream<Item = Result<Event, Infallible>>>, ApiError> {
    let receiver = state.device()?.subscribe();
    let stream = BroadcastStream::new(receiver).filter_map(|message| {
        let event = match message {
            Ok(et4510::Event::Reading(reading)) => {
                Some(("reading", serde_json::to_string(&reading).ok()))
            }
            Ok(et4510::Event::Status(status)) => {
                Some(("status", serde_json::to_string(&status).ok()))
            }
            Ok(et4510::Event::Error(message)) => Some((
                "error",
                Some(json!({"ok": false, "error": message}).to_string()),
            )),
            Ok(et4510::Event::SweepProgress { done, total, point }) => Some((
                "sweep",
                Some(json!({"done": done, "total": total, "point": point}).to_string()),
            )),
            Ok(et4510::Event::SweepDone(result)) => Some((
                "sweep_done",
                Some(serde_json::to_string(&result).unwrap_or_else(|_| "null".to_string())),
            )),
            Err(_) => None,
        };
        event.map(|(name, data)| {
            Ok::<_, Infallible>(Event::default().event(name).data(data.unwrap_or_default()))
        })
    });
    Ok(Sse::new(stream).keep_alive(
        KeepAlive::new()
            .interval(Duration::from_secs(15))
            .text("keepalive"),
    ))
}

// ---------------------------------------------------------------------------
// write endpoints
// ---------------------------------------------------------------------------

fn ensure_writable(state: &AppState) -> Result<(), ApiError> {
    if state.read_only {
        return Err(ApiError::forbidden("server started in read-only mode"));
    }
    Ok(())
}

async fn apply_and_status<F>(state: &AppState, f: F) -> ApiResult
where
    F: FnOnce(&mut Et4510) -> et4510::Result<()> + Send + 'static,
{
    state.device()?.call(f).await.map_err(ApiError::from)?;
    let status = state
        .device()?
        .call(|d| d.snapshot())
        .await
        .map_err(ApiError::from)?;
    ok(json!({"ok": true, "status": status}))
}

async fn settings(State(state): State<AppState>, Json(patch): Json<SettingsPatch>) -> ApiResult {
    ensure_writable(&state)?;
    let applied = state
        .device()?
        .call(move |d| d.apply_patch(&patch))
        .await
        .map_err(ApiError::from)?;
    let status = state
        .device()?
        .call(|d| d.snapshot())
        .await
        .map_err(ApiError::from)?;
    ok(json!({"ok": true, "applied": applied, "status": status}))
}

#[derive(Debug, Deserialize)]
struct ValueBody<T> {
    value: T,
}

async fn main_parameter(
    State(state): State<AppState>,
    Json(body): Json<ValueBody<MainParameter>>,
) -> ApiResult {
    ensure_writable(&state)?;
    let value = body.value;
    apply_and_status(&state, move |d| d.set_main_parameter(value)).await
}

async fn secondary_parameter(
    State(state): State<AppState>,
    Json(body): Json<ValueBody<SecondaryParameter>>,
) -> ApiResult {
    ensure_writable(&state)?;
    let value = body.value;
    apply_and_status(&state, move |d| d.set_secondary_parameter(value)).await
}

async fn equivalent(
    State(state): State<AppState>,
    Json(body): Json<ValueBody<Equivalent>>,
) -> ApiResult {
    ensure_writable(&state)?;
    let value = body.value;
    apply_and_status(&state, move |d| d.set_equivalent(value)).await
}

#[derive(Debug, Deserialize)]
struct FrequencyBody {
    hz: f64,
}

async fn frequency(State(state): State<AppState>, Json(body): Json<FrequencyBody>) -> ApiResult {
    ensure_writable(&state)?;
    apply_and_status(&state, move |d| d.set_frequency_hz(body.hz)).await
}

#[derive(Debug, Deserialize)]
struct LevelBody {
    mv: f64,
}

async fn level(State(state): State<AppState>, Json(body): Json<LevelBody>) -> ApiResult {
    ensure_writable(&state)?;
    apply_and_status(&state, move |d| d.set_level_mv(body.mv)).await
}

async fn bias(State(state): State<AppState>, Json(body): Json<LevelBody>) -> ApiResult {
    ensure_writable(&state)?;
    apply_and_status(&state, move |d| d.set_bias_mv(body.mv)).await
}

async fn aperture(
    State(state): State<AppState>,
    Json(body): Json<ValueBody<Aperture>>,
) -> ApiResult {
    ensure_writable(&state)?;
    let value = body.value;
    apply_and_status(&state, move |d| d.set_aperture(value)).await
}

#[derive(Debug, Deserialize)]
struct BoolBody {
    #[serde(alias = "on", alias = "enabled", alias = "value")]
    auto: bool,
}

async fn range(State(state): State<AppState>, Json(body): Json<BoolBody>) -> ApiResult {
    ensure_writable(&state)?;
    let auto = body.auto;
    apply_and_status(&state, move |d| d.set_range_auto(auto)).await
}

async fn deviation(State(state): State<AppState>, Json(body): Json<BoolBody>) -> ApiResult {
    ensure_writable(&state)?;
    let on = body.auto;
    apply_and_status(&state, move |d| d.set_deviation_mode(on)).await
}

async fn max_min_avg(
    State(state): State<AppState>,
    Json(body): Json<ValueBody<MaxMinAvg>>,
) -> ApiResult {
    ensure_writable(&state)?;
    let value = body.value;
    apply_and_status(&state, move |d| d.set_max_min_avg(value)).await
}

async fn display_page(
    State(state): State<AppState>,
    Json(body): Json<ValueBody<DisplayPage>>,
) -> ApiResult {
    ensure_writable(&state)?;
    let value = body.value;
    apply_and_status(&state, move |d| d.set_display_page(value)).await
}

#[derive(Debug, Deserialize)]
struct ComparatorBody {
    #[serde(default)]
    on: Option<bool>,
    #[serde(default)]
    nominal: Option<f64>,
    #[serde(default)]
    tolerances: Option<std::collections::BTreeMap<ComparatorChannel, Option<f64>>>,
}

async fn comparator(State(state): State<AppState>, Json(body): Json<ComparatorBody>) -> ApiResult {
    ensure_writable(&state)?;
    let (state_json, bin) = state
        .device()?
        .call(move |d| {
            if let Some(on) = body.on {
                d.set_comparator_on(on)?;
            }
            if let Some(nominal) = body.nominal {
                if nominal != 0.0 {
                    d.set_comparator_nominal(nominal)?;
                }
            }
            if let Some(tolerances) = body.tolerances {
                for (channel, value) in tolerances {
                    match value {
                        Some(pct) => d.set_comparator_tolerance(channel, pct)?,
                        None => d.clear_comparator_tolerance(channel)?,
                    }
                }
            }
            let mut result = et4510::ComparatorState {
                nominal: d.comparator_nominal()?,
                ..et4510::ComparatorState::default()
            };
            for channel in ComparatorChannel::all() {
                result
                    .tolerances
                    .insert(*channel, d.comparator_tolerance(*channel)?);
            }
            let bin = d.comparator_bin()?;
            Ok((result, bin))
        })
        .await
        .map_err(ApiError::from)?;
    let mut value =
        serde_json::to_value(&state_json).map_err(|e| ApiError::internal(e.to_string()))?;
    if let Some(object) = value.as_object_mut() {
        object.insert("bin".into(), json!(bin.map(|b| b.label())));
    }
    ok(json!({"ok": true, "comparator": value}))
}

#[derive(Debug, Deserialize)]
struct ListBody {
    #[serde(default)]
    enabled: Option<bool>,
    #[serde(default)]
    mode: Option<ListMode>,
    #[serde(default)]
    points: Option<Vec<ListPoint>>,
}

async fn list(State(state): State<AppState>, Json(body): Json<ListBody>) -> ApiResult {
    ensure_writable(&state)?;
    let points = state
        .device()?
        .call(move |d| {
            if let Some(enabled) = body.enabled {
                d.set_list_enabled(enabled)?;
            }
            if let Some(mode) = body.mode {
                d.set_list_mode(mode)?;
            }
            if let Some(points) = body.points {
                for point in &points {
                    d.set_list_point(point)?;
                }
            }
            let was_on = d.list_enabled()?;
            if !was_on {
                d.set_list_enabled(true)?;
            }
            let result = d.list_points();
            if !was_on {
                let _ = d.set_list_enabled(false);
            }
            result
        })
        .await
        .map_err(ApiError::from)?;
    ok(json!({"ok": true, "list": points}))
}

#[derive(Debug, Deserialize)]
struct BeepBody {
    #[serde(default)]
    tone: Option<BeepTone>,
    #[serde(default)]
    target: Option<String>,
    #[serde(default)]
    on: Option<bool>,
    #[serde(default)]
    beep_now: Option<bool>,
}

async fn beep(State(state): State<AppState>, Json(body): Json<BeepBody>) -> ApiResult {
    ensure_writable(&state)?;
    let (beeper_on, pass, fail) = state
        .device()?
        .call(move |d| {
            if let Some(on) = body.on {
                d.set_beeper_on(on)?;
            }
            if let Some(tone) = body.tone {
                match body.target.as_deref() {
                    Some("fail") => d.set_beep_fail(tone)?,
                    _ => d.set_beep_pass(tone)?,
                }
            }
            if body.beep_now.unwrap_or(false) {
                d.beep()?;
            }
            Ok((d.beeper_on()?, d.beep_pass()?, d.beep_fail()?))
        })
        .await
        .map_err(ApiError::from)?;
    ok(json!({
        "ok": true,
        "beeper_on": beeper_on,
        "beep_pass": pass,
        "beep_fail": fail,
    }))
}

async fn trigger(State(state): State<AppState>) -> ApiResult {
    ensure_writable(&state)?;
    state
        .device()?
        .call(|d| d.trigger())
        .await
        .map_err(ApiError::from)?;
    ok(json!({"ok": true, "triggered": true}))
}

#[derive(Debug, Deserialize)]
struct RemoteBody {
    remote: bool,
}

async fn remote(State(state): State<AppState>, Json(body): Json<RemoteBody>) -> ApiResult {
    ensure_writable(&state)?;
    let remote = body.remote;
    apply_and_status(&state, move |d| if remote { d.remote() } else { d.local() }).await
}

#[derive(Debug, Deserialize)]
struct CorrectionBody {
    #[serde(default)]
    kind: Option<String>,
}

async fn correction(State(state): State<AppState>, Json(body): Json<CorrectionBody>) -> ApiResult {
    ensure_writable(&state)?;
    let kind = body.kind.unwrap_or_else(|| "open".into());
    if !matches!(kind.as_str(), "open" | "short") {
        return Err(ApiError::bad_request("kind must be \"open\" or \"short\""));
    }
    state
        .device()?
        .call_with_timeout(Duration::from_secs(180), |d| d.execute_correction())
        .await
        .map_err(ApiError::from)?;
    ok(json!({
        "ok": true,
        "message": format!(
            "CORRection:EXECute sent (requested {kind} correction). The firmware stores one correction set for all frequency points, so check the result with a known-good part."
        )
    }))
}

async fn sweep(State(state): State<AppState>, Json(request): Json<SweepRequest>) -> ApiResult {
    ensure_writable(&state)?;
    request
        .validate()
        .map_err(|e| ApiError::bad_request(e.to_string()))?;
    if state
        .sweep_busy
        .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
        .is_err()
    {
        return Err(ApiError::conflict("a sweep is already running"));
    }
    let result = state.device()?.sweep(request).await;
    state.sweep_busy.store(false, Ordering::SeqCst);
    let result = result.map_err(ApiError::from)?;
    ok(json!({"ok": true, "sweep": result}))
}

async fn sweep_stream(
    State(state): State<AppState>,
    Json(request): Json<SweepRequest>,
) -> Result<Sse<impl Stream<Item = Result<Event, Infallible>>>, ApiError> {
    ensure_writable(&state)?;
    request
        .validate()
        .map_err(|e| ApiError::bad_request(e.to_string()))?;
    if state
        .sweep_busy
        .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
        .is_err()
    {
        return Err(ApiError::conflict("a sweep is already running"));
    }
    let handle = state.device()?.clone();
    let busy = Arc::clone(&state.sweep_busy);
    let receiver = handle.subscribe();
    tokio::spawn(async move {
        let result = handle.sweep(request).await;
        if let Err(e) = &result {
            handle.broadcast(et4510::Event::Error(e.to_string()));
        }
        busy.store(false, Ordering::SeqCst);
    });

    // Forward the sweep frames until `sweep_done`.
    let stream = BroadcastStream::new(receiver).filter_map(|message| {
        let event = match message {
            Ok(et4510::Event::SweepProgress { done, total, point }) => Some((
                "sweep",
                Some(json!({"done": done, "total": total, "point": point}).to_string()),
            )),
            Ok(et4510::Event::SweepDone(result)) => Some((
                "sweep_done",
                Some(serde_json::to_string(&result).unwrap_or_else(|_| "null".to_string())),
            )),
            Ok(et4510::Event::Error(message)) => Some((
                "error",
                Some(json!({"ok": false, "error": message}).to_string()),
            )),
            _ => None,
        };
        event.map(|(name, data)| {
            Ok::<_, Infallible>(Event::default().event(name).data(data.unwrap_or_default()))
        })
    });
    Ok(Sse::new(stream).keep_alive(KeepAlive::new().interval(Duration::from_secs(15))))
}

#[derive(Debug, Deserialize)]
struct RawBody {
    command: String,
}

async fn raw(State(state): State<AppState>, Json(body): Json<RawBody>) -> ApiResult {
    ensure_writable(&state)?;
    let reply = state
        .device()?
        .call(move |d| d.raw(&body.command))
        .await
        .map_err(ApiError::from)?;
    ok(json!({
        "ok": true,
        "reply": reply.reply,
        "elapsed_ms": reply.elapsed_ms,
    }))
}

#[derive(Debug, Deserialize)]
struct ScpiBody {
    command: String,
}

/// Byte-exact SCPI passthrough used by other processes (the MCP server) so that
/// only this dashboard ever opens the serial port.
async fn scpi(State(state): State<AppState>, Json(body): Json<ScpiBody>) -> ApiResult {
    ensure_writable(&state)?;
    if body.command.trim().is_empty() {
        return Err(ApiError::bad_request("command must not be empty"));
    }
    if body.command.len() > 256 {
        return Err(ApiError::bad_request("command too long"));
    }
    let exchange = state
        .device()?
        .call(move |d| d.exchange_bytes(&body.command))
        .await
        .map_err(ApiError::from)?;
    let mut hex = String::with_capacity(exchange.bytes.len() * 2);
    for byte in &exchange.bytes {
        hex.push_str(&format!("{byte:02x}"));
    }
    ok(json!({
        "ok": true,
        "hex": hex,
        "text": String::from_utf8_lossy(&exchange.bytes),
        "elapsed_ms": exchange.elapsed_ms,
    }))
}

/// Compile-time helper so `Reading`, `Status`, `Settings` stay referenced even
/// when only used through `serde_json::to_value`.
#[allow(dead_code)]
fn _assert_serialisable(_: &Reading, _: &Status, _: &Settings) {}

/// Serialises any value for tests.
#[allow(dead_code)]
pub fn to_json<T: Serialize>(value: &T) -> Value {
    serde_json::to_value(value).unwrap_or(Value::Null)
}

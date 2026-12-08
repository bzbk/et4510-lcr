//! Implementations of the MCP tools.

use std::time::Duration;

use et4510::{
    Aperture, BeepTone, ComparatorChannel, DisplayPage, Et4510, ListMode, ListPoint, MainParameter,
    MaxMinAvg, SecondaryParameter, SettingsPatch, SweepRequest, TriggerSource,
};
use serde_json::{Value, json};

use crate::jsonrpc::RpcError;

/// Everything a tool needs to talk to the instrument.
pub struct Ctx {
    pub handle: et4510::DeviceHandle,
    pub read_only: bool,
    pub version: &'static str,
}

type ToolResult = Result<Value, RpcError>;

fn to_rpc(e: et4510::Error) -> RpcError {
    RpcError::internal(e.to_string())
}

fn text_result(value: Value) -> Value {
    let text = serde_json::to_string_pretty(&value).unwrap_or_else(|_| value.to_string());
    json!({"content": [{"type": "text", "text": text}]})
}

fn json_arg(args: &Value, key: &str) -> Option<Value> {
    args.get(key).cloned().filter(|v| !v.is_null())
}

fn number_arg(args: &Value, key: &str) -> Result<Option<f64>, RpcError> {
    match json_arg(args, key) {
        None => Ok(None),
        Some(v) => v
            .as_f64()
            .map(Some)
            .ok_or_else(|| RpcError::invalid_params(format!("{key} must be a number"))),
    }
}

fn bool_arg(args: &Value, key: &str) -> Result<Option<bool>, RpcError> {
    match json_arg(args, key) {
        None => Ok(None),
        Some(v) => v
            .as_bool()
            .map(Some)
            .ok_or_else(|| RpcError::invalid_params(format!("{key} must be a boolean"))),
    }
}

fn string_arg(args: &Value, key: &str) -> Result<Option<String>, RpcError> {
    match json_arg(args, key) {
        None => Ok(None),
        Some(v) => v
            .as_str()
            .map(|s| Some(s.to_string()))
            .ok_or_else(|| RpcError::invalid_params(format!("{key} must be a string"))),
    }
}

fn enum_arg<T>(args: &Value, key: &str) -> Result<Option<T>, RpcError>
where
    T: serde::de::DeserializeOwned,
{
    match json_arg(args, key) {
        None => Ok(None),
        Some(v) => serde_json::from_value(v)
            .map(Some)
            .map_err(|e| RpcError::invalid_params(format!("{key}: {e}"))),
    }
}

fn guard(ctx: &Ctx, read_only_tool: bool) -> Result<(), RpcError> {
    if ctx.read_only && !read_only_tool {
        return Err(RpcError::invalid_params(
            "server started with --read-only; this tool is not available",
        ));
    }
    Ok(())
}

/// Dispatches one tool call.
pub async fn call(ctx: &Ctx, name: &str, args: &Value) -> ToolResult {
    let result = match name {
        "lcr_identify" => identify(ctx).await,
        "lcr_status" => status(ctx).await,
        "lcr_read" => read(ctx).await,
        "lcr_capture" => capture(ctx, args).await,
        "lcr_configure" => configure(ctx, args).await,
        "lcr_set_frequency" => set_frequency(ctx, args).await,
        "lcr_set_level" => set_level(ctx, args).await,
        "lcr_set_bias" => set_bias(ctx, args).await,
        "lcr_set_function" => set_function(ctx, args).await,
        "lcr_set_aperture" => set_aperture(ctx, args).await,
        "lcr_set_range" => set_range(ctx, args).await,
        "lcr_set_display_page" => set_display_page(ctx, args).await,
        "lcr_trigger" => trigger(ctx).await,
        "lcr_comparator" => comparator(ctx, args).await,
        "lcr_comparator_bin" => comparator_bin(ctx).await,
        "lcr_list_get" => list_get(ctx).await,
        "lcr_list_set" => list_set(ctx, args).await,
        "lcr_sweep" => sweep(ctx, args).await,
        "lcr_correction" => correction(ctx, args).await,
        "lcr_beeper" => beeper(ctx, args).await,
        "lcr_remote" => remote(ctx, args).await,
        "lcr_raw" => raw(ctx, args).await,
        "lcr_capabilities" => capabilities(ctx).await,
        other => Err(RpcError::invalid_params(format!("unknown tool {other}"))),
    };
    result.map(text_result)
}

async fn identify(ctx: &Ctx) -> ToolResult {
    let info = ctx
        .handle
        .call(|d: &mut Et4510| d.info())
        .await
        .map_err(to_rpc)?;
    let (connected, simulated, rate, rate_target, readings) = {
        let shared = ctx.handle.shared();
        let s = shared.read().unwrap();
        (
            s.connected,
            s.simulated,
            s.rate_hz,
            s.rate_target_hz,
            s.readings_total,
        )
    };
    Ok(json!({
        "ok": true,
        "device": info,
        "transport": ctx.handle.last_status().and_then(|s| s.transport).unwrap_or_default(),
        "connected": connected,
        "simulated": simulated,
        "rate_hz": rate,
        "rate_target_hz": rate_target,
        "readings": readings,
        "server_version": ctx.version,
    }))
}

async fn status(ctx: &Ctx) -> ToolResult {
    let status = ctx.handle.call(|d| d.snapshot()).await.map_err(to_rpc)?;
    Ok(json!({"ok": true, "status": status}))
}

async fn read(ctx: &Ctx) -> ToolResult {
    let settings = ctx
        .handle
        .last_status()
        .map(|s| s.settings)
        .unwrap_or_default();
    let reading = ctx
        .handle
        .call(move |d| d.reading(&settings))
        .await
        .map_err(to_rpc)?;
    Ok(json!({
        "ok": true,
        "reading": {
            "primary": reading.primary,
            "secondary": reading.secondary,
            "raw": reading.raw,
            "formatted": reading.formatted,
            "mode": reading.mode,
            "timestamp": reading.timestamp,
        }
    }))
}

async fn capture(ctx: &Ctx, args: &Value) -> ToolResult {
    let duration_s = number_arg(args, "duration_s")?
        .unwrap_or(2.0)
        .clamp(0.2, 60.0);
    let interval_ms = number_arg(args, "interval_ms")?
        .unwrap_or(200.0)
        .clamp(20.0, 2000.0);
    let settings = ctx
        .handle
        .last_status()
        .map(|s| s.settings)
        .unwrap_or_default();
    let samples = ((duration_s * 1000.0) / interval_ms).round().max(1.0) as usize;
    let mut collected = Vec::with_capacity(samples);
    for index in 0..samples {
        if index > 0 {
            tokio::time::sleep(Duration::from_millis(interval_ms as u64)).await;
        }
        let reading = ctx
            .handle
            .call({
                let settings = settings.clone();
                move |d| d.reading(&settings)
            })
            .await
            .map_err(to_rpc)?;
        collected.push(reading);
    }
    let primary: Vec<f64> = collected
        .iter()
        .filter_map(|r| r.primary.base_value())
        .filter(|v| v.is_finite())
        .collect();
    let stats = if primary.is_empty() {
        Value::Null
    } else {
        let n = primary.len() as f64;
        let mean = primary.iter().sum::<f64>() / n;
        let variance = primary.iter().map(|v| (v - mean).powi(2)).sum::<f64>() / n;
        let min = primary.iter().cloned().fold(f64::INFINITY, f64::min);
        let max = primary.iter().cloned().fold(f64::NEG_INFINITY, f64::max);
        json!({
            "count": primary.len(),
            "primary_min": min,
            "primary_max": max,
            "primary_mean": mean,
            "primary_stddev": variance.sqrt(),
            "primary_unit": collected[0].primary.unit,
        })
    };
    Ok(json!({
        "ok": true,
        "requested_samples": samples,
        "interval_ms": interval_ms,
        "duration_s": duration_s,
        "statistics": stats,
        "samples": collected
            .iter()
            .map(|r| json!({
                "t": r.timestamp,
                "primary": r.primary.base_value(),
                "secondary": r.secondary.base_value(),
                "text": r.formatted,
            }))
            .collect::<Vec<_>>(),
    }))
}

async fn configure(ctx: &Ctx, args: &Value) -> ToolResult {
    guard(ctx, false)?;
    let patch: SettingsPatch = serde_json::from_value(args.clone())
        .map_err(|e| RpcError::invalid_params(format!("invalid settings: {e}")))?;
    let applied = ctx
        .handle
        .call(move |d| d.apply_patch(&patch))
        .await
        .map_err(to_rpc)?;
    let status = ctx.handle.call(|d| d.snapshot()).await.map_err(to_rpc)?;
    Ok(json!({"ok": true, "applied": applied, "settings": status.settings}))
}

async fn set_frequency(ctx: &Ctx, args: &Value) -> ToolResult {
    guard(ctx, false)?;
    let hz = number_arg(args, "hz")?.ok_or_else(|| RpcError::invalid_params("hz is required"))?;
    let value = ctx
        .handle
        .call(move |d| {
            d.set_frequency_hz(hz)?;
            d.frequency_hz()
        })
        .await
        .map_err(to_rpc)?;
    Ok(json!({"ok": true, "frequency_hz": value}))
}

async fn set_level(ctx: &Ctx, args: &Value) -> ToolResult {
    guard(ctx, false)?;
    let mv = number_arg(args, "mv")?.ok_or_else(|| RpcError::invalid_params("mv is required"))?;
    let value = ctx
        .handle
        .call(move |d| {
            d.set_level_mv(mv)?;
            d.level_mv()
        })
        .await
        .map_err(to_rpc)?;
    Ok(json!({"ok": true, "level_mv": value}))
}

async fn set_bias(ctx: &Ctx, args: &Value) -> ToolResult {
    guard(ctx, false)?;
    let mv = number_arg(args, "mv")?.ok_or_else(|| RpcError::invalid_params("mv is required"))?;
    let value = ctx
        .handle
        .call(move |d| {
            d.set_bias_mv(mv)?;
            d.bias_mv()
        })
        .await
        .map_err(to_rpc)?;
    Ok(json!({"ok": true, "bias_mv": value}))
}

async fn set_function(ctx: &Ctx, args: &Value) -> ToolResult {
    guard(ctx, false)?;
    let main: Option<MainParameter> = enum_arg(args, "main")?;
    let secondary: Option<SecondaryParameter> = enum_arg(args, "secondary")?;
    let equivalent: Option<et4510::Equivalent> = enum_arg(args, "equivalent")?;
    let (main_now, secondary_now, equivalent_now) = ctx
        .handle
        .call(move |d| {
            if let Some(v) = main {
                d.set_main_parameter(v)?;
            }
            if let Some(v) = secondary {
                d.set_secondary_parameter(v)?;
            }
            if let Some(v) = equivalent {
                d.set_equivalent(v)?;
            }
            Ok((
                d.main_parameter()?,
                d.secondary_parameter()?,
                d.equivalent()?,
            ))
        })
        .await
        .map_err(to_rpc)?;
    Ok(json!({
        "ok": true,
        "main_parameter": main_now,
        "secondary_parameter": secondary_now,
        "equivalent": equivalent_now,
    }))
}

async fn set_aperture(ctx: &Ctx, args: &Value) -> ToolResult {
    guard(ctx, false)?;
    let value: Aperture =
        enum_arg(args, "value")?.ok_or_else(|| RpcError::invalid_params("value is required"))?;
    let now = ctx
        .handle
        .call(move |d| {
            d.set_aperture(value)?;
            d.aperture()
        })
        .await
        .map_err(to_rpc)?;
    Ok(json!({"ok": true, "aperture": now}))
}

async fn set_range(ctx: &Ctx, args: &Value) -> ToolResult {
    guard(ctx, false)?;
    let auto =
        bool_arg(args, "auto")?.ok_or_else(|| RpcError::invalid_params("auto is required"))?;
    let now = ctx
        .handle
        .call(move |d| {
            d.set_range_auto(auto)?;
            d.range_auto()
        })
        .await
        .map_err(to_rpc)?;
    Ok(json!({"ok": true, "range_auto": now}))
}

async fn set_display_page(ctx: &Ctx, args: &Value) -> ToolResult {
    guard(ctx, false)?;
    let value: DisplayPage =
        enum_arg(args, "value")?.ok_or_else(|| RpcError::invalid_params("value is required"))?;
    let now = ctx
        .handle
        .call(move |d| {
            d.set_display_page(value)?;
            d.display_page()
        })
        .await
        .map_err(to_rpc)?;
    Ok(json!({"ok": true, "display_page": now}))
}

async fn trigger(ctx: &Ctx) -> ToolResult {
    guard(ctx, false)?;
    ctx.handle.call(|d| d.trigger()).await.map_err(to_rpc)?;
    Ok(json!({"ok": true, "triggered": true}))
}

async fn comparator(ctx: &Ctx, args: &Value) -> ToolResult {
    guard(ctx, false)?;
    let on = bool_arg(args, "on")?;
    let nominal = number_arg(args, "nominal")?;
    let tolerances = args
        .get("tolerances")
        .cloned()
        .filter(|v| !v.is_null())
        .map(|v| {
            serde_json::from_value::<std::collections::BTreeMap<ComparatorChannel, Option<f64>>>(v)
        })
        .transpose()
        .map_err(|e| RpcError::invalid_params(format!("tolerances: {e}")))?;
    let clear: Vec<ComparatorChannel> = args
        .get("clear")
        .cloned()
        .filter(|v| !v.is_null())
        .map(serde_json::from_value::<Vec<ComparatorChannel>>)
        .transpose()
        .map_err(|e| RpcError::invalid_params(format!("clear: {e}")))?
        .unwrap_or_default();

    let (state, bin) = ctx
        .handle
        .call(move |d| {
            if let Some(on) = on {
                d.set_comparator_on(on)?;
            }
            if let Some(nominal) = nominal {
                d.set_comparator_nominal(nominal)?;
            }
            if let Some(tolerances) = tolerances {
                for (channel, value) in tolerances {
                    match value {
                        Some(pct) => d.set_comparator_tolerance(channel, pct)?,
                        None => d.clear_comparator_tolerance(channel)?,
                    }
                }
            }
            for channel in clear {
                d.clear_comparator_tolerance(channel)?;
            }
            let mut state = et4510::ComparatorState {
                nominal: d.comparator_nominal()?,
                ..et4510::ComparatorState::default()
            };
            for channel in ComparatorChannel::all() {
                let value = d.comparator_tolerance(*channel)?;
                state.tolerances.insert(*channel, value);
            }
            let bin = d.comparator_bin()?;
            Ok((state, bin))
        })
        .await
        .map_err(to_rpc)?;
    let mut as_json = serde_json::to_value(&state).unwrap_or(Value::Null);
    if let Some(obj) = as_json.as_object_mut() {
        obj.insert("bin".to_string(), json!(bin.map(|b| b.label())));
    }
    Ok(json!({"ok": true, "comparator": as_json}))
}

async fn comparator_bin(ctx: &Ctx) -> ToolResult {
    let bin = ctx
        .handle
        .call(|d| d.comparator_bin())
        .await
        .map_err(to_rpc)?;
    Ok(json!({"ok": true, "bin": bin.map(|b| b.label())}))
}

async fn list_get(ctx: &Ctx) -> ToolResult {
    let points = ctx
        .handle
        .call(|d| {
            let was_on = d.list_enabled()?;
            if !was_on {
                d.set_list_enabled(true)?;
            }
            let points = d.list_points();
            if !was_on {
                let _ = d.set_list_enabled(false);
            }
            points
        })
        .await
        .map_err(to_rpc)?;
    Ok(json!({"ok": true, "points": points}))
}

async fn list_set(ctx: &Ctx, args: &Value) -> ToolResult {
    guard(ctx, false)?;
    let enabled = bool_arg(args, "enabled")?;
    let mode: Option<ListMode> = enum_arg(args, "mode")?;
    let points: Vec<ListPoint> = args
        .get("points")
        .cloned()
        .filter(|v| !v.is_null())
        .map(serde_json::from_value)
        .transpose()
        .map_err(|e| RpcError::invalid_params(format!("points: {e}")))?
        .unwrap_or_default();
    let result = ctx
        .handle
        .call(move |d| {
            if let Some(enabled) = enabled {
                d.set_list_enabled(enabled)?;
            }
            if let Some(mode) = mode {
                d.set_list_mode(mode)?;
            }
            for point in &points {
                d.set_list_point(point)?;
            }
            let was_on = d.list_enabled()?;
            if !was_on {
                d.set_list_enabled(true)?;
            }
            let stored = d.list_points();
            if !was_on {
                let _ = d.set_list_enabled(false);
            }
            stored
        })
        .await
        .map_err(to_rpc)?;
    Ok(json!({"ok": true, "points": result}))
}

async fn sweep(ctx: &Ctx, args: &Value) -> ToolResult {
    guard(ctx, false)?;
    let defaults = SweepRequest::default();
    let request = SweepRequest {
        start_hz: number_arg(args, "start_hz")?.unwrap_or(defaults.start_hz),
        stop_hz: number_arg(args, "stop_hz")?.unwrap_or(defaults.stop_hz),
        points: number_arg(args, "points")?.unwrap_or(defaults.points as f64) as usize,
        log: bool_arg(args, "log")?.unwrap_or(defaults.log),
        samples: number_arg(args, "samples")?.unwrap_or(defaults.samples as f64) as usize,
        settle_ms: number_arg(args, "settle_ms")?.unwrap_or(defaults.settle_ms as f64) as u64,
    };
    let result = ctx.handle.sweep(request).await.map_err(to_rpc)?;
    // A compact table is easier for an agent to reason about than 40 JSON objects.
    let table = result
        .points
        .iter()
        .map(|p| {
            format!(
                "{:>10.1} Hz  primary={}  secondary={}",
                p.frequency_hz,
                p.primary
                    .map(|v| format!("{v:.6}"))
                    .unwrap_or_else(|| "--".into()),
                p.secondary
                    .map(|v| format!("{v:.6}"))
                    .unwrap_or_else(|| "--".into())
            )
        })
        .collect::<Vec<_>>()
        .join("\n");
    Ok(json!({
        "ok": true,
        "elapsed_s": result.elapsed_s,
        "primary_label": result.primary_label,
        "primary_unit": result.primary_unit,
        "secondary_label": result.secondary_label,
        "secondary_unit": result.secondary_unit,
        "points": result.points,
        "table": table,
    }))
}

async fn correction(ctx: &Ctx, args: &Value) -> ToolResult {
    guard(ctx, false)?;
    let confirm = bool_arg(args, "confirm")?.unwrap_or(false);
    if !confirm {
        return Err(RpcError::invalid_params(
            "correction is destructive; pass confirm=true after making sure the fixture is open or shorted as required",
        ));
    }
    ctx.handle
        .call_with_timeout(Duration::from_secs(120), |d| d.execute_correction())
        .await
        .map_err(to_rpc)?;
    Ok(json!({"ok": true, "message": "correction executed"}))
}

async fn beeper(ctx: &Ctx, args: &Value) -> ToolResult {
    guard(ctx, false)?;
    let on = bool_arg(args, "on")?;
    let pass_tone: Option<BeepTone> = enum_arg(args, "pass_tone")?;
    let fail_tone: Option<BeepTone> = enum_arg(args, "fail_tone")?;
    let beep_now = bool_arg(args, "beep_now")?.unwrap_or(false);
    let state = ctx
        .handle
        .call(move |d| {
            if let Some(on) = on {
                d.set_beeper_on(on)?;
            }
            if let Some(tone) = pass_tone {
                d.set_beep_pass(tone)?;
            }
            if let Some(tone) = fail_tone {
                d.set_beep_fail(tone)?;
            }
            if beep_now {
                d.beep()?;
            }
            Ok((d.beeper_on()?, d.beep_pass()?, d.beep_fail()?))
        })
        .await
        .map_err(to_rpc)?;
    Ok(json!({
        "ok": true,
        "beeper_on": state.0,
        "pass_tone": state.1,
        "fail_tone": state.2,
    }))
}

async fn remote(ctx: &Ctx, args: &Value) -> ToolResult {
    guard(ctx, false)?;
    let remote =
        bool_arg(args, "remote")?.ok_or_else(|| RpcError::invalid_params("remote is required"))?;
    ctx.handle
        .call(move |d| if remote { d.remote() } else { d.local() })
        .await
        .map_err(to_rpc)?;
    Ok(json!({"ok": true, "remote": remote}))
}

async fn raw(ctx: &Ctx, args: &Value) -> ToolResult {
    guard(ctx, false)?;
    let command = string_arg(args, "command")?
        .ok_or_else(|| RpcError::invalid_params("command is required"))?;
    let reply = ctx
        .handle
        .call(move |d| d.raw(&command))
        .await
        .map_err(to_rpc)?;
    Ok(json!({
        "ok": true,
        "reply": reply.reply,
        "elapsed_ms": reply.elapsed_ms,
    }))
}

async fn capabilities(ctx: &Ctx) -> ToolResult {
    let commands: Vec<Value> = et4510::COMMAND_DOCS
        .iter()
        .map(|c| json!({"name": c.name, "scpi": c.scpi, "description": c.description}))
        .collect();
    Ok(json!({
        "ok": true,
        "simulated": ctx.handle.is_simulated(),
        "features": {"sweep": true, "list": true, "comparator": true, "correction": true},
        "limits": et4510::Limits::default(),
        "commands": commands,
    }))
}

/// Read-only resource bodies.
pub async fn resource(ctx: &Ctx, uri: &str) -> ToolResult {
    match uri {
        "lcr://status" => {
            let status = ctx.handle.call(|d| d.snapshot()).await.map_err(to_rpc)?;
            Ok(
                json!({"contents": [{"uri": uri, "mimeType": "application/json", "text": serde_json::to_string_pretty(&status).unwrap_or_default()}]}),
            )
        }
        "lcr://reading" => {
            let settings = ctx
                .handle
                .last_status()
                .map(|s| s.settings)
                .unwrap_or_default();
            let reading = ctx
                .handle
                .call(move |d| d.reading(&settings))
                .await
                .map_err(to_rpc)?;
            Ok(
                json!({"contents": [{"uri": uri, "mimeType": "application/json", "text": serde_json::to_string_pretty(&reading).unwrap_or_default()}]}),
            )
        }
        "lcr://capabilities" => {
            let commands: Vec<Value> = et4510::COMMAND_DOCS
                .iter()
                .map(|c| json!({"name": c.name, "scpi": c.scpi, "description": c.description}))
                .collect();
            Ok(
                json!({"contents": [{"uri": uri, "mimeType": "application/json", "text": serde_json::to_string_pretty(&commands).unwrap_or_default()}]}),
            )
        }
        other => Err(RpcError::invalid_params(format!(
            "unknown resource {other}"
        ))),
    }
}

/// `MaxMinAvg` and `TriggerSource` are re-exported so the tool schema can refer
/// to them in a future version without another import pass.
pub fn _type_hints() {
    let _ = MaxMinAvg::Off;
    let _ = TriggerSource::Internal;
}

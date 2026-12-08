//! Background device actor.
//!
//! A single thread owns the [`Et4510`] (serial ports are not shareable in a
//! useful way), serves typed jobs coming from the MCP server / GUI / CLI, and
//! polls the meter at a fixed cadence while it is idle. Everything else —
//! axum handlers, JSON-RPC methods — talks to it through [`DeviceHandle`].

use std::any::Any;
use std::sync::mpsc as std_mpsc;
use std::sync::{Arc, RwLock};
use std::thread;
use std::time::{Duration, Instant};

use tokio::sync::{broadcast, oneshot};

use crate::device::Et4510;
use crate::error::{Error, Result};
use crate::model::{Reading, Status, SweepPoint, SweepRequest, SweepResult, now_unix};
use crate::protocol::Aperture;
use crate::sweep;

type Boxed = Box<dyn Any + Send>;
type Job = Box<dyn FnOnce(&mut Et4510) -> Result<Boxed> + Send>;

/// Events broadcast to every SSE subscriber.
#[derive(Debug, Clone)]
#[allow(clippy::large_enum_variant)]
pub enum Event {
    Reading(Reading),
    Status(Box<Status>),
    SweepProgress {
        done: usize,
        total: usize,
        point: Box<SweepPoint>,
    },
    SweepDone(Box<SweepResult>),
    Error(String),
}

/// State shared with all readers (HTTP handlers, MCP tools).
#[derive(Debug)]
pub struct SharedState {
    pub reading: Option<Reading>,
    pub status: Option<Status>,
    pub connected: bool,
    pub last_error: Option<String>,
    pub simulated: bool,
    pub started_at: Instant,
    /// Measured update rate of the acquisition loop, in readings per second
    /// (averaged over the last few seconds).
    pub rate_hz: f64,
    /// Configured acquisition rate; the loop schedules against this value so
    /// the cadence stays fixed instead of drifting with command latency.
    pub rate_target_hz: f64,
    pub readings_total: u64,
    pub last_reading_at: Option<Instant>,
}

/// Actor configuration.
#[derive(Debug, Clone)]
pub struct ServiceOptions {
    /// How often to poll `:FETC?` while idle.
    pub poll_interval: Duration,
    /// How often to re-read the whole instrument state.
    pub status_interval: Duration,
    /// Queue the actor answers when the device stops responding.
    pub reconnect_after: u32,
}

impl ServiceOptions {
    /// Fixed acquisition cadence (Hz). Values are clamped to 0.5–50 Hz.
    pub fn target_rate_hz(&self) -> f64 {
        (1.0 / self.poll_interval.as_secs_f64()).clamp(0.5, 50.0)
    }

    /// Builds options from a requested cadence in Hz plus the status period.
    pub fn from_rate_hz(rate_hz: f64, status_interval: Duration, reconnect_after: u32) -> Self {
        let rate = rate_hz.clamp(0.5, 50.0);
        Self {
            poll_interval: Duration::from_secs_f64(1.0 / rate),
            status_interval,
            reconnect_after,
        }
    }
}

impl Default for ServiceOptions {
    fn default() -> Self {
        Self {
            poll_interval: Duration::from_millis(100),
            status_interval: Duration::from_secs(3),
            reconnect_after: 5,
        }
    }
}

/// A running device actor plus the handles needed to talk to it.
#[derive(Clone)]
pub struct DeviceHandle {
    job_tx: std_mpsc::Sender<Job>,
    shared: Arc<RwLock<SharedState>>,
    events: broadcast::Sender<Event>,
    call_timeout: Duration,
}

impl DeviceHandle {
    /// Runs `f` on the device thread and returns its result.
    pub async fn call<T, F>(&self, f: F) -> Result<T>
    where
        T: Send + 'static,
        F: FnOnce(&mut Et4510) -> Result<T> + Send + 'static,
    {
        self.call_with_timeout(self.call_timeout, f).await
    }

    /// Like [`Self::call`] but with an explicit deadline (sweeps, calibration).
    pub async fn call_with_timeout<T, F>(&self, timeout: Duration, f: F) -> Result<T>
    where
        T: Send + 'static,
        F: FnOnce(&mut Et4510) -> Result<T> + Send + 'static,
    {
        let (tx, rx) = oneshot::channel::<Result<Boxed>>();
        let job: Job = Box::new(move |device| f(device).map(|v| Box::new(v) as Boxed));
        self.job_tx
            .send(Box::new(move |device| {
                let result = job(device);
                let _ = tx.send(result);
                Ok(Box::new(()) as Boxed)
            }))
            .map_err(|_| Error::Closed)?;
        match tokio::time::timeout(timeout, rx).await {
            Ok(Ok(Ok(boxed))) => Ok(*boxed.downcast::<T>().expect("job type mismatch")),
            Ok(Ok(Err(e))) => Err(e),
            Ok(Err(_)) => Err(Error::Closed),
            Err(_) => Err(Error::Timeout {
                command: "<job>".to_string(),
                elapsed: timeout,
            }),
        }
    }

    pub fn last_reading(&self) -> Option<Reading> {
        self.shared.read().ok().and_then(|s| s.reading.clone())
    }

    pub fn last_status(&self) -> Option<Status> {
        self.shared.read().ok().and_then(|s| s.status.clone())
    }

    pub fn is_connected(&self) -> bool {
        self.shared.read().map(|s| s.connected).unwrap_or(false)
    }

    /// Measured acquisition rate (readings per second, averaged over ~5 s).
    pub fn rate_hz(&self) -> f64 {
        self.shared.read().map(|s| s.rate_hz).unwrap_or(0.0)
    }

    /// Configured acquisition rate the scheduler holds.
    pub fn rate_target_hz(&self) -> f64 {
        self.shared.read().map(|s| s.rate_target_hz).unwrap_or(0.0)
    }

    pub fn is_simulated(&self) -> bool {
        self.shared.read().map(|s| s.simulated).unwrap_or(false)
    }

    pub fn shared(&self) -> Arc<RwLock<SharedState>> {
        Arc::clone(&self.shared)
    }

    pub fn subscribe(&self) -> broadcast::Receiver<Event> {
        self.events.subscribe()
    }

    /// Broadcasts an event to every subscriber (used for progress reporting).
    pub fn broadcast(&self, event: Event) {
        let _ = self.events.send(event);
    }
}

/// Owns the actor thread; dropping it stops the thread.
pub struct DeviceService {
    handle: DeviceHandle,
    join: Option<thread::JoinHandle<()>>,
}

impl DeviceService {
    /// Spawns the actor thread. `device` must already be prepared.
    pub fn start(device: Et4510, options: ServiceOptions) -> Self {
        let (job_tx, job_rx) = std_mpsc::channel::<Job>();
        let (event_tx, _) = broadcast::channel::<Event>(256);
        let simulated = device.transport_description().starts_with("sim:");
        let shared = Arc::new(RwLock::new(SharedState {
            reading: None,
            status: None,
            connected: true,
            last_error: None,
            simulated,
            started_at: Instant::now(),
            rate_hz: 0.0,
            rate_target_hz: options.target_rate_hz(),
            readings_total: 0,
            last_reading_at: None,
        }));

        let handle = DeviceHandle {
            job_tx,
            shared: Arc::clone(&shared),
            events: event_tx.clone(),
            call_timeout: Duration::from_secs(20),
        };

        let join = thread::Builder::new()
            .name("et4510-actor".into())
            .spawn(move || actor_loop(device, options, job_rx, shared, event_tx))
            .expect("spawn device actor");

        Self {
            handle,
            join: Some(join),
        }
    }

    pub fn handle(&self) -> DeviceHandle {
        self.handle.clone()
    }
}

impl Drop for DeviceService {
    fn drop(&mut self) {
        // Dropping the sender ends the actor loop; joining avoids a stray thread.
        if let Some(join) = self.join.take() {
            // The actor only exits once every handle is gone; if the join would
            // block, detach instead of hanging shutdown.
            if join.is_finished() {
                let _ = join.join();
            }
        }
    }
}

fn actor_loop(
    mut device: Et4510,
    options: ServiceOptions,
    job_rx: std_mpsc::Receiver<Job>,
    shared: Arc<RwLock<SharedState>>,
    events: broadcast::Sender<Event>,
) {
    let mut settings = crate::model::Settings::default();
    let period = options.poll_interval.max(Duration::from_millis(20));
    // Absolute schedule: every tick is `n * period` from the start, so slow
    // commands or a status refresh never make the cadence drift.
    let mut next_tick = Instant::now();
    let mut next_status = Instant::now() + options.status_interval;
    let mut failures: u32 = 0;
    let mut rate_window: Vec<Instant> = Vec::new();
    const RATE_WINDOW: Duration = Duration::from_secs(5);

    loop {
        let now = Instant::now();
        let mut wait = next_tick.saturating_duration_since(now);
        if next_status < next_tick {
            wait = wait.min(next_status.saturating_duration_since(now));
        }
        match job_rx.recv_timeout(wait) {
            Ok(job) => {
                let result = job(&mut device);
                match result {
                    Ok(_) => {
                        failures = 0;
                        if let Ok(mut s) = shared.write() {
                            s.connected = true;
                            s.last_error = None;
                        }
                    }
                    Err(e) => {
                        let message = e.to_string();
                        tracing::warn!(error = %message, "device job failed");
                        if let Ok(mut s) = shared.write() {
                            s.last_error = Some(message.clone());
                        }
                        let _ = events.send(Event::Error(message));
                    }
                }
                // Do not swallow a due measurement tick: fall through to the
                // poll block below. A job only delays it by its own run time.
                if next_tick <= Instant::now() {
                    next_tick = Instant::now();
                }
            }
            Err(std_mpsc::RecvTimeoutError::Timeout) => {}
            Err(std_mpsc::RecvTimeoutError::Disconnected) => break,
        }

        // 1) Poll first: the status refresh below then lands inside the slack
        //    of the current period instead of pushing the next poll out.
        let now = Instant::now();
        if now >= next_tick {
            next_tick += period;
            match device.reading(&settings) {
                Ok(reading) => {
                    if failures >= options.reconnect_after {
                        tracing::info!("device responding again after {failures} failures");
                    }
                    failures = 0;
                    let now = Instant::now();
                    rate_window.push(now);
                    while rate_window
                        .first()
                        .map(|t| now.duration_since(*t))
                        .unwrap_or_default()
                        > RATE_WINDOW
                    {
                        rate_window.remove(0);
                    }
                    let span = rate_window
                        .first()
                        .map(|t| now.duration_since(*t).as_secs_f64())
                        .unwrap_or(0.0);
                    let measured = if span > 0.0 && rate_window.len() > 1 {
                        (rate_window.len() - 1) as f64 / span
                    } else {
                        0.0
                    };
                    if let Ok(mut s) = shared.write() {
                        s.connected = true;
                        s.reading = Some(reading.clone());
                        s.last_reading_at = Some(now);
                        s.readings_total += 1;
                        s.rate_hz = measured;
                        s.last_error = None;
                    }
                    let _ = events.send(Event::Reading(reading));
                }
                Err(e) => {
                    failures += 1;
                    let message = e.to_string();
                    tracing::warn!(failures, error = %message, "poll failed");
                    if let Ok(mut s) = shared.write() {
                        s.connected = false;
                        s.last_error = Some(message.clone());
                    }
                    if failures % options.reconnect_after == 0 {
                        tracing::warn!("attempting to reconnect the device transport");
                        if let Err(re) = device.reconnect() {
                            tracing::error!(error = %re, "reconnect failed");
                        }
                    }
                    let _ = events.send(Event::Error(message));
                    thread::sleep(Duration::from_millis(250));
                }
            }
            if next_tick < Instant::now() {
                next_tick = Instant::now() + period;
            }
        }

        // 2) Refresh the whole instrument state; this runs after the poll so a
        //    20-query snapshot cannot delay the measurement cadence.
        if Instant::now() >= next_status {
            next_status = Instant::now() + options.status_interval;
            match device.snapshot() {
                Ok(status) => {
                    settings = status.settings.clone();
                    if let Ok(mut s) = shared.write() {
                        s.status = Some(status.clone());
                    }
                    let _ = events.send(Event::Status(Box::new(status)));
                    failures = 0;
                }
                Err(e) => {
                    tracing::warn!(error = %e, "status refresh failed");
                    failures += 1;
                }
            }
        }
    }
    tracing::info!("device actor stopped");
}

/// Sends a sweep job to the actor and forwards progress as broadcast events.
pub async fn run_sweep(handle: &DeviceHandle, request: SweepRequest) -> Result<SweepResult> {
    request.validate()?;
    let events = handle.events.clone();
    let total = request.points;
    let result = handle
        .call_with_timeout(Duration::from_secs(900), move |device| {
            let previous_aperture = device.aperture().ok();
            // FAST aperture makes a 40-point sweep finish in seconds.
            if previous_aperture != Some(Aperture::Fast) {
                let _ = device.set_aperture(Aperture::Fast);
            }
            let outcome = sweep::run(device, &request, |done, total, point| {
                let _ = events.send(Event::SweepProgress {
                    done,
                    total,
                    point: Box::new(point.clone()),
                });
            });
            if let Some(aperture) = previous_aperture {
                let _ = device.set_aperture(aperture);
            }
            let _ = total;
            outcome
        })
        .await?;
    let _ = handle
        .events
        .send(Event::SweepDone(Box::new(result.clone())));
    Ok(result)
}

impl DeviceHandle {
    /// Runs a sweep; exposed as a method for callers that only hold the handle.
    pub async fn sweep(&self, request: SweepRequest) -> Result<SweepResult> {
        run_sweep(self, request).await
    }

    /// Convenience wrapper returning the reading timestamp for staleness checks.
    pub fn reading_age(&self) -> Option<Duration> {
        self.shared
            .read()
            .ok()
            .and_then(|s| s.last_reading_at.map(|t| t.elapsed()))
    }

    /// Uptime of the actor.
    pub fn uptime(&self) -> Duration {
        self.shared
            .read()
            .map(|s| s.started_at.elapsed())
            .unwrap_or_default()
    }

    /// Current unix time, re-exported so callers do not depend on `model`.
    pub fn now() -> f64 {
        now_unix()
    }
}

impl std::fmt::Debug for DeviceHandle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DeviceHandle")
            .field("connected", &self.is_connected())
            .field("simulated", &self.is_simulated())
            .finish()
    }
}

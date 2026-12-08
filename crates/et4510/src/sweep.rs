//! Frequency sweep orchestration on top of the blocking client.

use std::thread;
use std::time::{Duration, Instant};

use crate::device::Et4510;
use crate::error::Result;
use crate::model::{Reading, SweepPoint, SweepRequest, SweepResult};
use crate::protocol::Aperture;

/// How long to wait between samples so each one is a fresh measurement.
fn sample_gap(aperture: Aperture) -> Duration {
    match aperture {
        Aperture::Fast => Duration::from_millis(45),
        Aperture::Medium => Duration::from_millis(120),
        Aperture::Slow => Duration::from_millis(300),
    }
}

/// Runs a frequency sweep, calling `on_progress(done, total, point)` for every
/// completed point. The original frequency is always restored.
pub fn run(
    dev: &mut Et4510,
    request: &SweepRequest,
    mut on_progress: impl FnMut(usize, usize, &SweepPoint),
) -> Result<SweepResult> {
    request.validate()?;
    let started = Instant::now();
    let original_frequency = dev.frequency_hz().unwrap_or(1000.0);
    let aperture = dev.aperture().unwrap_or(Aperture::Slow);
    let gap = sample_gap(aperture);
    let frequencies = request.frequencies();
    let total = frequencies.len();

    // Labels and units come from the panel readout of the first point.
    let mut primary_label = String::new();
    let mut primary_unit = String::new();
    let mut secondary_label = String::new();
    let mut secondary_unit = String::new();

    let mut points = Vec::with_capacity(total);
    for (index, frequency) in frequencies.iter().copied().enumerate() {
        if let Err(e) = dev.set_frequency_hz(frequency) {
            let _ = dev.set_frequency_hz(original_frequency);
            return Err(e);
        }
        // After a frequency change the next measurement needs at least one full
        // aperture period; `:FETC?` only ever returns the last completed result.
        thread::sleep(Duration::from_millis(request.settle_ms).max(gap));

        let mut primary_acc = Vec::new();
        let mut secondary_acc = Vec::new();
        let mut primary_text = None;
        let mut secondary_text = None;
        let mut last_raw: Option<String> = None;

        for sample in 0..request.samples {
            let raw = sample_fresh(dev, last_raw.as_deref(), gap * 12);
            match raw {
                Ok(raw) => {
                    last_raw = Some(raw.0.clone());
                    let raw = raw.1;
                    if let Some(v) = raw.primary {
                        if v.is_finite() {
                            primary_acc.push(v);
                        }
                    }
                    if let Some(v) = raw.secondary {
                        if v.is_finite() {
                            secondary_acc.push(v);
                        }
                    }
                }
                Err(e) => tracing::debug!(error = %e, "sweep sample failed"),
            }
            if index == 0 && sample == 0 {
                if let Ok(display) = dev.fetch_display() {
                    primary_label = display.primary_label.clone();
                    primary_unit = crate::protocol::parse_si(&display.primary_text)
                        .map(|v| v.unit)
                        .unwrap_or_default();
                    secondary_label = display.secondary_label.clone();
                    secondary_unit = crate::protocol::parse_si(&display.secondary_text)
                        .map(|v| v.unit)
                        .unwrap_or_default();
                    primary_text = Some(display.primary_text.clone());
                    secondary_text = Some(display.secondary_text.clone());
                }
            }
            if sample + 1 < request.samples {
                thread::sleep(gap / 2);
            }
        }

        let primary = mean(&primary_acc);
        let secondary = mean(&secondary_acc);
        let ok = primary.is_some();
        let point = SweepPoint {
            frequency_hz: frequency,
            primary,
            secondary,
            ok,
            primary_text,
            secondary_text,
        };
        on_progress(index + 1, total, &point);
        points.push(point);
    }

    let _ = dev.set_frequency_hz(original_frequency);

    // Fall back to the settings-derived labels if the panel readout failed.
    if primary_label.is_empty() {
        let settings = crate::model::Settings::default();
        let (label, unit) = settings.primary_label_unit();
        primary_label = label.to_string();
        primary_unit = unit.to_string();
        let (label, unit) = settings.secondary_label_unit();
        secondary_label = label.to_string();
        secondary_unit = unit.to_string();
    }

    Ok(SweepResult {
        points,
        elapsed_s: started.elapsed().as_secs_f64(),
        primary_label,
        primary_unit,
        secondary_label,
        secondary_unit,
    })
}

fn mean(values: &[f64]) -> Option<f64> {
    if values.is_empty() {
        return None;
    }
    Some(values.iter().sum::<f64>() / values.len() as f64)
}

/// Polls `:FETC?` until the raw reply differs from the previous sample, so the
/// value reflects the new frequency rather than the previous cached reading.
fn sample_fresh(
    dev: &mut Et4510,
    previous: Option<&str>,
    max_wait: Duration,
) -> crate::error::Result<(String, crate::model::RawReading)> {
    let deadline = Instant::now() + max_wait;
    loop {
        let raw_text = dev.query(":FETC?")?;
        let reading = crate::model::RawReading::parse(&raw_text)?;
        let changed = previous != Some(raw_text.trim());
        if changed || Instant::now() >= deadline {
            return Ok((raw_text.trim().to_string(), reading));
        }
        thread::sleep(Duration::from_millis(5));
    }
}

/// Builds a sweep reading preview for logs (used by tests and the CLI).
pub fn summarise(result: &SweepResult, reading: Option<&Reading>) -> String {
    let mut out = format!(
        "{} points in {:.2}s ({} / {})",
        result.points.len(),
        result.elapsed_s,
        result.primary_label,
        result.secondary_label
    );
    if let Some(reading) = reading {
        out.push_str(&format!(", final: {}", reading.formatted));
    }
    out
}

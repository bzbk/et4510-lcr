//! Minimal end-to-end smoke test against a real meter or the simulator.
//!
//! ```sh
//! cargo run -p et4510 --example smoke -- sim:
//! cargo run -p et4510 --example smoke -- 'ssh://bzbk007@192.168.10.68'
//! cargo run -p et4510 --example smoke -- serial:/dev/ttyACM0
//! ```

use std::time::Duration;

use et4510::{Aperture, ComparatorChannel, Et4510, MainParameter, Reading, SweepRequest};

fn main() -> et4510::Result<()> {
    let spec = std::env::args()
        .nth(1)
        .unwrap_or_else(|| "sim:".to_string());
    println!("== transport: {spec}");

    let mut meter = Et4510::open(&spec)?;
    println!(
        "== transport description: {}",
        meter.transport_description()
    );

    let info = meter.info()?;
    println!("== idn: {info:?}");

    println!("== scpi version: {}", meter.scpi_version()?);
    println!("== status byte: {}", meter.status_token()?);

    let settings = meter.snapshot()?.settings;
    println!("== settings: {settings:?}");

    let reading: Reading = meter.reading(&settings)?;
    println!("== reading: {} (raw {:?})", reading.formatted, reading.raw);

    // Exercise a small part of the command surface without touching calibration.
    let aperture_before = meter.aperture()?;
    meter.set_aperture(Aperture::Fast)?;
    assert_eq!(meter.aperture()?, Aperture::Fast);
    meter.set_aperture(aperture_before)?;

    let freq_before = meter.frequency_hz()?;
    meter.set_frequency_hz(2000.0)?;
    assert!((meter.frequency_hz()? - 2000.0).abs() < 1e-6);
    meter.set_frequency_hz(freq_before)?;

    let main_before = meter.main_parameter()?;
    meter.set_main_parameter(MainParameter::Capacitance)?;
    assert_eq!(meter.main_parameter()?, MainParameter::Capacitance);
    std::thread::sleep(Duration::from_millis(500));
    println!(
        "== capacitance reading: {}",
        meter.reading(&settings)?.formatted
    );
    meter.set_main_parameter(main_before)?;

    let tolerance = meter.comparator_tolerance(ComparatorChannel::Bin1Low)?;
    println!("== comparator 1L tolerance: {tolerance:?}");

    let sweep = meter_sweep(&mut meter)?;
    println!(
        "== sweep: {} points in {:.2}s, {} / {}",
        sweep.points.len(),
        sweep.elapsed_s,
        sweep.primary_label,
        sweep.secondary_label
    );
    for point in sweep.points.iter().take(3) {
        println!(
            "   {:>10.1} Hz  primary={:?} secondary={:?}",
            point.frequency_hz, point.primary, point.secondary
        );
    }

    println!("== OK");
    Ok(())
}

fn meter_sweep(meter: &mut Et4510) -> et4510::Result<et4510::SweepResult> {
    let request = SweepRequest {
        start_hz: 100.0,
        stop_hz: 10_000.0,
        points: 5,
        log: true,
        samples: 1,
        settle_ms: 30,
    };
    let result = et4510::sweep_engine::run(meter, &request, |done, total, point| {
        if done == 1 || done == total {
            println!("   sweep {done}/{total} at {:.1} Hz", point.frequency_hz);
        }
    })?;
    Ok(result)
}

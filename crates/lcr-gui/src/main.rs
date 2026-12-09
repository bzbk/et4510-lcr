//! `lcr-gui` — local web dashboard for the East Tester ET4510 LCR meter.
//!
//! Serves a single-page instrument panel plus a small JSON API on top of the
//! same device actor the MCP server uses.
//!
//! ```sh
//! lcr-gui --transport 'ssh://bzbk007@192.168.10.68' --port 4580
//! lcr-gui --transport sim: --port 4580     # demo mode, no hardware
//! ```

mod api;
mod web;

use std::net::{IpAddr, SocketAddr};
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::time::Duration;

use clap::Parser;
use et4510::{DeviceService, Et4510, ServiceOptions};

#[derive(Debug, Parser)]
#[command(
    name = "lcr-gui",
    version,
    about = "Web dashboard for the East Tester ET4510 LCR meter"
)]
struct Args {
    /// Transport to the instrument: serial:/dev/ttyACM0, tcp://host:port,
    /// ssh://user@host[/dev/ttyACM0] or sim:.
    #[arg(
        long,
        short = 't',
        env = "LCR_TRANSPORT",
        default_value = "serial:/dev/ttyACM0"
    )]
    transport: String,

    /// Address to listen on (use 0.0.0.0 to reach it from the LAN).
    #[arg(long, default_value = "0.0.0.0")]
    bind: String,

    /// TCP port of the dashboard.
    #[arg(long, short = 'p', default_value_t = 4580)]
    port: u16,

    /// Fixed dashboard refresh rate, in Hz (0.5–50). The acquisition loop
    /// schedules against this value, so the rate does not drift.
    #[arg(long, default_value_t = 10.0)]
    rate_hz: f64,

    /// Full instrument-state refresh interval, in milliseconds (reads ~30
    /// SCPI commands, so keep it well above the sample period).
    #[arg(long, default_value_t = 5000)]
    status_ms: u64,

    /// Server reply timeout per SCPI command, in milliseconds.
    #[arg(long, default_value_t = 1500)]
    timeout_ms: u64,

    /// Refuse all state-changing requests.
    #[arg(long, default_value_t = false)]
    read_only: bool,

    /// Open the dashboard in the default browser once it is listening.
    #[arg(long, default_value_t = false)]
    open: bool,
}

#[tokio::main]
async fn main() {
    let args = Args::parse();
    init_tracing();
    let version: &'static str = env!("CARGO_PKG_VERSION");

    let transport = args.transport.clone();
    let timeout = Duration::from_millis(args.timeout_ms);
    let options = ServiceOptions {
        status_interval: Duration::from_millis(args.status_ms.max(500)),
        ..ServiceOptions::from_rate_hz(
            args.rate_hz,
            Duration::from_millis(args.status_ms.max(500)),
            5,
        )
    };
    let handle_slot: Arc<std::sync::RwLock<Option<et4510::DeviceHandle>>> =
        Arc::new(std::sync::RwLock::new(None));

    let state = api::AppState {
        handle: Arc::clone(&handle_slot),
        version,
        sweep_busy: Arc::new(AtomicBool::new(false)),
        read_only: args.read_only,
    };

    let app = api::router(state);
    let bind_ip: IpAddr = args.bind.parse().unwrap_or(IpAddr::from([0, 0, 0, 0]));
    let addr = SocketAddr::new(bind_ip, args.port);
    let listener = match tokio::net::TcpListener::bind(addr).await {
        Ok(listener) => listener,
        Err(e) => {
            eprintln!("lcr-gui: cannot bind {addr}: {e}");
            std::process::exit(1);
        }
    };
    let local = listener.local_addr().unwrap_or(addr);

    println!("lcr-gui {version}");
    println!("  listening on http://{}", local);
    for url in lan_urls(local.port()) {
        println!("  reachable at  {url}");
    }
    if args.read_only {
        println!("  read-only mode: state-changing requests will be rejected");
    }
    println!("  instrument: waiting for {transport}");
    println!("  press Ctrl-C to stop");

    if args.open {
        let _ = std::process::Command::new("xdg-open")
            .arg(format!("http://127.0.0.1:{}", local.port()))
            .spawn();
    }

    let shutdown = async {
        let _ = tokio::signal::ctrl_c().await;
        println!("\nlcr-gui: shutting down");
    };

    // Supervisor: keep retrying the instrument in the background while the HTTP
    // server already serves the dashboard.  Once it answers, start the actor.
    {
        let slot = Arc::clone(&handle_slot);
        let transport = transport.clone();
        tokio::spawn(async move {
            let mut announced = false;
            loop {
                let spec = transport.clone();
                let opened = tokio::task::spawn_blocking(move || {
                    let mut device = Et4510::open(&spec)?;
                    device.set_timeout(timeout);
                    device.prepare()?;
                    Ok::<Et4510, et4510::Error>(device)
                })
                .await;
                match opened {
                    Ok(Ok(device)) => {
                        let description = device
                            .clone_info()
                            .unwrap_or_else(|| "instrument".to_string());
                        let service = DeviceService::start(device, options.clone());
                        if let Ok(mut guard) = slot.write() {
                            *guard = Some(service.handle());
                        }
                        // The service owns the actor thread for the whole process
                        // lifetime; leaking it here is deliberate.
                        Box::leak(Box::new(service));
                        println!("lcr-gui: instrument connected — {description}");
                        break;
                    }
                    Ok(Err(error)) => {
                        if !announced {
                            eprintln!(
                                "lcr-gui: instrument not ready yet ({error}); retrying every 3 s"
                            );
                            announced = true;
                        }
                    }
                    Err(join_error) => {
                        if !announced {
                            eprintln!(
                                "lcr-gui: instrument probe task failed ({join_error}); retrying every 3 s"
                            );
                            announced = true;
                        }
                    }
                }
                tokio::time::sleep(Duration::from_secs(3)).await;
            }
        });
    }

    if let Err(e) = axum::serve(listener, app)
        .with_graceful_shutdown(shutdown)
        .await
    {
        eprintln!("lcr-gui: server error: {e}");
    }
}

fn init_tracing() {
    use tracing_subscriber::EnvFilter;
    let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("warn"));
    let _ = tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_writer(std::io::stderr)
        .with_ansi(false)
        .try_init();
}

/// Best-effort list of LAN URLs the dashboard is reachable at.
fn lan_urls(port: u16) -> Vec<String> {
    let mut urls = Vec::new();
    if let Ok(output) = std::process::Command::new("ip")
        .args(["-o", "addr", "show", "scope", "global"])
        .output()
    {
        for line in String::from_utf8_lossy(&output.stdout).lines() {
            let mut fields = line.split_whitespace();
            let _index = fields.next();
            let _device = fields.next();
            while let Some(field) = fields.next() {
                if field == "inet" {
                    if let Some(cidr) = fields.next() {
                        if let Some(address) = cidr.split('/').next() {
                            urls.push(format!("http://{address}:{port}"));
                        }
                    }
                }
            }
        }
    }
    urls
}

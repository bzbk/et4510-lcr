//! MCP (Model Context Protocol) server for the East Tester ET4510 LCR meter.
//!
//! Speaks JSON-RPC 2.0 over stdio, one message per line, exactly as the MCP
//! stdio transport specifies. Everything that is not a protocol message goes to
//! stderr, so the server is safe to spawn from an MCP client.
//!
//! ```sh
//! lcr-mcp --transport 'ssh://bzbk007@192.168.10.68'
//! lcr-mcp --transport sim:            # demo without hardware
//! lcr-mcp --read-only --transport serial:/dev/ttyACM0
//! ```

mod handlers;
mod jsonrpc;
mod tools;

use std::io::{BufRead, BufReader, Write};
use std::time::Duration;

use clap::Parser;
use et4510::{DeviceService, Et4510, ServiceOptions};
use serde_json::{Value, json};

use crate::handlers::Ctx;
use crate::jsonrpc::{Message, RpcError};

const SERVER_NAME: &str = "et4510-lcr";
const SERVER_VERSION: &str = env!("CARGO_PKG_VERSION");

#[derive(Debug, Parser)]
#[command(
    name = "lcr-mcp",
    version,
    about = "MCP server for the East Tester ET4510 LCR meter",
    long_about = None
)]
struct Args {
    /// Transport to the instrument: serial:/dev/ttyACM0, tcp://host:port,
    /// ssh://user@host[/dev/ttyACM0] or sim: (built-in simulator).
    #[arg(
        long,
        short = 't',
        env = "LCR_TRANSPORT",
        default_value = "serial:/dev/ttyACM0"
    )]
    transport: String,

    /// Reply timeout per SCPI command, in milliseconds.
    #[arg(long, default_value_t = 1500)]
    timeout_ms: u64,

    /// Expose only read-only tools.
    #[arg(long, default_value_t = false)]
    read_only: bool,

    /// Background acquisition rate, in Hz (0.5–50). The MCP tools perform thei
    /// own reads, so a low rate is enough to keep lcr_identify counters fresh
    /// and leaves the serial link to the dashboard.
    #[arg(long, default_value_t = 2.0)]
    rate_hz: f64,

    /// How often the full instrument state is refreshed, in milliseconds.
    #[arg(long, default_value_t = 15000)]
    status_ms: u64,

    /// Connection attempts before giving up at startup.
    #[arg(long, default_value_t = 3)]
    retries: u32,

    /// Run a short self-test against the configured transport and exit.
    #[arg(long, default_value_t = false)]
    selftest: bool,

    /// Verbose diagnostics on stderr.
    #[arg(long, default_value_t = false)]
    verbose: bool,
}

#[tokio::main]
async fn main() {
    let args = Args::parse();
    init_tracing(args.verbose);

    let transport = args.transport.clone();
    let timeout = Duration::from_millis(args.timeout_ms);
    let mut last_error = String::new();
    let mut device = None;
    for attempt in 1..=args.retries.max(1) {
        match open_device(&transport, timeout).await {
            Ok(opened) => {
                device = Some(opened);
                break;
            }
            Err(e) => {
                last_error = e.to_string();
                tracing::warn!(attempt, transport = %transport, error = %last_error, "could not open the instrument");
                if attempt < args.retries.max(1) {
                    tokio::time::sleep(Duration::from_secs(1)).await;
                }
            }
        }
    }
    let Some(device) = device else {
        eprintln!(
            "lcr-mcp: cannot open instrument {transport}: {last_error}\n\
             hint: use --transport sim: to run without hardware, or check the cable/SSH key."
        );
        std::process::exit(2);
    };

    let service = DeviceService::start(
        device,
        ServiceOptions {
            status_interval: Duration::from_millis(args.status_ms.max(250)),
            ..ServiceOptions::from_rate_hz(
                args.rate_hz,
                Duration::from_millis(args.status_ms.max(250)),
                5,
            )
        },
    );
    let handle = service.handle();

    let ctx = Ctx {
        handle: handle.clone(),
        read_only: args.read_only,
        version: SERVER_VERSION,
    };

    if args.selftest {
        match selftest(&ctx).await {
            Ok(report) => {
                println!("{}", serde_json::to_string_pretty(&report).unwrap());
                return;
            }
            Err(e) => {
                eprintln!("lcr-mcp: selftest failed: {e}");
                std::process::exit(1);
            }
        }
    }

    tracing::info!(
        transport = %transport,
        read_only = args.read_only,
        "lcr-mcp ready on stdio"
    );

    if let Err(e) = serve_stdio(&ctx).await {
        eprintln!("lcr-mcp: stdio loop error: {e}");
        std::process::exit(1);
    }
    // Keep the actor alive until the loop ends, then shut down cleanly.
    drop(service);
}

fn init_tracing(verbose: bool) {
    use tracing_subscriber::EnvFilter;
    let default = if verbose { "debug" } else { "warn" };
    let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new(default));
    let _ = tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_writer(std::io::stderr)
        .with_ansi(false)
        .try_init();
}

async fn open_device(transport: &str, timeout: Duration) -> et4510::Result<Et4510> {
    let spec = transport.to_string();
    tokio::task::spawn_blocking(move || {
        let mut device = Et4510::open(&spec)?;
        device.set_timeout(timeout);
        device.prepare()?;
        Ok(device)
    })
    .await
    .map_err(|e| et4510::Error::Io(std::io::Error::other(e.to_string())))?
}

async fn selftest(ctx: &Ctx) -> Result<Value, String> {
    let mut report = serde_json::Map::new();
    report.insert(
        "identify".into(),
        handlers::call(ctx, "lcr_identify", &json!({}))
            .await
            .map_err(|e| e.message)?
            .clone(),
    );
    report.insert(
        "capabilities".into(),
        handlers::call(ctx, "lcr_capabilities", &json!({}))
            .await
            .map_err(|e| e.message)?
            .clone(),
    );
    report.insert(
        "reading".into(),
        handlers::call(ctx, "lcr_read", &json!({}))
            .await
            .map_err(|e| e.message)?
            .clone(),
    );
    report.insert(
        "status".into(),
        handlers::call(ctx, "lcr_status", &json!({}))
            .await
            .map_err(|e| e.message)?
            .clone(),
    );
    Ok(Value::Object(report))
}

async fn serve_stdio(ctx: &Ctx) -> std::io::Result<()> {
    let stdin = std::io::stdin();
    let mut reader = BufReader::new(stdin.lock());
    let stdout = std::io::stdout();
    let mut out = stdout.lock();
    let mut line = String::new();

    loop {
        line.clear();
        let read = reader.read_line(&mut line)?;
        if read == 0 {
            break;
        }
        let message = match Message::parse(&line) {
            Ok(Some(message)) => message,
            Ok(None) => continue,
            Err(error) => {
                write_message(&mut out, &jsonrpc::failure(None, &error))?;
                continue;
            }
        };
        if message.is_notification() {
            tracing::debug!(method = %message.method, "notification");
            continue;
        }
        let response = handle(ctx, &message).await;
        if let Err(e) = write_message(&mut out, &response) {
            if e.kind() == std::io::ErrorKind::BrokenPipe {
                // The client went away; that is a normal shutdown.
                break;
            }
            return Err(e);
        }
    }
    Ok(())
}

fn write_message(out: &mut impl Write, value: &Value) -> std::io::Result<()> {
    let text = serde_json::to_string(value).unwrap_or_else(|_| {
        json!({"jsonrpc":"2.0","id":null,"error":{"code":-32603,"message":"serialisation failure"}})
            .to_string()
    });
    out.write_all(text.as_bytes())?;
    out.write_all(b"\n")?;
    out.flush()
}

async fn handle(ctx: &Ctx, message: &Message) -> Value {
    let id = message.id.clone().unwrap_or(Value::Null);
    match message.method.as_str() {
        "initialize" => {
            let requested = message
                .params
                .get("protocolVersion")
                .and_then(Value::as_str);
            let version = jsonrpc::negotiate_protocol_version(requested);
            jsonrpc::success(
                &id,
                jsonrpc::initialize_result(&version, SERVER_NAME, SERVER_VERSION),
            )
        }
        "ping" => jsonrpc::success(&id, json!({})),
        "tools/list" => {
            let tools: Vec<Value> = tools::catalogue()
                .into_iter()
                .filter(|tool| !ctx.read_only || tool.read_only)
                .map(|tool| {
                    json!({
                        "name": tool.name,
                        "title": tool.title,
                        "description": tool.description,
                        "inputSchema": tool.input_schema,
                    })
                })
                .collect();
            jsonrpc::success(&id, json!({"tools": tools}))
        }
        "tools/call" => {
            let Some(name) = message.params.get("name").and_then(Value::as_str) else {
                return jsonrpc::failure(
                    Some(&id),
                    &RpcError::invalid_params("tools/call needs a name"),
                );
            };
            let arguments = message
                .params
                .get("arguments")
                .cloned()
                .unwrap_or_else(|| json!({}));
            // A tool-level failure is reported inside the result (isError), so
            // the model can read the message instead of losing the call.
            match handlers::call(ctx, name, &arguments).await {
                Ok(result) => jsonrpc::success(&id, result),
                Err(error) if error.code == jsonrpc::INVALID_PARAMS => {
                    jsonrpc::failure(Some(&id), &error)
                }
                Err(error) => jsonrpc::success(
                    &id,
                    json!({
                        "content": [{"type": "text", "text": format!("{}: {}", name, error.message)}],
                        "isError": true
                    }),
                ),
            }
        }
        "resources/list" => {
            let resources = vec![
                json!({"uri": "lcr://status", "name": "Instrument status", "description": "Current front-panel configuration", "mimeType": "application/json"}),
                json!({"uri": "lcr://reading", "name": "Current reading", "description": "Latest measurement", "mimeType": "application/json"}),
                json!({"uri": "lcr://capabilities", "name": "Verified SCPI commands", "description": "Command table of the ET44/ET45 firmware", "mimeType": "application/json"}),
            ];
            jsonrpc::success(&id, json!({"resources": resources}))
        }
        "resources/read" => {
            let Some(uri) = message.params.get("uri").and_then(Value::as_str) else {
                return jsonrpc::failure(
                    Some(&id),
                    &RpcError::invalid_params("resources/read needs a uri"),
                );
            };
            match handlers::resource(ctx, uri).await {
                Ok(result) => jsonrpc::success(&id, result),
                Err(error) => jsonrpc::failure(Some(&id), &error),
            }
        }
        "prompts/list" => jsonrpc::success(&id, json!({"prompts": []})),
        "logging/setLevel" => jsonrpc::success(&id, json!({})),
        "completion/complete" => jsonrpc::success(&id, json!({"completion": {"values": []}})),
        other => jsonrpc::failure(Some(&id), &RpcError::method_not_found(other)),
    }
}

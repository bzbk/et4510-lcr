//! `lcr-cli` — command line client for the East Tester ET4510 LCR meter.
//!
//! The tool mirrors the whole verified SCPI surface of the `et4510` crate
//! (serial / TCP / SSH / built-in simulator) as subcommands.
//!
//! Two output modes:
//!
//! * human readable (default): aligned plain text on stdout;
//! * machine readable (`--json`): a single JSON document on stdout. Errors are
//!   reported as `{"ok":false,"error":"…"}` on stdout and the process exits
//!   with status 1.
//!
//! Examples:
//!
//! ```text
//! lcr-cli --transport sim: idn
//! lcr-cli --transport sim: set freq=2000 main=C aperture=FAST
//! lcr-cli --transport sim: sweep --start 100 --stop 10000 --points 5
//! lcr-cli --transport 'ssh://bzbk007@192.168.10.68' --json status
//! ```

use std::collections::BTreeMap;
use std::fmt;
use std::io::Write;
use std::process::ExitCode;
use std::sync::OnceLock;
use std::time::Duration;

use clap::{Args, Parser, Subcommand};
use et4510::protocol::to_si;
use et4510::{
    Aperture, BeepTone, ComparatorBin, ComparatorChannel, DisplayPage, Equivalent, Et4510,
    ListMode, ListPoint, MainParameter, MaxMinAvg, Quantity, Reading, ReadingMode,
    SecondaryParameter, Settings, SettingsPatch, StartMode, Status, SweepRequest, SweepResult,
    TransportSpec, TriggerSource, fmt_num, limits,
};
use serde_json::{Map, Value, json};

// ---------------------------------------------------------------------------
// error handling
// ---------------------------------------------------------------------------

/// Every fallible CLI operation returns this error.
#[derive(Debug)]
enum CliError {
    /// An argument or state problem raised by the CLI itself.
    Message(String),
    /// An error reported by the instrument driver.
    Meter(et4510::Error),
    /// Local I/O (stdout, CSV file, …).
    Io(std::io::Error),
    /// JSON (de)serialisation.
    Json(serde_json::Error),
}

impl fmt::Display for CliError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Message(message) => f.write_str(message),
            Self::Meter(error) => write!(f, "{error}"),
            Self::Io(error) => write!(f, "{error}"),
            Self::Json(error) => write!(f, "could not encode JSON: {error}"),
        }
    }
}

impl std::error::Error for CliError {}

impl From<et4510::Error> for CliError {
    fn from(error: et4510::Error) -> Self {
        Self::Meter(error)
    }
}

impl From<std::io::Error> for CliError {
    fn from(error: std::io::Error) -> Self {
        Self::Io(error)
    }
}

impl From<serde_json::Error> for CliError {
    fn from(error: serde_json::Error) -> Self {
        Self::Json(error)
    }
}

type CliResult<T> = Result<T, CliError>;

/// Shorthand for a CLI-side error message.
fn err(message: impl Into<String>) -> CliError {
    CliError::Message(message.into())
}

// ---------------------------------------------------------------------------
// command line definition
// ---------------------------------------------------------------------------

/// Keys accepted by `set KEY=VALUE` (in the order shown by `--help`/errors).
const SET_KEYS: &[&str] = &[
    "freq",
    "level",
    "bias",
    "main",
    "sec",
    "equ",
    "aperture",
    "range",
    "dev",
    "page",
    "comp",
    "beep",
    "beep-pass",
    "beep-fail",
    "start",
    "trigger-source",
    "remote",
    "max-min-avg",
    "list",
    "list-mode",
];

/// Keys accepted by `get <field>`.
const GET_KEYS_HELP: &str = "freq, level, bias, main, sec, equ, aperture, range, dev, page, \
     comp, beep, beep-pass, beep-fail, start, trigger-source, max-min-avg, list, list-mode, \
     comp-nominal, comp-bin, comp-tol-<CH> (CH: 1L, 1H, 2L, 2H, 3L, 3H, 2NDL, 2NDH)";

#[derive(Debug, Parser)]
#[command(
    name = "lcr-cli",
    version,
    about = "Command line client for the East Tester ET4510 LCR meter",
    long_about = None
)]
struct Cli {
    /// Instrument transport: serial:/dev/ttyACM0, tcp://host:port, ssh://user@host or sim:
    #[arg(
        long,
        global = true,
        env = "LCR_TRANSPORT",
        default_value = "serial:/dev/ttyACM0",
        value_name = "SPEC"
    )]
    transport: String,

    /// Reply timeout in milliseconds
    #[arg(long, global = true, default_value_t = 1500, value_name = "MS")]
    timeout_ms: u64,

    /// Emit machine readable JSON on stdout instead of text
    #[arg(long, global = true)]
    json: bool,

    /// Refuse every command that would modify the instrument
    #[arg(long, global = true)]
    read_only: bool,

    #[command(subcommand)]
    command: Cmd,
}

#[derive(Debug, Subcommand)]
enum Cmd {
    /// Print the parsed `*IDN?` fields
    Idn,
    /// Print the complete instrument state (settings, comparator, list)
    Status,
    /// Take a single measurement (primary/secondary value + front-panel string)
    Read,
    /// Print one reading per line until Ctrl-C
    Watch(WatchArgs),
    /// Apply one or more KEY=VALUE settings
    Set(SetArgs),
    /// Read a single field
    Get(GetArgs),
    /// Send `*TRG`
    Trigger,
    /// Beep immediately
    Beep,
    /// Run a frequency sweep
    Sweep(SweepArgs),
    /// List-scan configuration
    List(ListArgs),
    /// Comparator configuration and pass/fail bin
    Comparator(ComparatorArgs),
    /// Open/short correction (requires --yes)
    Correction(CorrectionArgs),
    /// Send raw SCPI command(s) and print the raw reply
    Raw(RawArgs),
    /// Print the documented SCPI command table
    Capabilities,
    /// Diagnose the link: open, *IDN?, :SYST:VERS?, *STB?, :FETC?
    Diag,
}

#[derive(Debug, Args)]
struct WatchArgs {
    /// Delay between readings in milliseconds
    #[arg(long, default_value_t = 200, value_name = "MS")]
    interval_ms: u64,
}

#[derive(Debug, Args)]
struct SetArgs {
    /// One or more KEY=VALUE pairs (e.g. freq=1000 main=L aperture=FAST)
    #[arg(required = true, value_name = "KEY=VALUE")]
    assignments: Vec<String>,
}

#[derive(Debug, Args)]
struct GetArgs {
    /// Field to read (see `--help` for the accepted keys)
    #[arg(value_name = "FIELD")]
    field: String,
}

#[derive(Debug, Args)]
struct SweepArgs {
    /// Start frequency in Hz
    #[arg(long, default_value_t = 10.0, value_name = "HZ")]
    start: f64,
    /// Stop frequency in Hz
    #[arg(long, default_value_t = 100_000.0, value_name = "HZ")]
    stop: f64,
    /// Number of frequency points (2..=501)
    #[arg(long, default_value_t = 41, value_name = "N")]
    points: usize,
    /// Use a linear frequency axis (default: logarithmic)
    #[arg(long)]
    linear: bool,
    /// Measurements averaged per point (1..=32)
    #[arg(long, default_value_t = 3, value_name = "N")]
    samples: usize,
    /// Settling delay after each frequency change, in milliseconds
    #[arg(long, default_value_t = 60, value_name = "MS")]
    settle_ms: u64,
    /// Write the result as CSV to this path
    #[arg(long, value_name = "PATH")]
    csv: Option<String>,
}

#[derive(Debug, Args)]
struct ListArgs {
    #[command(subcommand)]
    command: ListCmd,
}

#[derive(Debug, Subcommand)]
enum ListCmd {
    /// Show the seven sequence points (temporarily enables the list engine)
    Show,
    /// Write one sequence point
    Set(ListSetArgs),
    /// Enable the list sweep
    Enable,
    /// Disable the list sweep
    Disable,
    /// Set the list sweep mode
    Mode(ListModeArgs),
}

#[derive(Debug, Args)]
struct ListSetArgs {
    /// Sequence index (0..=6)
    #[arg(value_name = "IDX", allow_hyphen_values = true)]
    idx: String,
    /// Frequency in Hz
    #[arg(value_name = "FREQ", allow_hyphen_values = true)]
    freq: String,
    /// Lower limit (omitted, `--` or `none` = no limit)
    #[arg(value_name = "LOW", allow_hyphen_values = true)]
    low: Option<String>,
    /// Upper limit (omitted, `--` or `none` = no limit)
    #[arg(value_name = "HIGH", allow_hyphen_values = true)]
    high: Option<String>,
}

#[derive(Debug, Args)]
struct ListModeArgs {
    /// STEP or SEQUENCE
    #[arg(value_name = "MODE")]
    mode: String,
}

#[derive(Debug, Args)]
struct ComparatorArgs {
    /// Enable the comparator
    #[arg(long, conflicts_with = "off")]
    on: bool,
    /// Disable the comparator
    #[arg(long)]
    off: bool,
    /// Comparator nominal value (non-zero)
    #[arg(long, value_name = "VALUE")]
    nominal: Option<f64>,
    /// Tolerance channel in percent, repeatable (e.g. --tol 1L=-10)
    #[arg(long = "tol", value_name = "CH=PCT")]
    tol: Vec<String>,
    /// Clear a tolerance channel, repeatable (e.g. --clear 2NDH)
    #[arg(long = "clear", value_name = "CH")]
    clear: Vec<String>,
    /// Action: `bin` prints the last sorting result
    #[arg(value_name = "ACTION")]
    action: Option<String>,
}

#[derive(Debug, Args)]
struct CorrectionArgs {
    /// Confirm the destructive open/short correction
    #[arg(long)]
    yes: bool,
}

#[derive(Debug, Args)]
struct RawArgs {
    /// SCPI command token(s); joined with single spaces
    #[arg(required = true, allow_hyphen_values = true, value_name = "SCPI")]
    command: Vec<String>,
}

// ---------------------------------------------------------------------------
// entry point
// ---------------------------------------------------------------------------

fn main() -> ExitCode {
    restore_sigpipe_default();
    let raw_args = normalize_list_set_args(std::env::args().collect());
    let cli = Cli::parse_from(raw_args);
    match run(&cli) {
        Ok(code) => ExitCode::from(code),
        Err(error) => {
            if cli.json {
                // Written manually so the documented `{"ok":false,"error":…}`
                // field order is kept (serde_json's map sorts keys).
                let message = serde_json::to_string(&error.to_string())
                    .unwrap_or_else(|_| "\"internal error\"".to_string());
                let mut stdout = std::io::stdout();
                let _ = writeln!(stdout, "{{\"ok\":false,\"error\":{message}}}");
                let _ = stdout.flush();
            } else {
                eprintln!("error: {error}");
            }
            ExitCode::FAILURE
        }
    }
}

/// Rust ignores `SIGPIPE` by default, which turns `lcr-cli … | head` into a
/// panic on the first broken write. Restore the conventional CLI behaviour of
/// dying quietly instead.
#[cfg(unix)]
fn restore_sigpipe_default() {
    unsafe extern "C" {
        fn signal(signum: i32, handler: usize) -> usize;
    }
    const SIGPIPE: i32 = 13;
    const SIG_DFL: usize = 0;
    // SAFETY: `signal` with the default disposition is process-local and
    // async-signal-safe; the ABI matches every Unix libc.
    unsafe {
        signal(SIGPIPE, SIG_DFL);
    }
}

#[cfg(not(unix))]
fn restore_sigpipe_default() {}

/// `list set <idx> <freq> [<low>] [<high>]` uses a bare `--` as the "no limit"
/// placeholder, but clap always consumes `--` as the end-of-options marker and
/// never passes it to a positional argument. Rewrite those placeholders (only
/// when they appear after the index and frequency, and only in an adjacent
/// `list set` invocation) to the literal word `none`, which the argument
/// parser also understands.
fn normalize_list_set_args(mut args: Vec<String>) -> Vec<String> {
    let Some(list_pos) = args.iter().position(|token| token == "list") else {
        return args;
    };
    if args.get(list_pos + 1).map(String::as_str) != Some("set") {
        return args;
    }
    let mut seen_values = 0usize;
    for token in args.iter_mut().skip(list_pos + 2) {
        if token == "--" {
            if seen_values >= 2 {
                token.clear();
                token.push_str("none");
            }
        } else if !token.starts_with('-') || token == "-" {
            seen_values += 1;
        }
    }
    args
}

fn run(cli: &Cli) -> CliResult<u8> {
    match &cli.command {
        Cmd::Idn => cmd_idn(cli).map(|()| 0),
        Cmd::Status => cmd_status(cli).map(|()| 0),
        Cmd::Read => cmd_read(cli).map(|()| 0),
        Cmd::Watch(args) => cmd_watch(cli, args).map(|()| 0),
        Cmd::Set(args) => cmd_set(cli, args).map(|()| 0),
        Cmd::Get(args) => cmd_get(cli, args).map(|()| 0),
        Cmd::Trigger => cmd_trigger(cli).map(|()| 0),
        Cmd::Beep => cmd_beep(cli).map(|()| 0),
        Cmd::Sweep(args) => cmd_sweep(cli, args).map(|()| 0),
        Cmd::List(args) => cmd_list(cli, args).map(|()| 0),
        Cmd::Comparator(args) => cmd_comparator(cli, args).map(|()| 0),
        Cmd::Correction(args) => cmd_correction(cli, args).map(|()| 0),
        Cmd::Raw(args) => cmd_raw(cli, args).map(|()| 0),
        Cmd::Capabilities => cmd_capabilities(cli).map(|()| 0),
        Cmd::Diag => cmd_diag(cli),
    }
}

/// Rejects write commands in `--read-only` mode.
fn ensure_writable(cli: &Cli, what: &str) -> CliResult<()> {
    if cli.read_only {
        return Err(err(format!(
            "--read-only is set: refusing to run `{what}` because it modifies the instrument"
        )));
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// transport / device helpers
// ---------------------------------------------------------------------------

fn reply_timeout(cli: &Cli) -> Duration {
    Duration::from_millis(cli.timeout_ms)
}

/// Opens the transport without touching the instrument yet.
fn connect(cli: &Cli) -> CliResult<Et4510> {
    let spec = TransportSpec::parse(&cli.transport)
        .map_err(|error| err(format!("invalid transport {:?}: {error}", cli.transport)))?;
    let transport = spec.build().map_err(|error| {
        err(format!(
            "cannot open transport {:?}: {error}",
            cli.transport
        ))
    })?;
    Ok(Et4510::new(transport, reply_timeout(cli)))
}

/// Opens the transport and runs the `*IDN?` handshake.
fn open(cli: &Cli) -> CliResult<Et4510> {
    let mut device = connect(cli)?;
    device.prepare().map_err(|error| {
        err(format!(
            "instrument not responding on {:?}: {error}",
            cli.transport
        ))
    })?;
    Ok(device)
}

/// Fetches just the labels used to interpret a raw reading (cheap, unlike a
/// full `snapshot()` which would toggle the list engine).
fn label_settings(device: &mut Et4510) -> Settings {
    let mut settings = Settings::default();
    if let Ok(value) = device.main_parameter() {
        settings.main_parameter = value;
    }
    if let Ok(value) = device.secondary_parameter() {
        settings.secondary_parameter = value;
    }
    if let Ok(value) = device.equivalent() {
        settings.equivalent = value;
    }
    settings
}

fn is_simulation(spec: &str) -> bool {
    let spec = spec.trim();
    spec == "sim" || spec.starts_with("sim:")
}

// ---------------------------------------------------------------------------
// value parsing helpers
// ---------------------------------------------------------------------------

fn parse_number(name: &str, raw: &str) -> CliResult<f64> {
    let text = raw.trim();
    let value: f64 = text
        .parse()
        .map_err(|_| err(format!("invalid {name} {text:?}: expected a number")))?;
    if !value.is_finite() {
        return Err(err(format!(
            "invalid {name} {text:?}: expected a finite number"
        )));
    }
    Ok(value)
}

fn parse_on_off(name: &str, raw: &str) -> CliResult<bool> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "on" | "true" | "1" | "yes" | "enable" | "enabled" => Ok(true),
        "off" | "false" | "0" | "no" | "disable" | "disabled" => Ok(false),
        _ => Err(err(format!(
            "invalid {name} value {raw:?}: expected on or off"
        ))),
    }
}

fn parse_choice<T>(
    name: &str,
    raw: &str,
    choices: &str,
    parse: fn(&str) -> Option<T>,
) -> CliResult<T> {
    parse(raw.trim()).ok_or_else(|| {
        err(format!(
            "invalid {name} value {raw:?}: expected one of: {choices}"
        ))
    })
}

/// Parses the optional `low`/`high` limits of a list point (`--`/`none`/`-`
/// mean "no limit").
fn parse_limit(name: &str, raw: Option<&str>) -> CliResult<Option<f64>> {
    let Some(text) = raw.map(str::trim) else {
        return Ok(None);
    };
    if text.is_empty() {
        return Ok(None);
    }
    match text.to_ascii_lowercase().as_str() {
        "-" | "--" | "none" | "null" | "nan" => Ok(None),
        _ => parse_number(name, text).map(Some),
    }
}

// ---------------------------------------------------------------------------
// output / formatting helpers
// ---------------------------------------------------------------------------

fn print_json(value: &Value) -> CliResult<()> {
    println!("{}", serde_json::to_string_pretty(value)?);
    Ok(())
}

fn on_off(value: bool) -> &'static str {
    if value { "on" } else { "off" }
}

fn auto_lock(value: bool) -> &'static str {
    if value { "auto" } else { "lock" }
}

fn opt_num(value: Option<f64>) -> String {
    value.map(fmt_num).unwrap_or_else(|| "-".to_string())
}

fn tolerance_text(value: Option<f64>) -> String {
    value
        .map(|percent| format!("{} %", fmt_num(percent)))
        .unwrap_or_else(|| "-".to_string())
}

/// Human form of the comparator nominal value; the firmware uses 0 for "unset".
fn nominal_text(value: Option<f64>) -> String {
    match value {
        Some(value) if value == 0.0 => "0 (unset)".to_string(),
        Some(value) => fmt_num(value),
        None => "-".to_string(),
    }
}

fn bin_text(bin: Option<ComparatorBin>) -> String {
    bin.map(|bin| bin.label().to_string())
        .unwrap_or_else(|| "-".to_string())
}

fn quantity_text(quantity: &Quantity) -> String {
    if quantity.label.is_empty() {
        quantity.text.clone()
    } else {
        format!("{} {}", quantity.label, quantity.text)
    }
}

fn mode_label(mode: ReadingMode) -> &'static str {
    match mode {
        ReadingMode::Normal => "normal",
        ReadingMode::Deviation => "deviation",
        ReadingMode::Dcr => "dcr",
        ReadingMode::Unknown => "unknown",
    }
}

fn channel_choices() -> String {
    ComparatorChannel::all()
        .iter()
        .map(|channel| channel.label())
        .collect::<Vec<_>>()
        .join(", ")
}

/// Formats an epoch timestamp as local `HH:MM:SS.mmm`.
///
/// The timezone offset is read once from `date +%z` so the tool does not need a
/// date/time dependency; if that fails the clock is printed as UTC.
fn format_clock(unix_seconds: f64) -> String {
    format_hms(unix_seconds + local_offset_seconds() as f64)
}

/// Formats an epoch timestamp as UTC `HH:MM:SS.mmm`.
fn format_hms(unix_seconds: f64) -> String {
    let total_millis = (unix_seconds * 1000.0).round() as i64;
    let seconds = total_millis.div_euclid(1000);
    let millis = total_millis.rem_euclid(1000);
    let second_of_day = seconds.rem_euclid(86_400);
    let hours = second_of_day / 3600;
    let minutes = (second_of_day % 3600) / 60;
    let secs = second_of_day % 60;
    format!("{hours:02}:{minutes:02}:{secs:02}.{millis:03}")
}

fn local_offset_seconds() -> i64 {
    static OFFSET: OnceLock<i64> = OnceLock::new();
    *OFFSET.get_or_init(|| {
        std::process::Command::new("date")
            .arg("+%z")
            .output()
            .ok()
            .and_then(|output| String::from_utf8(output.stdout).ok())
            .and_then(|text| parse_utc_offset(text.trim()))
            .unwrap_or(0)
    })
}

fn parse_utc_offset(text: &str) -> Option<i64> {
    let (sign, rest) = match text.strip_prefix('-') {
        Some(rest) => (-1i64, rest),
        None => (1i64, text.strip_prefix('+')?),
    };
    if rest.len() != 4 {
        return None;
    }
    let hours: i64 = rest.get(..2)?.parse().ok()?;
    let minutes: i64 = rest.get(2..)?.parse().ok()?;
    if hours > 14 || minutes > 59 {
        return None;
    }
    Some(sign * (hours * 3600 + minutes * 60))
}

fn format_utc_offset(seconds: i64) -> String {
    let sign = if seconds < 0 { '-' } else { '+' };
    let abs = seconds.abs();
    format!("{sign}{:02}:{:02}", abs / 3600, (abs % 3600) / 60)
}

// ---------------------------------------------------------------------------
// idn / status / read / watch
// ---------------------------------------------------------------------------

fn cmd_idn(cli: &Cli) -> CliResult<()> {
    let mut device = open(cli)?;
    let info = device.info()?;
    if cli.json {
        return print_json(&json!({
            "ok": true,
            "device": info,
            "transport": device.transport_description(),
        }));
    }
    println!("manufacturer     : {}", info.manufacturer);
    println!("model            : {}", info.model);
    println!("firmware         : {}", info.firmware);
    println!("hardware         : {}", info.hardware);
    println!("serial           : {}", info.serial);
    println!("transport        : {}", device.transport_description());
    Ok(())
}

fn cmd_status(cli: &Cli) -> CliResult<()> {
    let mut device = open(cli)?;
    let status = device.snapshot()?;
    if cli.json {
        return print_json(&serde_json::to_value(&status)?);
    }
    print_status_human(&status);
    Ok(())
}

fn print_status_human(status: &Status) {
    let settings = &status.settings;
    println!(
        "transport        : {}",
        status.transport.as_deref().unwrap_or("-")
    );
    if let Some(device) = &status.device {
        println!(
            "device           : {} {} (firmware {}, hardware {}, serial {})",
            device.manufacturer, device.model, device.firmware, device.hardware, device.serial
        );
    }

    println!();
    println!("settings");
    println!("  {:<16} = {} Hz", "freq", fmt_num(settings.frequency_hz));
    println!("  {:<16} = {} mV", "level", fmt_num(settings.level_mv));
    println!("  {:<16} = {} mV", "bias", fmt_num(settings.bias_mv));
    println!("  {:<16} = {}", "main", settings.main_parameter.label());
    println!("  {:<16} = {}", "sec", settings.secondary_parameter.label());
    println!("  {:<16} = {}", "equ", settings.equivalent.label());
    println!("  {:<16} = {}", "aperture", settings.aperture.label());
    println!("  {:<16} = {}", "range", auto_lock(settings.range_auto));
    println!("  {:<16} = {}", "dev", on_off(settings.deviation_mode));
    let max_min_avg = if settings.max_min_avg.is_active() {
        match settings.max_min_avg_value {
            Some(value) => format!("{} ({})", settings.max_min_avg.label(), fmt_num(value)),
            None => settings.max_min_avg.label().to_string(),
        }
    } else {
        settings.max_min_avg.label().to_string()
    };
    println!("  {:<16} = {}", "max-min-avg", max_min_avg);
    println!("  {:<16} = {}", "page", settings.display_page.label());
    println!("  {:<16} = {}", "comp", on_off(settings.comparator_on));
    println!("  {:<16} = {}", "beep", on_off(settings.beeper_on));
    println!("  {:<16} = {}", "beep-pass", settings.beep_pass.label());
    println!("  {:<16} = {}", "beep-fail", settings.beep_fail.label());
    println!("  {:<16} = {}", "start", settings.start_mode.label());
    println!(
        "  {:<16} = {}",
        "trigger-source",
        settings.trigger_source.label()
    );
    println!("  {:<16} = {}", "list", on_off(settings.list_enabled));
    println!("  {:<16} = {}", "list-mode", settings.list_mode.label());
    println!("  {:<16} = unknown (write-only)", "remote");

    println!();
    println!("comparator");
    println!("  {:<16} = {}", "enabled", on_off(settings.comparator_on));
    println!(
        "  {:<16} = {}",
        "nominal",
        nominal_text(status.comparator.nominal)
    );
    for channel in ComparatorChannel::all() {
        let tolerance = status.comparator.tolerances.get(channel).copied().flatten();
        println!("  {:<16} = {}", channel.label(), tolerance_text(tolerance));
    }
    println!("  {:<16} = {}", "bin", bin_text(status.comparator.bin));

    println!();
    println!("list");
    println!("  {:<16} = {}", "enabled", on_off(settings.list_enabled));
    println!("  {:<16} = {}", "mode", settings.list_mode.label());
    println!(
        "  {:<5} {:>14} {:>12} {:>12}",
        "idx", "frequency_hz", "low", "high"
    );
    for point in &status.list {
        println!(
            "  {:<5} {:>14} {:>12} {:>12}",
            point.index,
            opt_num(point.frequency_hz),
            opt_num(point.low),
            opt_num(point.high)
        );
    }
}

fn cmd_read(cli: &Cli) -> CliResult<()> {
    let mut device = open(cli)?;
    let settings = label_settings(&mut device);
    let reading = device.reading(&settings)?;
    if cli.json {
        return print_json(&json!({"ok": true, "reading": reading}));
    }
    print_reading_human(&reading, &settings);
    Ok(())
}

fn print_reading_human(reading: &Reading, settings: &Settings) {
    println!("primary          : {}", quantity_text(&reading.primary));
    println!("secondary        : {}", quantity_text(&reading.secondary));
    println!("panel            : {}", reading.formatted);
    println!("mode             : {}", mode_label(reading.mode));
    println!("source           : {}", reading.source);
    println!(
        "raw primary      : {}",
        raw_number(reading.raw.primary, settings.primary_label_unit().1)
    );
    println!(
        "raw secondary    : {}",
        raw_number(reading.raw.secondary, settings.secondary_label_unit().1)
    );
}

fn raw_number(value: Option<f64>, unit: &str) -> String {
    match value {
        Some(value) if value.is_finite() => {
            if unit.is_empty() {
                format!("{value:.6e}")
            } else {
                format!("{value:.6e} {unit}")
            }
        }
        _ => "-".to_string(),
    }
}

fn cmd_watch(cli: &Cli, args: &WatchArgs) -> CliResult<()> {
    let interval_ms = args.interval_ms.max(10);
    let interval = Duration::from_millis(interval_ms);
    let mut device = open(cli)?;
    let settings = label_settings(&mut device);
    let mut stdout = std::io::stdout();
    if !cli.json {
        let offset = local_offset_seconds();
        eprintln!(
            "# {} — reading every {} ms, local time UTC{} (Ctrl-C to stop)",
            device.transport_description(),
            interval_ms,
            format_utc_offset(offset)
        );
    }
    loop {
        let reading = device.reading(&settings)?;
        if cli.json {
            writeln!(
                stdout,
                "{}",
                serde_json::to_string(&json!({"ok": true, "reading": reading}))?
            )?;
        } else {
            writeln!(
                stdout,
                "{}  {:<4}{:>12}  {:<4}{:>10}",
                format_clock(reading.timestamp),
                reading.primary.label,
                reading.primary.text,
                reading.secondary.label,
                reading.secondary.text
            )?;
        }
        stdout.flush()?;
        std::thread::sleep(interval);
    }
}

// ---------------------------------------------------------------------------
// set / get
// ---------------------------------------------------------------------------

struct Assignment {
    key: String,
    value: Value,
    human_value: String,
}

fn cmd_set(cli: &Cli, args: &SetArgs) -> CliResult<()> {
    ensure_writable(cli, "set")?;
    let mut patch = SettingsPatch::default();
    let mut applied: Vec<Assignment> = Vec::with_capacity(args.assignments.len());
    for assignment in &args.assignments {
        let (key, value) = assignment.split_once('=').ok_or_else(|| {
            err(format!(
                "invalid assignment {assignment:?}: expected KEY=VALUE (e.g. freq=1000)"
            ))
        })?;
        let key = key.trim().to_ascii_lowercase();
        let value = value.trim();
        if key.is_empty() {
            return Err(err(format!("invalid assignment {assignment:?}: empty key")));
        }
        let (json_value, human_value) = parse_setting(&key, value, &mut patch)?;
        applied.push(Assignment {
            key,
            value: json_value,
            human_value,
        });
    }
    patch.validate()?;

    let mut device = open(cli)?;
    device.apply_patch(&patch)?;
    if cli.json {
        let mut values = Map::new();
        for assignment in &applied {
            values.insert(assignment.key.clone(), assignment.value.clone());
        }
        let keys: Vec<&str> = applied
            .iter()
            .map(|assignment| assignment.key.as_str())
            .collect();
        return print_json(&json!({"ok": true, "applied": keys, "values": values}));
    }
    for assignment in &applied {
        println!("{:<16} = {}", assignment.key, assignment.human_value);
    }
    Ok(())
}

/// Translates one `KEY=VALUE` pair into the corresponding [`SettingsPatch`]
/// field and returns both the JSON value (for `--json`) and the human value.
fn parse_setting(key: &str, value: &str, patch: &mut SettingsPatch) -> CliResult<(Value, String)> {
    Ok(match key {
        "freq" => {
            let hz = parse_number("freq", value)?;
            patch.frequency_hz = Some(hz);
            (json!(hz), format!("{} Hz", fmt_num(hz)))
        }
        "level" => {
            let mv = parse_number("level", value)?;
            patch.level_mv = Some(mv);
            (json!(mv), format!("{} mV", fmt_num(mv)))
        }
        "bias" => {
            let mv = parse_number("bias", value)?;
            patch.bias_mv = Some(mv);
            (json!(mv), format!("{} mV", fmt_num(mv)))
        }
        "main" => {
            let parsed = parse_choice(
                "main",
                value,
                "AUTO, R, C, L, Z, DCR, ECAP",
                MainParameter::parse,
            )?;
            patch.main_parameter = Some(parsed);
            (json!(parsed.label()), parsed.label().to_string())
        }
        "sec" => {
            let parsed =
                parse_choice("sec", value, "X, D, Q, THR, ESR", SecondaryParameter::parse)?;
            patch.secondary_parameter = Some(parsed);
            (json!(parsed.label()), parsed.label().to_string())
        }
        "equ" => {
            let parsed = parse_choice("equ", value, "SER, PAL", Equivalent::parse)?;
            patch.equivalent = Some(parsed);
            (json!(parsed.label()), parsed.label().to_string())
        }
        "aperture" => {
            let parsed = parse_choice("aperture", value, "FAST, MED, SLOW", Aperture::parse)?;
            patch.aperture = Some(parsed);
            (json!(parsed.label()), parsed.label().to_string())
        }
        "range" => {
            let auto = match value.trim().to_ascii_lowercase().as_str() {
                "auto" | "on" | "true" | "1" => true,
                "lock" | "locked" | "off" | "false" | "0" => false,
                _ => {
                    return Err(err(format!(
                        "invalid range value {value:?}: expected auto or lock"
                    )));
                }
            };
            patch.range_auto = Some(auto);
            (json!(auto), auto_lock(auto).to_string())
        }
        "dev" => {
            let on = parse_on_off("dev", value)?;
            patch.deviation_mode = Some(on);
            (json!(on), on_off(on).to_string())
        }
        "page" => {
            let parsed = parse_choice("page", value, "MEAS, COMPset, SYSTem", DisplayPage::parse)?;
            patch.display_page = Some(parsed);
            (json!(parsed.label()), parsed.label().to_string())
        }
        "comp" => {
            let on = parse_on_off("comp", value)?;
            patch.comparator_on = Some(on);
            (json!(on), on_off(on).to_string())
        }
        "beep" => {
            let on = parse_on_off("beep", value)?;
            patch.beeper_on = Some(on);
            (json!(on), on_off(on).to_string())
        }
        "beep-pass" => {
            let parsed = parse_choice("beep-pass", value, "LON, SHO, OFF", BeepTone::parse)?;
            patch.beep_pass = Some(parsed);
            (json!(parsed.label()), parsed.label().to_string())
        }
        "beep-fail" => {
            let parsed = parse_choice("beep-fail", value, "LON, SHO, OFF", BeepTone::parse)?;
            patch.beep_fail = Some(parsed);
            (json!(parsed.label()), parsed.label().to_string())
        }
        "start" => {
            let parsed = parse_choice("start", value, "Default, LAST", StartMode::parse)?;
            patch.start_mode = Some(parsed);
            (json!(parsed.label()), parsed.label().to_string())
        }
        "trigger-source" => {
            let parsed = parse_choice(
                "trigger-source",
                value,
                "INT, MAN, EXT",
                TriggerSource::parse,
            )?;
            patch.trigger_source = Some(parsed);
            (json!(parsed.label()), parsed.label().to_string())
        }
        "remote" => {
            let on = parse_on_off("remote", value)?;
            patch.remote = Some(on);
            (json!(on), on_off(on).to_string())
        }
        "max-min-avg" => {
            let parsed =
                parse_choice("max-min-avg", value, "MAX, MIN, AVG, OFF", MaxMinAvg::parse)?;
            patch.max_min_avg = Some(parsed);
            (json!(parsed.label()), parsed.label().to_string())
        }
        "list" => {
            let on = parse_on_off("list", value)?;
            patch.list_enabled = Some(on);
            (json!(on), on_off(on).to_string())
        }
        "list-mode" => {
            let parsed = parse_choice("list-mode", value, "STEP, SEQUENCE", ListMode::parse)?;
            patch.list_mode = Some(parsed);
            (json!(parsed.label()), parsed.label().to_string())
        }
        other => {
            return Err(err(format!(
                "unknown key {other:?}; available keys: {}",
                SET_KEYS.join(", ")
            )));
        }
    })
}

fn cmd_get(cli: &Cli, args: &GetArgs) -> CliResult<()> {
    let key = args.field.trim().to_ascii_lowercase();
    if key == "remote" {
        return Err(err(
            "field `remote` is write-only: the firmware has no query for remote/local state \
             (use `set remote=on|off`)",
        ));
    }
    if !is_known_get_key(&key) {
        return Err(unknown_get_key(&key));
    }
    let mut device = open(cli)?;
    let (value, human) = match key.as_str() {
        "freq" => {
            let value = device.frequency_hz()?;
            (json!(value), format!("{} Hz", fmt_num(value)))
        }
        "level" => {
            let value = device.level_mv()?;
            (json!(value), format!("{} mV", fmt_num(value)))
        }
        "bias" => {
            let value = device.bias_mv()?;
            (json!(value), format!("{} mV", fmt_num(value)))
        }
        "main" => {
            let value = device.main_parameter()?;
            (json!(value.label()), value.label().to_string())
        }
        "sec" => {
            let value = device.secondary_parameter()?;
            (json!(value.label()), value.label().to_string())
        }
        "equ" => {
            let value = device.equivalent()?;
            (json!(value.label()), value.label().to_string())
        }
        "aperture" => {
            let value = device.aperture()?;
            (json!(value.label()), value.label().to_string())
        }
        "range" => {
            let value = device.range_auto()?;
            (json!(value), auto_lock(value).to_string())
        }
        "dev" => {
            let value = device.deviation_mode()?;
            (json!(value), on_off(value).to_string())
        }
        "page" => {
            let value = device.display_page()?;
            (json!(value.label()), value.label().to_string())
        }
        "comp" => {
            let value = device.comparator_on()?;
            (json!(value), on_off(value).to_string())
        }
        "beep" => {
            let value = device.beeper_on()?;
            (json!(value), on_off(value).to_string())
        }
        "beep-pass" => {
            let value = device.beep_pass()?;
            (json!(value.label()), value.label().to_string())
        }
        "beep-fail" => {
            let value = device.beep_fail()?;
            (json!(value.label()), value.label().to_string())
        }
        "start" => {
            let value = device.start_mode()?;
            (json!(value.label()), value.label().to_string())
        }
        "trigger-source" => {
            let value = device.trigger_source()?;
            (json!(value.label()), value.label().to_string())
        }
        "max-min-avg" => {
            let value = device.max_min_avg()?;
            (json!(value.label()), value.label().to_string())
        }
        "list" => {
            let value = device.list_enabled()?;
            (json!(value), on_off(value).to_string())
        }
        "list-mode" => {
            let value = device.list_mode()?;
            (json!(value.label()), value.label().to_string())
        }
        "comp-nominal" => {
            let value = device.comparator_nominal()?;
            (json!(value), nominal_text(value))
        }
        "comp-bin" => {
            let value = device.comparator_bin()?;
            let json_value = value.map(|bin| json!(bin.label())).unwrap_or(Value::Null);
            (json_value, bin_text(value))
        }
        other if other.starts_with("comp-tol-") => {
            let raw_channel = &other["comp-tol-".len()..];
            let channel = ComparatorChannel::parse(raw_channel).ok_or_else(|| {
                err(format!(
                    "unknown comparator channel {raw_channel:?}; expected one of: {}",
                    channel_choices()
                ))
            })?;
            let value = device.comparator_tolerance(channel)?;
            (json!(value), tolerance_text(value))
        }
        _ => return Err(unknown_get_key(&key)),
    };
    // Echo the canonical spelling for the dynamic comparator channels.
    let display_key = match key.strip_prefix("comp-tol-") {
        Some(channel) => format!(
            "comp-tol-{}",
            ComparatorChannel::parse(channel)
                .map(|channel| channel.label())
                .unwrap_or(channel)
        ),
        None => key.clone(),
    };
    if cli.json {
        print_json(&json!({"ok": true, "field": display_key, "value": value}))
    } else {
        println!("{display_key} = {human}");
        Ok(())
    }
}

fn is_known_get_key(key: &str) -> bool {
    matches!(
        key,
        "freq"
            | "level"
            | "bias"
            | "main"
            | "sec"
            | "equ"
            | "aperture"
            | "range"
            | "dev"
            | "page"
            | "comp"
            | "beep"
            | "beep-pass"
            | "beep-fail"
            | "start"
            | "trigger-source"
            | "max-min-avg"
            | "list"
            | "list-mode"
            | "comp-nominal"
            | "comp-bin"
    ) || key.starts_with("comp-tol-")
}

fn unknown_get_key(key: &str) -> CliError {
    err(format!(
        "unknown field {key:?}; available fields: {GET_KEYS_HELP}"
    ))
}

// ---------------------------------------------------------------------------
// trigger / beep / sweep
// ---------------------------------------------------------------------------

fn cmd_trigger(cli: &Cli) -> CliResult<()> {
    ensure_writable(cli, "trigger")?;
    let mut device = open(cli)?;
    device.trigger()?;
    if cli.json {
        print_json(&json!({"ok": true, "triggered": true}))
    } else {
        println!("triggered");
        Ok(())
    }
}

fn cmd_beep(cli: &Cli) -> CliResult<()> {
    ensure_writable(cli, "beep")?;
    let mut device = open(cli)?;
    device.beep()?;
    if cli.json {
        print_json(&json!({"ok": true, "beeped": true}))
    } else {
        println!("beep");
        Ok(())
    }
}

fn cmd_sweep(cli: &Cli, args: &SweepArgs) -> CliResult<()> {
    ensure_writable(cli, "sweep")?;
    let request = SweepRequest {
        start_hz: args.start,
        stop_hz: args.stop,
        points: args.points,
        log: !args.linear,
        samples: args.samples,
        settle_ms: args.settle_ms,
    };
    request.validate()?;

    let mut device = open(cli)?;
    let quiet = cli.json;
    let result = et4510::sweep_engine::run(&mut device, &request, |done, total, _point| {
        if !quiet && (done == 1 || done == total || done % 10 == 0) {
            eprintln!("  sweep {done}/{total}");
        }
    })?;

    if let Some(path) = &args.csv {
        write_sweep_csv(path, &result)?;
    }

    if cli.json {
        let mut document = match serde_json::to_value(&result)? {
            Value::Object(map) => map,
            _ => Map::new(),
        };
        document.insert("ok".to_string(), Value::Bool(true));
        document.insert("start_hz".to_string(), json!(request.start_hz));
        document.insert("stop_hz".to_string(), json!(request.stop_hz));
        document.insert("log".to_string(), json!(request.log));
        document.insert("samples".to_string(), json!(request.samples));
        document.insert("settle_ms".to_string(), json!(request.settle_ms));
        if let Some(path) = &args.csv {
            document.insert("csv".to_string(), json!(path));
        }
        return print_json(&Value::Object(document));
    }

    print_sweep_table(&result);
    if let Some(path) = &args.csv {
        println!("csv              : {path} ({} points)", result.points.len());
    }
    Ok(())
}

fn sweep_cell(value: Option<f64>) -> String {
    match value {
        Some(value) if value.is_finite() => to_si(value, "", 5).text,
        _ => "--".to_string(),
    }
}

fn print_sweep_table(result: &SweepResult) {
    let primary_header = with_unit(&result.primary_label, &result.primary_unit);
    let secondary_header = with_unit(&result.secondary_label, &result.secondary_unit);
    println!(
        "{:>12}  {:>16}  {:>16}",
        "frequency_hz", primary_header, secondary_header
    );
    for point in &result.points {
        println!(
            "{:>12}  {:>16}  {:>16}",
            fmt_num(point.frequency_hz),
            sweep_cell(point.primary),
            sweep_cell(point.secondary)
        );
    }
    println!(
        "sweep            : {} points in {:.2} s",
        result.points.len(),
        result.elapsed_s
    );
}

fn with_unit(label: &str, unit: &str) -> String {
    if unit.is_empty() {
        label.to_string()
    } else {
        format!("{label} ({unit})")
    }
}

fn write_sweep_csv(path: &str, result: &SweepResult) -> CliResult<()> {
    let mut text = String::from("frequency_hz,primary,secondary\n");
    for point in &result.points {
        let primary = point
            .primary
            .map(|value| format!("{value:.6e}"))
            .unwrap_or_default();
        let secondary = point
            .secondary
            .map(|value| format!("{value:.6e}"))
            .unwrap_or_default();
        text.push_str(&format!(
            "{},{},{}\n",
            fmt_num(point.frequency_hz),
            primary,
            secondary
        ));
    }
    std::fs::write(path, text).map_err(|error| err(format!("cannot write CSV {path:?}: {error}")))
}

// ---------------------------------------------------------------------------
// list
// ---------------------------------------------------------------------------

fn cmd_list(cli: &Cli, args: &ListArgs) -> CliResult<()> {
    match &args.command {
        ListCmd::Show => {
            let mut device = open(cli)?;
            let (enabled, mode, points) = read_list(&mut device)?;
            if cli.json {
                return print_json(&json!({
                    "ok": true,
                    "enabled": enabled,
                    "mode": mode.label(),
                    "points": points,
                }));
            }
            println!("list: enabled={} mode={}", on_off(enabled), mode.label());
            print_list_table(&points);
            Ok(())
        }
        ListCmd::Set(set) => {
            ensure_writable(cli, "list set")?;
            let point = parse_list_point(set)?;
            let mut device = open(cli)?;
            // The firmware only accepts `:LIST:PARA` while the list engine is
            // running; switch it on for the write and restore the old state.
            let already_enabled = device.list_enabled()?;
            if !already_enabled {
                device.set_list_enabled(true)?;
            }
            let written = device.set_list_point(&point);
            if !already_enabled {
                let _ = device.set_list_enabled(false);
            }
            written?;
            if cli.json {
                return print_json(&json!({"ok": true, "point": point}));
            }
            println!(
                "list[{}] frequency_hz={} low={} high={}",
                point.index,
                opt_num(point.frequency_hz),
                opt_num(point.low),
                opt_num(point.high)
            );
            Ok(())
        }
        ListCmd::Enable => {
            ensure_writable(cli, "list enable")?;
            let mut device = open(cli)?;
            device.set_list_enabled(true)?;
            output_list_enabled(cli, true)
        }
        ListCmd::Disable => {
            ensure_writable(cli, "list disable")?;
            let mut device = open(cli)?;
            device.set_list_enabled(false)?;
            output_list_enabled(cli, false)
        }
        ListCmd::Mode(mode_args) => {
            ensure_writable(cli, "list mode")?;
            let mode = parse_choice(
                "list mode",
                &mode_args.mode,
                "STEP, SEQUENCE",
                ListMode::parse,
            )?;
            let mut device = open(cli)?;
            device.set_list_mode(mode)?;
            if cli.json {
                return print_json(&json!({"ok": true, "list_mode": mode.label()}));
            }
            println!("list-mode = {}", mode.label());
            Ok(())
        }
    }
}

/// Reads all seven sequence points. The firmware only answers `:LIST:PARA n?`
/// while the list engine is enabled, so it is switched on for the read and
/// restored afterwards.
fn read_list(device: &mut Et4510) -> CliResult<(bool, ListMode, Vec<ListPoint>)> {
    let enabled = device.list_enabled()?;
    let mode = device.list_mode()?;
    if !enabled {
        device.set_list_enabled(true)?;
    }
    let points = device.list_points();
    if !enabled {
        let _ = device.set_list_enabled(false);
    }
    Ok((enabled, mode, points?))
}

fn print_list_table(points: &[ListPoint]) {
    println!(
        "  {:<5} {:>14} {:>12} {:>12}",
        "idx", "frequency_hz", "low", "high"
    );
    for point in points {
        println!(
            "  {:<5} {:>14} {:>12} {:>12}",
            point.index,
            opt_num(point.frequency_hz),
            opt_num(point.low),
            opt_num(point.high)
        );
    }
}

fn output_list_enabled(cli: &Cli, enabled: bool) -> CliResult<()> {
    if cli.json {
        return print_json(&json!({"ok": true, "list_enabled": enabled}));
    }
    println!("list {}", if enabled { "enabled" } else { "disabled" });
    Ok(())
}

fn parse_list_point(args: &ListSetArgs) -> CliResult<ListPoint> {
    let index: u8 = args.idx.trim().parse().map_err(|_| {
        err(format!(
            "invalid list index {:?}: expected an integer 0..={}",
            args.idx,
            limits::LIST_POINTS - 1
        ))
    })?;
    if usize::from(index) >= limits::LIST_POINTS {
        return Err(err(format!(
            "list index {index} out of range 0..={}",
            limits::LIST_POINTS - 1
        )));
    }
    let frequency_hz = parse_number("frequency", &args.freq)?;
    if !(limits::FREQUENCY_HZ_MIN..=limits::FREQUENCY_HZ_MAX).contains(&frequency_hz) {
        return Err(err(format!(
            "frequency {} Hz outside {}..{} Hz",
            fmt_num(frequency_hz),
            limits::FREQUENCY_HZ_MIN,
            limits::FREQUENCY_HZ_MAX
        )));
    }
    Ok(ListPoint {
        index,
        frequency_hz: Some(frequency_hz),
        low: parse_limit("low", args.low.as_deref())?,
        high: parse_limit("high", args.high.as_deref())?,
    })
}

// ---------------------------------------------------------------------------
// comparator / correction / raw
// ---------------------------------------------------------------------------

fn cmd_comparator(cli: &Cli, args: &ComparatorArgs) -> CliResult<()> {
    let action = match &args.action {
        Some(action) => {
            let action = action.trim().to_ascii_lowercase();
            if action != "bin" {
                return Err(err(format!(
                    "unknown comparator action {action:?}: only `bin` is accepted \
                     (or run `comparator` without an action to print the state)"
                )));
            }
            Some("bin")
        }
        None => None,
    };
    let modifying = args.on
        || args.off
        || args.nominal.is_some()
        || !args.tol.is_empty()
        || !args.clear.is_empty();
    if modifying {
        ensure_writable(cli, "comparator")?;
    }

    // Validate everything before opening the link.
    let tolerances = parse_tolerance_assignments(&args.tol)?;
    let clear = parse_channel_list(&args.clear)?;
    if let Some(nominal) = args.nominal {
        if !nominal.is_finite() || nominal == 0.0 {
            return Err(err(
                "nominal must be a non-zero finite number (the firmware rejects 0)",
            ));
        }
    }

    let mut device = open(cli)?;
    if args.on {
        device.set_comparator_on(true)?;
    }
    if args.off {
        device.set_comparator_on(false)?;
    }
    if let Some(nominal) = args.nominal {
        device.set_comparator_nominal(nominal)?;
    }
    for (channel, percent) in tolerances {
        device.set_comparator_tolerance(channel, percent)?;
    }
    for channel in clear {
        device.clear_comparator_tolerance(channel)?;
    }

    if action == Some("bin") {
        let bin = device.comparator_bin()?;
        if cli.json {
            return print_json(&json!({"ok": true, "bin": bin.map(|bin| bin.label())}));
        }
        println!("bin = {}", bin_text(bin));
        return Ok(());
    }

    let on = device.comparator_on()?;
    let nominal = device.comparator_nominal()?;
    let mut tolerances = BTreeMap::new();
    for channel in ComparatorChannel::all() {
        tolerances.insert(*channel, device.comparator_tolerance(*channel)?);
    }
    let bin = device.comparator_bin()?;
    if cli.json {
        return print_json(&json!({
            "ok": true,
            "on": on,
            "nominal": nominal,
            "tolerances": tolerances,
            "bin": bin.map(|bin| bin.label()),
        }));
    }
    print_comparator_human(on, nominal, &tolerances, bin);
    Ok(())
}

fn print_comparator_human(
    on: bool,
    nominal: Option<f64>,
    tolerances: &BTreeMap<ComparatorChannel, Option<f64>>,
    bin: Option<ComparatorBin>,
) {
    println!("comparator       : {}", on_off(on));
    println!("nominal          : {}", nominal_text(nominal));
    for channel in ComparatorChannel::all() {
        let tolerance = tolerances.get(channel).copied().flatten();
        println!("  {:<16} = {}", channel.label(), tolerance_text(tolerance));
    }
    println!("bin              : {}", bin_text(bin));
}

fn parse_tolerance_assignments(entries: &[String]) -> CliResult<Vec<(ComparatorChannel, f64)>> {
    let mut parsed = Vec::with_capacity(entries.len());
    for entry in entries {
        let (channel, percent) = entry.split_once('=').ok_or_else(|| {
            err(format!(
                "invalid --tol {entry:?}: expected CH=PCT (e.g. 1L=-10)"
            ))
        })?;
        let channel = ComparatorChannel::parse(channel).ok_or_else(|| {
            err(format!(
                "unknown comparator channel {channel:?}; expected one of: {}",
                channel_choices()
            ))
        })?;
        let percent = parse_number("tolerance", percent)?;
        if !(limits::TOLERANCE_PCT_MIN..=limits::TOLERANCE_PCT_MAX).contains(&percent) {
            return Err(err(format!(
                "tolerance {} % outside {}..{} %",
                fmt_num(percent),
                limits::TOLERANCE_PCT_MIN,
                limits::TOLERANCE_PCT_MAX
            )));
        }
        parsed.push((channel, percent));
    }
    Ok(parsed)
}

fn parse_channel_list(entries: &[String]) -> CliResult<Vec<ComparatorChannel>> {
    entries
        .iter()
        .map(|entry| {
            ComparatorChannel::parse(entry).ok_or_else(|| {
                err(format!(
                    "unknown comparator channel {entry:?}; expected one of: {}",
                    channel_choices()
                ))
            })
        })
        .collect()
}

fn cmd_correction(cli: &Cli, args: &CorrectionArgs) -> CliResult<()> {
    if !args.yes {
        return Err(err(
            "open/short correction overwrites the stored correction data; \
             re-run with --yes after making sure the fixture is open or shorted as required",
        ));
    }
    ensure_writable(cli, "correction")?;
    let mut device = open(cli)?;
    let original_timeout = device.timeout();
    // The correction command runs the full frequency table and is slow.
    device.set_timeout(original_timeout.max(Duration::from_secs(120)));
    let result = device.execute_correction();
    device.set_timeout(original_timeout);
    result?;
    if cli.json {
        print_json(&json!({"ok": true, "correction": "executed"}))
    } else {
        println!("correction executed");
        Ok(())
    }
}

fn cmd_raw(cli: &Cli, args: &RawArgs) -> CliResult<()> {
    // Raw SCPI can write anything, so it is treated as a write command.
    ensure_writable(cli, "raw")?;
    let command = args.command.join(" ").trim().to_string();
    if command.is_empty() {
        return Err(err("empty SCPI command"));
    }
    let mut device = open(cli)?;
    let reply = device.raw(&command)?;
    if cli.json {
        return print_json(&json!({
            "ok": true,
            "reply": reply.reply,
            "elapsed_ms": reply.elapsed_ms,
        }));
    }
    println!("{}", reply.reply);
    Ok(())
}

// ---------------------------------------------------------------------------
// capabilities / diag
// ---------------------------------------------------------------------------

fn cmd_capabilities(cli: &Cli) -> CliResult<()> {
    let commands: Vec<Value> = et4510::COMMAND_DOCS
        .iter()
        .map(|doc| {
            json!({
                "name": doc.name,
                "scpi": doc.scpi,
                "description": doc.description,
            })
        })
        .collect();
    let simulated = is_simulation(&cli.transport);
    if cli.json {
        return print_json(&json!({
            "ok": true,
            "transport": cli.transport,
            "simulated": simulated,
            "limits": et4510::Limits::default(),
            "features": {
                "sweep": true,
                "list": true,
                "comparator": true,
                "correction": true,
            },
            "commands": commands,
        }));
    }

    let name_width = et4510::COMMAND_DOCS
        .iter()
        .map(|doc| doc.name.len())
        .chain(std::iter::once("name".len()))
        .max()
        .unwrap_or(4);
    let scpi_width = et4510::COMMAND_DOCS
        .iter()
        .map(|doc| doc.scpi.len())
        .chain(std::iter::once("scpi".len()))
        .max()
        .unwrap_or(4);
    println!(
        "{:<name_width$}  {:<scpi_width$}  {}",
        "name", "scpi", "description"
    );
    for doc in et4510::COMMAND_DOCS {
        println!(
            "{:<name_width$}  {:<scpi_width$}  {}",
            doc.name, doc.scpi, doc.description
        );
    }
    println!();
    println!(
        "{} documented commands; transport {} ({})",
        et4510::COMMAND_DOCS.len(),
        cli.transport,
        if simulated { "simulated" } else { "hardware" }
    );
    println!(
        "limits: frequency {}..{} Hz, level {}..{} mV, bias {}..{} mV",
        limits::FREQUENCY_HZ_MIN,
        limits::FREQUENCY_HZ_MAX,
        limits::LEVEL_MV_MIN,
        limits::LEVEL_MV_MAX,
        limits::BIAS_MV_MIN,
        limits::BIAS_MV_MAX
    );
    Ok(())
}

struct DiagCheck {
    step: &'static str,
    ok: bool,
    detail: String,
}

impl DiagCheck {
    fn pass(step: &'static str, detail: impl Into<String>) -> Self {
        Self {
            step,
            ok: true,
            detail: detail.into(),
        }
    }

    fn fail(step: &'static str, detail: impl Into<String>) -> Self {
        Self {
            step,
            ok: false,
            detail: detail.into(),
        }
    }
}

fn cmd_diag(cli: &Cli) -> CliResult<u8> {
    let mut checks: Vec<DiagCheck> = Vec::new();

    let spec = match TransportSpec::parse(&cli.transport) {
        Ok(spec) => spec,
        Err(error) => {
            checks.push(DiagCheck::fail(
                "open",
                format!("invalid transport {:?}: {error}", cli.transport),
            ));
            return print_diag(cli, checks);
        }
    };
    let transport = match spec.build() {
        Ok(transport) => transport,
        Err(error) => {
            checks.push(DiagCheck::fail(
                "open",
                format!("cannot open {:?}: {error}", cli.transport),
            ));
            return print_diag(cli, checks);
        }
    };
    let mut device = Et4510::new(transport, reply_timeout(cli));
    checks.push(DiagCheck::pass("open", device.transport_description()));

    match device.query("*IDN?") {
        Ok(reply) => match et4510::DeviceInfo::parse_idn(&reply) {
            Ok(info) => checks.push(DiagCheck::pass(
                "*IDN?",
                format!(
                    "{} {} firmware {} serial {}",
                    info.manufacturer, info.model, info.firmware, info.serial
                ),
            )),
            Err(error) => checks.push(DiagCheck::fail(
                "*IDN?",
                format!("unparsable reply {:?}: {error}", reply.trim()),
            )),
        },
        Err(error) => checks.push(DiagCheck::fail("*IDN?", error.to_string())),
    }

    match device.scpi_version() {
        Ok(reply) => checks.push(DiagCheck::pass(":SYST:VERS?", reply)),
        Err(error) => checks.push(DiagCheck::fail(":SYST:VERS?", error.to_string())),
    }

    match device.status_token() {
        Ok(reply) => checks.push(DiagCheck::pass("*STB?", reply)),
        Err(error) => checks.push(DiagCheck::fail("*STB?", error.to_string())),
    }

    match device.query(":FETC?") {
        Ok(reply) => match et4510::RawReading::parse(&reply) {
            Ok(reading) => checks.push(DiagCheck::pass(
                ":FETC?",
                format!(
                    "{} (primary={:?}, secondary={:?})",
                    reply.trim(),
                    reading.primary,
                    reading.secondary
                ),
            )),
            Err(error) => checks.push(DiagCheck::fail(
                ":FETC?",
                format!("unparsable reply {:?}: {error}", reply.trim()),
            )),
        },
        Err(error) => checks.push(DiagCheck::fail(":FETC?", error.to_string())),
    }

    print_diag(cli, checks)
}

fn print_diag(cli: &Cli, checks: Vec<DiagCheck>) -> CliResult<u8> {
    let ok = checks.iter().all(|check| check.ok);
    if cli.json {
        let checks_json: Vec<Value> = checks
            .iter()
            .map(|check| {
                json!({
                    "step": check.step,
                    "ok": check.ok,
                    "detail": check.detail,
                })
            })
            .collect();
        print_json(&json!({
            "ok": ok,
            "transport": cli.transport,
            "checks": checks_json,
            "result": if ok { "OK" } else { "FAIL" },
        }))?;
    } else {
        println!("transport        : {}", cli.transport);
        for check in &checks {
            println!(
                "  [{}] {:<12} {}",
                if check.ok { " OK " } else { "FAIL" },
                check.step,
                check.detail
            );
        }
        println!("result           : {}", if ok { "OK" } else { "FAIL" });
    }
    Ok(if ok { 0 } else { 1 })
}

// ---------------------------------------------------------------------------
// tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use clap::CommandFactory;

    #[test]
    fn cli_definition_is_valid() {
        Cli::command().debug_assert();
    }

    #[test]
    fn list_set_double_dash_placeholder() {
        let argv = [
            "lcr-cli",
            "--transport",
            "sim:",
            "list",
            "set",
            "0",
            "1000",
            "--",
            "2000",
        ]
        .into_iter()
        .map(str::to_string)
        .collect();
        let cli = Cli::parse_from(normalize_list_set_args(argv));
        match cli.command {
            Cmd::List(list) => match list.command {
                ListCmd::Set(set) => {
                    assert_eq!(set.idx, "0");
                    assert_eq!(set.freq, "1000");
                    assert_eq!(set.low.as_deref(), Some("none"));
                    assert_eq!(set.high.as_deref(), Some("2000"));
                }
                _ => panic!("expected `list set`"),
            },
            _ => panic!("expected `list`"),
        }
    }

    #[test]
    fn formats_clock() {
        assert_eq!(format_hms(0.0), "00:00:00.000");
        assert_eq!(format_hms(3_661.5), "01:01:01.500");
        assert_eq!(format_hms(86_400.0 + 12.0 * 3600.0), "12:00:00.000");
    }

    #[test]
    fn parses_utc_offsets() {
        assert_eq!(parse_utc_offset("+0800"), Some(28_800));
        assert_eq!(parse_utc_offset("-0530"), Some(-19_800));
        assert_eq!(parse_utc_offset("nope"), None);
    }

    #[test]
    fn parses_limit_placeholders() {
        assert_eq!(parse_limit("low", None).unwrap(), None);
        assert_eq!(parse_limit("low", Some("--")).unwrap(), None);
        assert_eq!(parse_limit("low", Some("none")).unwrap(), None);
        assert_eq!(parse_limit("low", Some("-10")).unwrap(), Some(-10.0));
        assert!(parse_limit("low", Some("abc")).is_err());
    }
}

//! Blocking client for the ET4510: one method per verified SCPI command.

use std::time::{Duration, Instant};

use crate::error::{Error, Result};
use crate::model::{
    ComparatorState, DeviceInfo, DisplayReadout, ListPoint, RawReading, Reading, Settings, Status,
};
use crate::protocol::{
    self, Aperture, BeepTone, ComparatorBin, ComparatorChannel, DisplayPage, Equivalent, ListMode,
    MainParameter, MaxMinAvg, Reply, SecondaryParameter, StartMode, TriggerSource, limits,
};
use crate::transport::{Transport, TransportSpec};

/// Default reply timeout. Polling a healthy meter answers in ~2 ms; the SSH
/// transport adds a little, and the first command after connect can be slow.
pub const DEFAULT_TIMEOUT: Duration = Duration::from_millis(1500);

/// A connected ET4510.
pub struct Et4510 {
    transport: Box<dyn Transport>,
    timeout: Duration,
    info: Option<DeviceInfo>,
}

impl Et4510 {
    pub fn new(transport: Box<dyn Transport>, timeout: Duration) -> Self {
        Self {
            transport,
            timeout,
            info: None,
        }
    }

    /// Opens the transport described by `spec` (see [`TransportSpec`]).
    pub fn open(spec: &str) -> Result<Self> {
        let spec = TransportSpec::parse(spec)?;
        let transport = spec.build()?;
        let mut dev = Self::new(transport, DEFAULT_TIMEOUT);
        dev.prepare()?;
        Ok(dev)
    }

    /// Drains stale bytes and switches the instrument into a known clean state.
    pub fn prepare(&mut self) -> Result<()> {
        self.transport.drain()?;
        // A *IDN? round-trip proves the link and flushes any partial frame.
        let idn = self.query("*IDN?")?;
        self.info = Some(DeviceInfo::parse_idn(&idn)?);
        Ok(())
    }

    pub fn transport_description(&self) -> String {
        self.transport.describe()
    }

    pub fn timeout(&self) -> Duration {
        self.timeout
    }

    pub fn set_timeout(&mut self, timeout: Duration) {
        self.timeout = timeout;
    }

    /// Reconnects the underlying link (serial reopen / new ssh child).
    pub fn reconnect(&mut self) -> Result<()> {
        self.transport.reopen()?;
        self.prepare()
    }

    // -- low level ---------------------------------------------------------

    /// One command round-trip that preserves the raw reply bytes (needed by
    /// the HTTP bridge, whose peer re-encodes GBK panel strings).
    pub fn exchange_bytes(&mut self, command: &str) -> Result<RawExchange> {
        let mut payload = command.trim().as_bytes().to_vec();
        payload.extend_from_slice(protocol::TERMINATOR.as_bytes());
        let started = Instant::now();
        self.transport.write_all(&payload)?;
        match self.transport.read_line(self.timeout)? {
            Some(raw) => Ok(RawExchange {
                reply: Reply::parse(&raw),
                bytes: raw,
                elapsed_ms: started.elapsed().as_secs_f64() * 1e3,
            }),
            None => {
                // A late reply would desynchronise the next command.
                let _ = self.transport.drain();
                Err(Error::Timeout {
                    command: command.trim().to_string(),
                    elapsed: started.elapsed(),
                })
            }
        }
    }

    /// Sends one command and returns the classified reply.
    pub fn exchange(&mut self, command: &str) -> Result<Reply> {
        let exchange = self.exchange_bytes(command)?;
        match exchange.reply {
            Reply::UnknownCommand => Err(Error::Unsupported {
                command: command.trim().to_string(),
                reply: protocol::CMD_ERR.to_string(),
            }),
            Reply::ExecutionError => Err(Error::Execution {
                command: command.trim().to_string(),
                reply: protocol::EXEC_ERR.to_string(),
            }),
            Reply::Empty => Err(Error::Timeout {
                command: command.trim().to_string(),
                elapsed: self.timeout,
            }),
            other => Ok(other),
        }
    }

    /// Sends a query and returns the decoded value string.
    pub fn query(&mut self, command: &str) -> Result<String> {
        match self.exchange(command)? {
            Reply::Value(v) => Ok(v),
            other => Err(Error::UnexpectedReply {
                command: command.to_string(),
                reply: match other {
                    Reply::Success => protocol::EXEC_OK.to_string(),
                    Reply::Empty => "<empty>".to_string(),
                    _ => "<unexpected>".to_string(),
                },
            }),
        }
    }

    /// Sends a set command and requires `exec success`.
    pub fn exec(&mut self, command: &str) -> Result<()> {
        match self.exchange(command)? {
            Reply::Success => Ok(()),
            other => Err(Error::UnexpectedReply {
                command: command.to_string(),
                reply: match other {
                    Reply::Value(v) => v,
                    _ => "<unexpected>".to_string(),
                },
            }),
        }
    }

    fn query_f64(&mut self, command: &str) -> Result<f64> {
        let raw = self.query(command)?;
        raw.trim()
            .parse::<f64>()
            .map_err(|_| Error::parse("number", raw))
    }

    fn query_bool(&mut self, command: &str) -> Result<bool> {
        let raw = self.query(command)?;
        match raw.trim().to_ascii_uppercase().as_str() {
            "ON" | "1" | "TRUE" => Ok(true),
            "OFF" | "0" | "FALSE" => Ok(false),
            _ => Err(Error::parse("boolean", raw)),
        }
    }

    fn query_enum<T>(&mut self, command: &str, parse: impl Fn(&str) -> Option<T>) -> Result<T> {
        let raw = self.query(command)?;
        parse(&raw).ok_or_else(|| Error::parse("enumerated value", raw))
    }

    // -- identity ----------------------------------------------------------

    /// Cached identity, refreshed with a `*IDN?` round-trip the first time.
    pub fn info(&mut self) -> Result<DeviceInfo> {
        if let Some(info) = &self.info {
            return Ok(info.clone());
        }
        let idn = self.query("*IDN?")?;
        let info = DeviceInfo::parse_idn(&idn)?;
        self.info = Some(info.clone());
        Ok(info)
    }

    /// Identity without touching the link (empty until [`Self::prepare`] ran).
    pub fn clone_info(&self) -> Option<String> {
        self.info.as_ref().map(|i| {
            format!(
                "{} {} (fw {}, hw {}, SN {})",
                i.manufacturer, i.model, i.firmware, i.hardware, i.serial
            )
        })
    }

    /// Raw `*STB?` token, e.g. `DO_MEASURE`.
    pub fn status_token(&mut self) -> Result<String> {
        self.query("*STB?")
    }

    pub fn scpi_version(&mut self) -> Result<String> {
        self.query(":SYST:VERS?")
    }

    // -- measurement -------------------------------------------------------

    /// `:FETC?` – primary/secondary values in base SI units.
    pub fn fetch_raw(&mut self) -> Result<RawReading> {
        let raw = self.query(":FETC?")?;
        RawReading::parse(&raw)
    }

    /// Undocumented but present on this firmware: the GBK front-panel readout.
    pub fn fetch_display(&mut self) -> Result<DisplayReadout> {
        let raw = self.query(":FETC:INT?")?;
        DisplayReadout::parse(&raw)
    }

    /// Full reading, combining both fetch commands with the given settings.
    pub fn reading(&mut self, settings: &Settings) -> Result<Reading> {
        let raw = self.fetch_raw()?;
        let display = self.fetch_display().ok();
        Ok(Reading::combine(raw, display, settings))
    }

    /// `*TRG` – generate one trigger (needed when `:SYST:SOUR MAN`).
    pub fn trigger(&mut self) -> Result<()> {
        self.exec("*TRG")
    }

    // -- aperture ----------------------------------------------------------

    pub fn aperture(&mut self) -> Result<Aperture> {
        self.query_enum(":APER?", Aperture::parse)
    }

    pub fn set_aperture(&mut self, value: Aperture) -> Result<()> {
        self.exec(&format!(":APER {}", value.scpi()))
    }

    // -- test signal -------------------------------------------------------

    pub fn frequency_hz(&mut self) -> Result<f64> {
        self.query_f64(":FREQ:CW?")
    }

    pub fn set_frequency_hz(&mut self, hz: f64) -> Result<()> {
        if !(limits::FREQUENCY_HZ_MIN..=limits::FREQUENCY_HZ_MAX).contains(&hz) {
            return Err(Error::invalid(format!("frequency {hz} Hz out of range")));
        }
        self.exec(&format!(":FREQ:CW {}", fmt_num(hz)))
    }

    pub fn level_mv(&mut self) -> Result<f64> {
        self.query_f64(":VOLT:LEV?")
    }

    pub fn set_level_mv(&mut self, mv: f64) -> Result<()> {
        if !(limits::LEVEL_MV_MIN..=limits::LEVEL_MV_MAX).contains(&mv) {
            return Err(Error::invalid(format!("level {mv} mV out of range")));
        }
        self.exec(&format!(":VOLT:LEV {}", fmt_num(mv)))
    }

    pub fn bias_mv(&mut self) -> Result<f64> {
        self.query_f64(":BIAS:VOLT:LEV?")
    }

    pub fn set_bias_mv(&mut self, mv: f64) -> Result<()> {
        if !(limits::BIAS_MV_MIN..=limits::BIAS_MV_MAX).contains(&mv) {
            return Err(Error::invalid(format!("bias {mv} mV out of range")));
        }
        self.exec(&format!(":BIAS:VOLT:LEV {}", fmt_num(mv)))
    }

    // -- function ----------------------------------------------------------

    pub fn main_parameter(&mut self) -> Result<MainParameter> {
        self.query_enum(":FUNC:IMP:A?", MainParameter::parse)
    }

    pub fn set_main_parameter(&mut self, value: MainParameter) -> Result<()> {
        self.exec(&format!(":FUNC:IMP:A {}", value.scpi()))
    }

    pub fn secondary_parameter(&mut self) -> Result<SecondaryParameter> {
        self.query_enum(":FUNC:IMP:B?", SecondaryParameter::parse)
    }

    pub fn set_secondary_parameter(&mut self, value: SecondaryParameter) -> Result<()> {
        self.exec(&format!(":FUNC:IMP:B {}", value.scpi()))
    }

    pub fn equivalent(&mut self) -> Result<Equivalent> {
        self.query_enum(":FUNC:IMP:EQU?", Equivalent::parse)
    }

    pub fn set_equivalent(&mut self, value: Equivalent) -> Result<()> {
        self.exec(&format!(":FUNC:IMP:EQU {}", value.scpi()))
    }

    pub fn range_auto(&mut self) -> Result<bool> {
        self.query_bool(":FUNC:IMP:RANG:AUTO?")
    }

    pub fn set_range_auto(&mut self, auto: bool) -> Result<()> {
        self.exec(&format!(
            ":FUNC:IMP:RANG:AUTO {}",
            if auto { "ON" } else { "OFF" }
        ))
    }

    pub fn deviation_mode(&mut self) -> Result<bool> {
        self.query_bool(":FUNC:DEV:MODE?")
    }

    pub fn set_deviation_mode(&mut self, on: bool) -> Result<()> {
        self.exec(&format!(":FUNC:DEV:MODE {}", if on { "ON" } else { "OFF" }))
    }

    pub fn max_min_avg(&mut self) -> Result<MaxMinAvg> {
        self.query_enum(":FUNC:COM?", MaxMinAvg::parse)
    }

    pub fn set_max_min_avg(&mut self, value: MaxMinAvg) -> Result<()> {
        self.exec(&format!(":FUNC:COM {}", value.scpi()))
    }

    pub fn max_min_avg_value(&mut self) -> Result<Option<f64>> {
        let raw = self.query(":FUNC:COMV?")?;
        let t = raw.trim();
        if t.is_empty() || t == protocol::CMD_ERR || t.contains("OL") || t.chars().all(|c| c == '-')
        {
            return Ok(None);
        }
        Ok(t.parse::<f64>().ok())
    }

    // -- display -----------------------------------------------------------

    pub fn display_page(&mut self) -> Result<DisplayPage> {
        self.query_enum(":DISP:PAGE?", DisplayPage::parse)
    }

    pub fn set_display_page(&mut self, page: DisplayPage) -> Result<()> {
        self.exec(&format!(":DISP:PAGE {}", page.scpi()))
    }

    // -- comparator --------------------------------------------------------

    pub fn comparator_on(&mut self) -> Result<bool> {
        self.query_bool(":COMP:STAT?")
    }

    pub fn set_comparator_on(&mut self, on: bool) -> Result<()> {
        self.exec(&format!(":COMP:STAT {}", if on { "ON" } else { "OFF" }))
    }

    pub fn comparator_nominal(&mut self) -> Result<Option<f64>> {
        let raw = self.query(":COMP:TOLERANCE:NOM?")?;
        Ok(raw.trim().parse::<f64>().ok())
    }

    pub fn set_comparator_nominal(&mut self, nominal: f64) -> Result<()> {
        if !nominal.is_finite() || nominal == 0.0 {
            return Err(Error::invalid(
                "nominal must be a non-zero finite number (firmware rejects 0)",
            ));
        }
        self.exec(&format!(":COMP:TOLERANCE:NOM {}", fmt_num(nominal)))
    }

    pub fn comparator_tolerance(&mut self, ch: ComparatorChannel) -> Result<Option<f64>> {
        let raw = self.query(&format!(":COMP:TOLERANCE:RANG:{}?", ch.scpi()))?;
        let t = raw.trim();
        if t.contains("---") || t.is_empty() {
            return Ok(None);
        }
        Ok(t.parse::<f64>().ok())
    }

    pub fn set_comparator_tolerance(&mut self, ch: ComparatorChannel, pct: f64) -> Result<()> {
        if !(limits::TOLERANCE_PCT_MIN..=limits::TOLERANCE_PCT_MAX).contains(&pct) {
            return Err(Error::invalid(format!(
                "tolerance {pct}% outside {}..{}%",
                limits::TOLERANCE_PCT_MIN,
                limits::TOLERANCE_PCT_MAX
            )));
        }
        self.exec(&format!(
            ":COMP:TOLERANCE:RANG:{} {}",
            ch.scpi(),
            fmt_num(pct)
        ))
    }

    /// Clears a tolerance channel (the firmware accepts `--` for "no limit").
    pub fn clear_comparator_tolerance(&mut self, ch: ComparatorChannel) -> Result<()> {
        self.exec(&format!(":COMP:TOLERANCE:RANG:{} --", ch.scpi()))
    }

    pub fn comparator_bin(&mut self) -> Result<Option<ComparatorBin>> {
        match self.query(":COMP:TOLERANCE:BIN?") {
            Ok(raw) => Ok(Some(ComparatorBin::parse(&raw))),
            Err(Error::Execution { .. }) => Ok(None),
            Err(e) => Err(e),
        }
    }

    // -- list sweep --------------------------------------------------------

    pub fn list_enabled(&mut self) -> Result<bool> {
        self.query_bool(":LIST:STAT?")
    }

    pub fn set_list_enabled(&mut self, on: bool) -> Result<()> {
        self.exec(&format!(":LIST:STAT {}", if on { "ON" } else { "OFF" }))
    }

    pub fn list_mode(&mut self) -> Result<ListMode> {
        self.query_enum(":LIST:MODE?", ListMode::parse)
    }

    pub fn set_list_mode(&mut self, mode: ListMode) -> Result<()> {
        self.exec(&format!(":LIST:MODE {}", mode.scpi()))
    }

    /// Reads one sequence point. The firmware only answers while the list
    /// sweep is enabled, so callers usually enable it first.
    pub fn list_point(&mut self, index: u8) -> Result<ListPoint> {
        let raw = self.query(&format!(":LIST:PARA {index}?"))?;
        let fields: Vec<&str> = raw.trim().split(',').collect();
        if fields.len() < 4 {
            return Err(Error::parse(":LIST:PARA reply", raw));
        }
        Ok(ListPoint {
            index: fields[0].trim().parse().unwrap_or(index),
            frequency_hz: parse_optional_num(fields[1]),
            low: parse_optional_num(fields[2]),
            high: parse_optional_num(fields[3]),
        })
    }

    /// Writes one sequence point. `None` limits are sent as `--`.
    pub fn set_list_point(&mut self, point: &ListPoint) -> Result<()> {
        let freq = point
            .frequency_hz
            .ok_or_else(|| Error::invalid("list point needs a frequency"))?;
        if !(limits::FREQUENCY_HZ_MIN..=limits::FREQUENCY_HZ_MAX).contains(&freq) {
            return Err(Error::invalid(format!(
                "list frequency {freq} Hz out of range"
            )));
        }
        let low = point.low.map(fmt_num).unwrap_or_else(|| "--".into());
        let high = point.high.map(fmt_num).unwrap_or_else(|| "--".into());
        self.exec(&format!(
            ":LIST:PARA {},{},{},{}",
            point.index,
            fmt_num(freq),
            low,
            high
        ))
    }

    /// Reads all seven sequence points; requires the list sweep to be enabled.
    pub fn list_points(&mut self) -> Result<Vec<ListPoint>> {
        (0..limits::LIST_POINTS as u8)
            .map(|i| self.list_point(i))
            .collect()
    }

    // -- system ------------------------------------------------------------

    pub fn beeper_on(&mut self) -> Result<bool> {
        self.query_bool(":SYST:BEEP:STAT?")
    }

    pub fn set_beeper_on(&mut self, on: bool) -> Result<()> {
        self.exec(&format!(
            ":SYST:BEEP:STAT {}",
            if on { "ON" } else { "OFF" }
        ))
    }

    pub fn beep_pass(&mut self) -> Result<BeepTone> {
        self.query_enum(":SYST:BEEP:PASS?", BeepTone::parse)
    }

    pub fn set_beep_pass(&mut self, tone: BeepTone) -> Result<()> {
        self.exec(&format!(":SYST:BEEP:PASS {}", tone.scpi()))
    }

    pub fn beep_fail(&mut self) -> Result<BeepTone> {
        self.query_enum(":SYST:BEEP:FAIL?", BeepTone::parse)
    }

    pub fn set_beep_fail(&mut self, tone: BeepTone) -> Result<()> {
        self.exec(&format!(":SYST:BEEP:FAIL {}", tone.scpi()))
    }

    pub fn beep(&mut self) -> Result<()> {
        self.exec(":SYST:BEEP")
    }

    pub fn start_mode(&mut self) -> Result<StartMode> {
        self.query_enum(":SYST:STAR?", StartMode::parse)
    }

    pub fn set_start_mode(&mut self, mode: StartMode) -> Result<()> {
        self.exec(&format!(":SYST:STAR {}", mode.scpi()))
    }

    pub fn trigger_source(&mut self) -> Result<TriggerSource> {
        self.query_enum(":SYST:SOUR?", TriggerSource::parse)
    }

    pub fn set_trigger_source(&mut self, source: TriggerSource) -> Result<()> {
        self.exec(&format!(":SYST:SOUR {}", source.scpi()))
    }

    pub fn remote(&mut self) -> Result<()> {
        self.exec(":SYST:REM")
    }

    pub fn local(&mut self) -> Result<()> {
        self.exec(":SYST:LOC")
    }

    /// Open/short circuit correction. Slow (seconds) and it overwrites the
    /// instrument's correction data, so callers must confirm first.
    pub fn execute_correction(&mut self) -> Result<()> {
        self.exec(":CORR:EXEC")
    }

    // -- snapshots ---------------------------------------------------------

    /// One raw SCPI round-trip, exposed to the GUI console and the MCP tool.
    pub fn raw(&mut self, command: &str) -> Result<RawReply> {
        let cmd = command.trim();
        if cmd.is_empty() {
            return Err(Error::invalid("empty command"));
        }
        let started = Instant::now();
        match self.exchange(cmd)? {
            Reply::Value(v) => Ok(RawReply {
                reply: v,
                success: true,
                elapsed_ms: started.elapsed().as_secs_f64() * 1e3,
            }),
            Reply::Success => Ok(RawReply {
                reply: protocol::EXEC_OK.to_string(),
                success: true,
                elapsed_ms: started.elapsed().as_secs_f64() * 1e3,
            }),
            Reply::Empty => Ok(RawReply {
                reply: String::new(),
                success: true,
                elapsed_ms: started.elapsed().as_secs_f64() * 1e3,
            }),
            other => Err(Error::UnexpectedReply {
                command: cmd.to_string(),
                reply: format!("{other:?}"),
            }),
        }
    }

    /// Reads the full instrument state. Individual failures are tolerated so a
    /// single unsupported command does not break the whole dashboard.
    pub fn snapshot(&mut self) -> Result<Status> {
        let mut s = Settings::default();

        macro_rules! soft {
            ($field:ident, $call:expr) => {
                match $call {
                    Ok(v) => s.$field = v,
                    Err(e) => tracing::debug!(field = stringify!($field), err = %e, "status field unavailable"),
                }
            };
        }

        soft!(aperture, self.aperture());
        soft!(frequency_hz, self.frequency_hz());
        soft!(level_mv, self.level_mv());
        soft!(bias_mv, self.bias_mv());
        soft!(main_parameter, self.main_parameter());
        soft!(secondary_parameter, self.secondary_parameter());
        soft!(equivalent, self.equivalent());
        soft!(range_auto, self.range_auto());
        soft!(deviation_mode, self.deviation_mode());
        soft!(max_min_avg, self.max_min_avg());
        soft!(display_page, self.display_page());
        soft!(comparator_on, self.comparator_on());
        soft!(beeper_on, self.beeper_on());
        soft!(beep_pass, self.beep_pass());
        soft!(beep_fail, self.beep_fail());
        soft!(start_mode, self.start_mode());
        soft!(trigger_source, self.trigger_source());
        soft!(list_enabled, self.list_enabled());
        soft!(list_mode, self.list_mode());

        if matches!(s.max_min_avg, MaxMinAvg::Off) {
            s.max_min_avg_value = None;
        } else {
            s.max_min_avg_value = self.max_min_avg_value().ok().flatten();
        }

        let toggled_list = !s.list_enabled;
        if toggled_list {
            // Querying sequence points needs the list engine running; turn it
            // on just long enough to read the table, then restore.
            if self.set_list_enabled(true).is_ok() {
                // measured below
            }
        }
        let mut list = Vec::with_capacity(limits::LIST_POINTS);
        for i in 0..limits::LIST_POINTS as u8 {
            list.push(self.list_point(i).unwrap_or_else(|_| ListPoint::empty(i)));
        }
        if toggled_list {
            let _ = self.set_list_enabled(false);
        }

        let mut comparator = ComparatorState {
            nominal: self.comparator_nominal().ok().flatten(),
            ..ComparatorState::default()
        };
        for ch in ComparatorChannel::all() {
            let value = self.comparator_tolerance(*ch).ok().flatten();
            comparator.tolerances.insert(*ch, value);
        }
        comparator.bin = self.comparator_bin().ok().flatten();

        let device = self.info().ok();
        Ok(Status {
            ok: true,
            timestamp: crate::model::now_unix(),
            settings: s,
            limits: crate::model::Limits::default(),
            comparator,
            list,
            device,
            transport: Some(self.transport_description()),
        })
    }

    /// Applies a partial settings update, validating ranges first.
    pub fn apply_patch(
        &mut self,
        patch: &crate::model::SettingsPatch,
    ) -> Result<Vec<&'static str>> {
        patch.validate()?;
        let mut applied = Vec::new();
        if let Some(v) = patch.main_parameter {
            self.set_main_parameter(v)?;
            applied.push("main_parameter");
        }
        if let Some(v) = patch.secondary_parameter {
            self.set_secondary_parameter(v)?;
            applied.push("secondary_parameter");
        }
        if let Some(v) = patch.equivalent {
            self.set_equivalent(v)?;
            applied.push("equivalent");
        }
        if let Some(v) = patch.frequency_hz {
            self.set_frequency_hz(v)?;
            applied.push("frequency_hz");
        }
        if let Some(v) = patch.level_mv {
            self.set_level_mv(v)?;
            applied.push("level_mv");
        }
        if let Some(v) = patch.bias_mv {
            self.set_bias_mv(v)?;
            applied.push("bias_mv");
        }
        if let Some(v) = patch.aperture {
            self.set_aperture(v)?;
            applied.push("aperture");
        }
        if let Some(v) = patch.range_auto {
            self.set_range_auto(v)?;
            applied.push("range_auto");
        }
        if let Some(v) = patch.deviation_mode {
            self.set_deviation_mode(v)?;
            applied.push("deviation_mode");
        }
        if let Some(v) = patch.max_min_avg {
            self.set_max_min_avg(v)?;
            applied.push("max_min_avg");
        }
        if let Some(v) = patch.display_page {
            self.set_display_page(v)?;
            applied.push("display_page");
        }
        if let Some(v) = patch.comparator_on {
            self.set_comparator_on(v)?;
            applied.push("comparator_on");
        }
        if let Some(v) = patch.beeper_on {
            self.set_beeper_on(v)?;
            applied.push("beeper_on");
        }
        if let Some(v) = patch.beep_pass {
            self.set_beep_pass(v)?;
            applied.push("beep_pass");
        }
        if let Some(v) = patch.beep_fail {
            self.set_beep_fail(v)?;
            applied.push("beep_fail");
        }
        if let Some(v) = patch.start_mode {
            self.set_start_mode(v)?;
            applied.push("start_mode");
        }
        if let Some(v) = patch.trigger_source {
            self.set_trigger_source(v)?;
            applied.push("trigger_source");
        }
        if let Some(v) = patch.list_enabled {
            self.set_list_enabled(v)?;
            applied.push("list_enabled");
        }
        if let Some(v) = patch.list_mode {
            self.set_list_mode(v)?;
            applied.push("list_mode");
        }
        if let Some(v) = patch.remote {
            if v {
                self.remote()?;
            } else {
                self.local()?;
            }
            applied.push("remote");
        }
        Ok(applied)
    }
}

/// Raw result of one command round-trip.
#[derive(Debug, Clone)]
pub struct RawExchange {
    pub reply: Reply,
    pub bytes: Vec<u8>,
    pub elapsed_ms: f64,
}

/// Reply of the expert `:raw` command tool.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct RawReply {
    pub reply: String,
    pub success: bool,
    pub elapsed_ms: f64,
}

fn parse_optional_num(field: &str) -> Option<f64> {
    let t = field.trim();
    if t.is_empty() || t.contains("--") || t.chars().all(|c| c == '-') {
        return None;
    }
    t.parse::<f64>().ok()
}

/// Formats a float without a trailing `.0` so the firmware's strict parser is happy.
pub fn fmt_num(v: f64) -> String {
    if v.fract() == 0.0 && v.abs() < 1e15 {
        format!("{}", v as i64)
    } else {
        let s = format!("{v:.6}");
        let s = s.trim_end_matches('0').trim_end_matches('.').to_string();
        if s.is_empty() { "0".to_string() } else { s }
    }
}

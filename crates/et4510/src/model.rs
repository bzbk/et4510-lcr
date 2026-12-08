//! Data model shared by the MCP server, the GUI and the CLI.

use std::collections::BTreeMap;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::error::{Error, Result};
use crate::protocol::{
    self, Aperture, BeepTone, ComparatorBin, ComparatorChannel, DisplayPage, Equivalent, ListMode,
    MainParameter, MaxMinAvg, SecondaryParameter, SiValue, StartMode, TriggerSource, limits,
};
pub use crate::protocol::{ComparatorBin as Bin, ComparatorChannel as TolChannel};

/// Current unix time as `f64` seconds.
pub fn now_unix() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0)
}

/// Identity of the connected instrument (`*IDN?`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeviceInfo {
    pub manufacturer: String,
    pub model: String,
    pub firmware: String,
    pub hardware: String,
    pub serial: String,
}

impl DeviceInfo {
    /// Parses `ZC,ET4510         ,V6.00.2522.079,V1.14.2437.010,10772639009`.
    pub fn parse_idn(raw: &str) -> Result<Self> {
        let fields: Vec<&str> = raw.split(',').collect();
        if fields.len() < 5 {
            return Err(Error::parse("*IDN? reply", raw));
        }
        Ok(Self {
            manufacturer: fields[0].trim().to_string(),
            model: fields[1].trim().to_string(),
            firmware: fields[2].trim().to_string(),
            hardware: fields[3].trim().to_string(),
            serial: fields[4].trim().to_string(),
        })
    }
}

/// Raw numeric measurement from `:FETC?` (base SI units, e.g. H, F, Ω).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RawReading {
    pub primary: Option<f64>,
    pub secondary: Option<f64>,
}

impl RawReading {
    /// Parses `<NR3>,<NR3>`.
    pub fn parse(raw: &str) -> Result<Self> {
        let mut it = raw.trim().split(',');
        let primary = it.next().and_then(|s| s.trim().parse::<f64>().ok());
        let secondary = it.next().and_then(|s| s.trim().parse::<f64>().ok());
        if primary.is_none() && secondary.is_none() {
            return Err(Error::parse(":FETC? reply", raw));
        }
        Ok(Self { primary, secondary })
    }
}

/// A measured quantity as shown on the front panel.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Quantity {
    /// Mantissa in the prefixed unit; `None` when the panel shows an overload.
    pub value: Option<f64>,
    pub prefix: String,
    pub unit: String,
    pub label: String,
    pub text: String,
    pub overload: bool,
}

impl Quantity {
    pub fn empty() -> Self {
        Self {
            value: None,
            prefix: String::new(),
            unit: String::new(),
            label: String::new(),
            text: "------".to_string(),
            overload: false,
        }
    }

    pub fn from_si(si: SiValue, label: impl Into<String>) -> Self {
        let overload = si.unit.contains("OL") || si.text.contains("OL");
        Self {
            value: Some(si.value),
            prefix: si.prefix,
            unit: si.unit,
            label: label.into(),
            text: si.text,
            overload,
        }
    }

    /// Builds a quantity from a base-unit value, e.g. `from_base(-174950.0, "Ls", "H")`.
    pub fn from_base(base: f64, label: impl Into<String>, unit: &str) -> Self {
        let si = protocol::to_si(base, unit, 5);
        Self {
            value: Some(si.value),
            prefix: si.prefix,
            unit: si.unit,
            label: label.into(),
            text: si.text,
            overload: false,
        }
    }

    pub fn overloaded(label: impl Into<String>, unit: &str) -> Self {
        Self {
            value: None,
            prefix: String::new(),
            unit: unit.to_string(),
            label: label.into(),
            text: "--OL--".to_string(),
            overload: true,
        }
    }

    /// Base-unit value (`mantissa × prefix`).
    pub fn base_value(&self) -> Option<f64> {
        self.value.map(|v| v * prefix_scale(&self.prefix))
    }
}

fn prefix_scale(prefix: &str) -> f64 {
    match prefix {
        "T" => 1e12,
        "G" => 1e9,
        "M" => 1e6,
        "k" => 1e3,
        "m" => 1e-3,
        "u" => 1e-6,
        "n" => 1e-9,
        "p" => 1e-12,
        "f" => 1e-15,
        _ => 1.0,
    }
}

/// How the front panel is currently displaying the measurement.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ReadingMode {
    #[default]
    Normal,
    /// Δ / relative measurement (`FUNC:DEV:MODE ON`).
    Deviation,
    /// DC resistance page.
    Dcr,
    Unknown,
}

/// Structured form of the `:FETC:INT?` front-panel string.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DisplayReadout {
    pub mode: ReadingMode,
    pub primary_label: String,
    pub primary_text: String,
    pub secondary_label: String,
    pub secondary_text: String,
    /// Deviation delta, only in `ReadingMode::Deviation`.
    pub deviation_text: Option<String>,
}

impl DisplayReadout {
    /// Parses e.g. `Ls,-174.95kH,Q,3.2194`, `±,-132.42kH,Ls,-54.29kH`,
    /// `DCR,632.7MΩ,-,------`.
    pub fn parse(raw: &str) -> Result<Self> {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return Err(Error::parse(":FETC:INT? reply", raw));
        }
        let parts: Vec<&str> = trimmed.splitn(4, ',').collect();
        if parts.len() < 4 {
            return Err(Error::parse(":FETC:INT? reply", raw));
        }
        let first = parts[0].trim();
        let looks_like_label = first
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
        if !looks_like_label {
            // deviation mode: <symbol>,<delta>,<label>,<current>
            return Ok(Self {
                mode: ReadingMode::Deviation,
                primary_label: parts[2].trim().to_string(),
                primary_text: parts[3].trim().to_string(),
                secondary_label: String::new(),
                secondary_text: String::new(),
                deviation_text: Some(parts[1].trim().to_string()),
            });
        }
        let mode = if first.eq_ignore_ascii_case("DCR") {
            ReadingMode::Dcr
        } else {
            ReadingMode::Normal
        };
        Ok(Self {
            mode,
            primary_label: first.to_string(),
            primary_text: parts[1].trim().to_string(),
            secondary_label: parts[2].trim().to_string(),
            secondary_text: parts[3].trim().to_string(),
            deviation_text: None,
        })
    }
}

/// One measurement, as returned by `GET /reading`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Reading {
    pub raw: RawReading,
    pub primary: Quantity,
    pub secondary: Quantity,
    pub formatted: String,
    pub mode: ReadingMode,
    pub timestamp: f64,
    /// Where the values came from: `"panel"` (`:FETC:INT?`) or `"derived"`.
    #[serde(default)]
    pub source: String,
}

impl Reading {
    /// Combines `:FETC?` with `:FETC:INT?` and the current settings.
    pub fn combine(raw: RawReading, display: Option<DisplayReadout>, settings: &Settings) -> Self {
        let (primary, secondary, mode, formatted, source) = match display {
            Some(d) => {
                let p = protocol::parse_si(&d.primary_text)
                    .map(|si| Quantity::from_si(si, d.primary_label.clone()))
                    .unwrap_or_else(|| {
                        Quantity::from_base(
                            raw.primary.unwrap_or(f64::NAN),
                            d.primary_label.clone(),
                            "",
                        )
                    });
                let p = if d.primary_text.contains("OL") {
                    Quantity::overloaded(d.primary_label.clone(), &p.unit)
                } else {
                    p
                };
                let s = if d.secondary_text.contains("OL") {
                    Quantity::overloaded(d.secondary_label.clone(), "")
                } else {
                    protocol::parse_si(&d.secondary_text)
                        .filter(|si| !si.unit.is_empty() || si.value != 0.0)
                        .map(|si| Quantity::from_si(si, d.secondary_label.clone()))
                        .unwrap_or_else(Quantity::empty)
                };
                let formatted = match &d.deviation_text {
                    Some(dev) => format!(
                        "{},{},{},{}",
                        dev, d.primary_text, d.primary_label, d.primary_text
                    ),
                    None => format!(
                        "{},{},{},{}",
                        d.primary_label, d.primary_text, d.secondary_label, d.secondary_text
                    ),
                };
                (p, s, d.mode, formatted, "panel")
            }
            None => {
                let (plabel, punit) = settings.primary_label_unit();
                let (slabel, sunit) = settings.secondary_label_unit();
                let p = match raw.primary {
                    Some(v) if v.is_finite() => Quantity::from_base(v, plabel, punit),
                    _ => Quantity::overloaded(plabel, punit),
                };
                let s = match raw.secondary {
                    Some(v) if v.is_finite() => Quantity::from_base(v, slabel, sunit),
                    _ => Quantity::empty(),
                };
                let formatted = format!("{}{},{}{}", p.label, p.text, s.label, s.text);
                (p, s, ReadingMode::Normal, formatted, "derived")
            }
        };
        Self {
            raw,
            primary,
            secondary,
            formatted,
            mode,
            timestamp: now_unix(),
            source: source.to_string(),
        }
    }

    pub fn is_overload(&self) -> bool {
        self.primary.overload
    }
}

/// Instrument configuration mirrored from the front panel.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Settings {
    pub main_parameter: MainParameter,
    pub secondary_parameter: SecondaryParameter,
    pub equivalent: Equivalent,
    pub frequency_hz: f64,
    pub level_mv: f64,
    pub bias_mv: f64,
    pub aperture: Aperture,
    pub range_auto: bool,
    pub deviation_mode: bool,
    pub max_min_avg: MaxMinAvg,
    pub max_min_avg_value: Option<f64>,
    pub display_page: DisplayPage,
    pub comparator_on: bool,
    pub beeper_on: bool,
    pub beep_pass: BeepTone,
    pub beep_fail: BeepTone,
    pub start_mode: StartMode,
    pub trigger_source: TriggerSource,
    pub list_enabled: bool,
    pub list_mode: ListMode,
    pub remote: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            main_parameter: MainParameter::Inductance,
            secondary_parameter: SecondaryParameter::Quality,
            equivalent: Equivalent::Series,
            frequency_hz: 1000.0,
            level_mv: 1000.0,
            bias_mv: 0.0,
            aperture: Aperture::Slow,
            range_auto: true,
            deviation_mode: false,
            max_min_avg: MaxMinAvg::Off,
            max_min_avg_value: None,
            display_page: DisplayPage::Measurement,
            comparator_on: false,
            beeper_on: false,
            beep_pass: BeepTone::Long,
            beep_fail: BeepTone::Long,
            start_mode: StartMode::Default,
            trigger_source: TriggerSource::Internal,
            list_enabled: false,
            list_mode: ListMode::Sequence,
            remote: false,
        }
    }
}

impl Settings {
    /// Panel label and unit of the main parameter, e.g. `("Ls", "H")`.
    pub fn primary_label_unit(&self) -> (&'static str, &'static str) {
        let suffix = match self.equivalent {
            Equivalent::Series => "s",
            Equivalent::Parallel => "p",
        };
        match self.main_parameter {
            MainParameter::Inductance => (
                if self.equivalent == Equivalent::Series {
                    "Ls"
                } else {
                    "Lp"
                },
                "H",
            ),
            MainParameter::Capacitance => (
                if self.equivalent == Equivalent::Series {
                    "Cs"
                } else {
                    "Cp"
                },
                "F",
            ),
            MainParameter::Resistance => (
                if self.equivalent == Equivalent::Series {
                    "Rs"
                } else {
                    "Rp"
                },
                "Ω",
            ),
            MainParameter::Impedance => (
                if self.equivalent == Equivalent::Series {
                    "Zs"
                } else {
                    "Zp"
                },
                "Ω",
            ),
            MainParameter::DcResistance => ("DCR", "Ω"),
            MainParameter::ElectrolyticCapacitance => (
                if self.equivalent == Equivalent::Series {
                    "ECs"
                } else {
                    "ECp"
                },
                "F",
            ),
            MainParameter::Auto => {
                let _ = suffix;
                ("AUTO", "")
            }
        }
    }

    /// Panel label and unit of the secondary parameter, e.g. `("Q", "")`.
    pub fn secondary_label_unit(&self) -> (&'static str, &'static str) {
        match self.secondary_parameter {
            SecondaryParameter::Reactance => ("X", "Ω"),
            SecondaryParameter::Dissipation => ("D", ""),
            SecondaryParameter::Quality => ("Q", ""),
            SecondaryParameter::Theta => ("θ", "°"),
            SecondaryParameter::Esr => ("ESR", "Ω"),
        }
    }

    /// Validates the values that come from the network before they are applied.
    pub fn validate(&self) -> Result<()> {
        let freq = self.frequency_hz;
        if !(limits::FREQUENCY_HZ_MIN..=limits::FREQUENCY_HZ_MAX).contains(&freq) {
            return Err(Error::invalid(format!(
                "frequency {freq} Hz outside {}..{} Hz",
                limits::FREQUENCY_HZ_MIN,
                limits::FREQUENCY_HZ_MAX
            )));
        }
        if !(limits::LEVEL_MV_MIN..=limits::LEVEL_MV_MAX).contains(&self.level_mv) {
            return Err(Error::invalid(format!(
                "level {} mV outside {}..{} mV",
                self.level_mv,
                limits::LEVEL_MV_MIN,
                limits::LEVEL_MV_MAX
            )));
        }
        if !(limits::BIAS_MV_MIN..=limits::BIAS_MV_MAX).contains(&self.bias_mv) {
            return Err(Error::invalid(format!(
                "bias {} mV outside {}..{} mV",
                self.bias_mv,
                limits::BIAS_MV_MIN,
                limits::BIAS_MV_MAX
            )));
        }
        Ok(())
    }
}

/// A `(min, max)` pair serialised into the status document.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct MinMax {
    pub min: f64,
    pub max: f64,
}

/// Hardware limits, so the UI can clamp its inputs.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Limits {
    pub frequency_hz: MinMax,
    pub level_mv: MinMax,
    pub bias_mv: MinMax,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            frequency_hz: MinMax {
                min: limits::FREQUENCY_HZ_MIN,
                max: limits::FREQUENCY_HZ_MAX,
            },
            level_mv: MinMax {
                min: limits::LEVEL_MV_MIN,
                max: limits::LEVEL_MV_MAX,
            },
            bias_mv: MinMax {
                min: limits::BIAS_MV_MIN,
                max: limits::BIAS_MV_MAX,
            },
        }
    }
}

/// Comparator configuration.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ComparatorState {
    pub nominal: Option<f64>,
    pub tolerances: BTreeMap<ComparatorChannel, Option<f64>>,
    pub bin: Option<ComparatorBin>,
}

impl Default for ComparatorState {
    fn default() -> Self {
        let mut tolerances = BTreeMap::new();
        for ch in ComparatorChannel::all() {
            tolerances.insert(*ch, None);
        }
        Self {
            nominal: None,
            tolerances,
            bin: None,
        }
    }
}

/// One list-scan sequence point.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ListPoint {
    pub index: u8,
    pub frequency_hz: Option<f64>,
    pub low: Option<f64>,
    pub high: Option<f64>,
}

impl ListPoint {
    pub fn empty(index: u8) -> Self {
        Self {
            index,
            frequency_hz: None,
            low: None,
            high: None,
        }
    }
}

/// Full snapshot returned by `GET /status`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Status {
    pub ok: bool,
    pub timestamp: f64,
    pub settings: Settings,
    pub limits: Limits,
    pub comparator: ComparatorState,
    pub list: Vec<ListPoint>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub device: Option<DeviceInfo>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub transport: Option<String>,
}

/// Partial settings update, as accepted by `POST /settings` and the MCP
/// `lcr_configure` tool. Every field is optional; absent fields are untouched.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SettingsPatch {
    pub main_parameter: Option<MainParameter>,
    pub secondary_parameter: Option<SecondaryParameter>,
    pub equivalent: Option<Equivalent>,
    pub frequency_hz: Option<f64>,
    pub level_mv: Option<f64>,
    pub bias_mv: Option<f64>,
    pub aperture: Option<Aperture>,
    pub range_auto: Option<bool>,
    pub deviation_mode: Option<bool>,
    pub max_min_avg: Option<MaxMinAvg>,
    pub display_page: Option<DisplayPage>,
    pub comparator_on: Option<bool>,
    pub beeper_on: Option<bool>,
    pub beep_pass: Option<BeepTone>,
    pub beep_fail: Option<BeepTone>,
    pub start_mode: Option<StartMode>,
    pub trigger_source: Option<TriggerSource>,
    pub list_enabled: Option<bool>,
    pub list_mode: Option<ListMode>,
    pub remote: Option<bool>,
}

impl SettingsPatch {
    pub fn is_empty(&self) -> bool {
        *self == SettingsPatch::default()
    }

    /// Rejects values the firmware would refuse, before touching the meter.
    pub fn validate(&self) -> Result<()> {
        if let Some(hz) = self.frequency_hz {
            if !(limits::FREQUENCY_HZ_MIN..=limits::FREQUENCY_HZ_MAX).contains(&hz) {
                return Err(Error::invalid(format!(
                    "frequency {hz} Hz outside {}..{} Hz",
                    limits::FREQUENCY_HZ_MIN,
                    limits::FREQUENCY_HZ_MAX
                )));
            }
        }
        if let Some(mv) = self.level_mv {
            if !(limits::LEVEL_MV_MIN..=limits::LEVEL_MV_MAX).contains(&mv) {
                return Err(Error::invalid(format!(
                    "level {mv} mV outside {}..{} mV",
                    limits::LEVEL_MV_MIN,
                    limits::LEVEL_MV_MAX
                )));
            }
        }
        if let Some(mv) = self.bias_mv {
            if !(limits::BIAS_MV_MIN..=limits::BIAS_MV_MAX).contains(&mv) {
                return Err(Error::invalid(format!(
                    "bias {mv} mV outside {}..{} mV",
                    limits::BIAS_MV_MIN,
                    limits::BIAS_MV_MAX
                )));
            }
        }
        Ok(())
    }
}

impl Status {
    pub fn new(settings: Settings, comparator: ComparatorState, list: Vec<ListPoint>) -> Self {
        Self {
            ok: true,
            timestamp: now_unix(),
            settings,
            limits: Limits::default(),
            comparator,
            list,
            device: None,
            transport: None,
        }
    }
}

/// Request for a frequency sweep.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SweepRequest {
    pub start_hz: f64,
    pub stop_hz: f64,
    pub points: usize,
    pub log: bool,
    pub samples: usize,
    pub settle_ms: u64,
}

impl Default for SweepRequest {
    fn default() -> Self {
        Self {
            start_hz: 10.0,
            stop_hz: 100_000.0,
            points: 41,
            log: true,
            samples: 3,
            settle_ms: 60,
        }
    }
}

impl SweepRequest {
    pub fn validate(&self) -> Result<()> {
        if !(limits::FREQUENCY_HZ_MIN..=limits::FREQUENCY_HZ_MAX).contains(&self.start_hz) {
            return Err(Error::invalid("start_hz outside 10..100000"));
        }
        if !(limits::FREQUENCY_HZ_MIN..=limits::FREQUENCY_HZ_MAX).contains(&self.stop_hz) {
            return Err(Error::invalid("stop_hz outside 10..100000"));
        }
        if self.points < 2 || self.points > 501 {
            return Err(Error::invalid("points must be within 2..=501"));
        }
        if self.samples < 1 || self.samples > 32 {
            return Err(Error::invalid("samples must be within 1..=32"));
        }
        if self.settle_ms > 5_000 {
            return Err(Error::invalid("settle_ms must be <= 5000"));
        }
        Ok(())
    }

    /// The frequency points of the sweep.
    pub fn frequencies(&self) -> Vec<f64> {
        let n = self.points;
        let (a, b) = (self.start_hz, self.stop_hz);
        (0..n)
            .map(|i| {
                let t = i as f64 / (n - 1) as f64;
                if self.log {
                    let (la, lb) = (a.log10(), b.log10());
                    10f64.powf(la + (lb - la) * t)
                } else {
                    a + (b - a) * t
                }
            })
            .collect()
    }
}

/// A single sweep measurement point.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SweepPoint {
    pub frequency_hz: f64,
    pub primary: Option<f64>,
    pub secondary: Option<f64>,
    pub ok: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub primary_text: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub secondary_text: Option<String>,
}

/// Result of a completed sweep.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SweepResult {
    pub points: Vec<SweepPoint>,
    pub elapsed_s: f64,
    pub primary_label: String,
    pub primary_unit: String,
    pub secondary_label: String,
    pub secondary_unit: String,
}

/// Feature flags for the UI, computed once at startup.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Capabilities {
    pub sweep: bool,
    pub list: bool,
    pub comparator: bool,
    pub correction: bool,
    pub simulation: bool,
    pub commands: Vec<CommandDoc>,
}

/// A documented SCPI command, exposed through `GET /capabilities`.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct CommandDoc {
    pub name: &'static str,
    pub scpi: &'static str,
    pub description: &'static str,
}

/// The verified command table of the ET44/ET45 firmware.
pub const COMMAND_DOCS: &[CommandDoc] = &[
    CommandDoc {
        name: "identify",
        scpi: "*IDN?",
        description: "Manufacturer, model, firmware, hardware, serial number",
    },
    CommandDoc {
        name: "status_byte",
        scpi: "*STB?",
        description: "Instrument state token (e.g. DO_MEASURE)",
    },
    CommandDoc {
        name: "trigger",
        scpi: "*TRG",
        description: "Generate one trigger",
    },
    CommandDoc {
        name: "scpi_version",
        scpi: ":SYST:VERS?",
        description: "SCPI version, always 1999.0",
    },
    CommandDoc {
        name: "fetch",
        scpi: ":FETC?",
        description: "Primary and secondary measurement, base SI units",
    },
    CommandDoc {
        name: "fetch_formatted",
        scpi: ":FETC:INT?",
        description: "Front-panel readout as GBK text",
    },
    CommandDoc {
        name: "aperture",
        scpi: ":APER?",
        description: "Measurement speed: FAST / MED / SLOW",
    },
    CommandDoc {
        name: "frequency",
        scpi: ":FREQ:CW?",
        description: "Test frequency in Hz (10..100000)",
    },
    CommandDoc {
        name: "level",
        scpi: ":VOLT:LEV?",
        description: "AC test level in mV (10..2000)",
    },
    CommandDoc {
        name: "bias",
        scpi: ":BIAS:VOLT:LEV?",
        description: "DC bias in mV (0..1500)",
    },
    CommandDoc {
        name: "main_parameter",
        scpi: ":FUNC:IMP:A?",
        description: "AUTO / R / C / L / Z / DCR / ECAP",
    },
    CommandDoc {
        name: "secondary_parameter",
        scpi: ":FUNC:IMP:B?",
        description: "X / D / Q / THR / ESR",
    },
    CommandDoc {
        name: "equivalent",
        scpi: ":FUNC:IMP:EQU?",
        description: "Series or parallel model",
    },
    CommandDoc {
        name: "range_auto",
        scpi: ":FUNC:IMP:RANG:AUTO?",
        description: "Automatic range switching on/off",
    },
    CommandDoc {
        name: "deviation",
        scpi: ":FUNC:DEV:MODE?",
        description: "Relative (Δ) measurement mode",
    },
    CommandDoc {
        name: "max_min_avg",
        scpi: ":FUNC:COM?",
        description: "MAX / MIN / AVG capture",
    },
    CommandDoc {
        name: "max_min_avg_value",
        scpi: ":FUNC:COMV?",
        description: "Captured MAX / MIN / AVG value",
    },
    CommandDoc {
        name: "display_page",
        scpi: ":DISP:PAGE?",
        description: "MEASurement / COMPset / SYSTem",
    },
    CommandDoc {
        name: "comparator",
        scpi: ":COMP:STAT?",
        description: "Comparator on/off",
    },
    CommandDoc {
        name: "comparator_nominal",
        scpi: ":COMP:TOLERANCE:NOM?",
        description: "Comparator nominal value",
    },
    CommandDoc {
        name: "comparator_tolerance",
        scpi: ":COMP:TOLERANCE:RANG:1L?",
        description: "Tolerance per channel: 1L 1H 2L 2H 3L 3H 2NDL 2NDH",
    },
    CommandDoc {
        name: "comparator_bin",
        scpi: ":COMP:TOLERANCE:BIN?",
        description: "Last sorting result",
    },
    CommandDoc {
        name: "list",
        scpi: ":LIST:STAT?",
        description: "List sweep on/off",
    },
    CommandDoc {
        name: "list_mode",
        scpi: ":LIST:MODE?",
        description: "STEP or SEQUENCE",
    },
    CommandDoc {
        name: "list_point",
        scpi: ":LIST:PARA <n>?",
        description: "Sequence point: frequency, low, high limits",
    },
    CommandDoc {
        name: "beeper",
        scpi: ":SYST:BEEP:STAT?",
        description: "Beeper on/off",
    },
    CommandDoc {
        name: "beep_tone",
        scpi: ":SYST:BEEP:PASS?",
        description: "PASS / FAIL beep tones: LON / SHO / OFF",
    },
    CommandDoc {
        name: "beep_now",
        scpi: ":SYST:BEEP",
        description: "Beep immediately",
    },
    CommandDoc {
        name: "start_mode",
        scpi: ":SYST:STAR?",
        description: "Power-on recall: DEFAULT or LAST",
    },
    CommandDoc {
        name: "trigger_source",
        scpi: ":SYST:SOUR?",
        description: "Trigger source: INT / MAN / EXT",
    },
    CommandDoc {
        name: "local",
        scpi: ":SYST:LOC",
        description: "Return to local (front panel) control",
    },
    CommandDoc {
        name: "remote",
        scpi: ":SYST:REM",
        description: "Switch to remote control",
    },
    CommandDoc {
        name: "correction",
        scpi: ":CORR:EXEC",
        description: "Open/short circuit correction (calibration)",
    },
];

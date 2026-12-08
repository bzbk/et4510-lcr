//! SCPI dialect of the ET44/ET45 family: reply parsing, enumerations and the
//! engineering-notation helpers used for the front-panel readout.

use std::fmt;

use encoding_rs::GBK;

/// All commands are terminated with CR LF; the firmware also accepts a bare LF.
pub const TERMINATOR: &str = "\r\n";

/// Reply sent for a command the firmware does not know.
pub const CMD_ERR: &str = "cmd err";
/// Reply sent when the command exists but cannot be executed (bad parameter,
/// missing query form, …).
pub const EXEC_ERR: &str = "exec err";
/// Reply sent for a successfully executed set command.
pub const EXEC_OK: &str = "exec success";

/// Limits enforced by the firmware (from the SCPI manual, verified on hardware).
pub mod limits {
    pub const FREQUENCY_HZ_MIN: f64 = 10.0;
    pub const FREQUENCY_HZ_MAX: f64 = 100_000.0;
    pub const LEVEL_MV_MIN: f64 = 10.0;
    pub const LEVEL_MV_MAX: f64 = 2_000.0;
    pub const BIAS_MV_MIN: f64 = 0.0;
    pub const BIAS_MV_MAX: f64 = 1_500.0;
    /// Comparator tolerance percentage range accepted by the panel: ±99.99 %.
    pub const TOLERANCE_PCT_MIN: f64 = -99.99;
    pub const TOLERANCE_PCT_MAX: f64 = 99.99;
    /// List scan holds seven sequence points (0..=6).
    pub const LIST_POINTS: usize = 7;
    /// Number of comparator tolerance channels.
    pub const COMPARATOR_CHANNELS: usize = 8;
}

/// Classification of a single reply line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Reply {
    /// A normal value reply, already decoded from GBK.
    Value(String),
    /// Set command accepted.
    Success,
    /// Command unknown to the firmware.
    UnknownCommand,
    /// Command known but refused.
    ExecutionError,
    /// Nothing came back within the timeout.
    Empty,
}

impl Reply {
    /// Classifies a raw reply line (without terminator).
    pub fn parse(raw: &[u8]) -> Reply {
        let text = decode_reply(raw);
        let trimmed = text.trim();
        if trimmed.is_empty() {
            Reply::Empty
        } else if trimmed == EXEC_OK {
            Reply::Success
        } else if trimmed == CMD_ERR {
            Reply::UnknownCommand
        } else if trimmed == EXEC_ERR {
            Reply::ExecutionError
        } else {
            Reply::Value(trimmed.to_string())
        }
    }
}

/// The `:FETC:INT?` readout is encoded in GBK/GB2312 (Ω, °, µ are multi-byte).
pub fn decode_reply(raw: &[u8]) -> String {
    let (cow, _, _) = GBK.decode(raw);
    cow.into_owned()
}

/// Decodes a GBK byte string (used for the front-panel readout).
pub fn decode_gbk(raw: &[u8]) -> String {
    decode_reply(raw)
}

/// Encodes a Rust string to GBK bytes (only used by the simulator).
pub fn encode_gbk(s: &str) -> Vec<u8> {
    let (cow, _, _) = GBK.encode(s);
    cow.into_owned()
}

// ---------------------------------------------------------------------------
// enumerations
// ---------------------------------------------------------------------------

macro_rules! scpi_enum {
    (
        $(#[$meta:meta])*
        $name:ident {
            $( $variant:ident => ($scpi:literal, $label:literal, [$($alias:literal),* $(,)?]) ),* $(,)?
        }
    ) => {
        $(#[$meta])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq)]
        pub enum $name {
            $($variant),*
        }

        impl $name {
            /// Token used when sending the command.
            pub fn scpi(self) -> &'static str { match self { $(Self::$variant => $scpi),* } }
            /// Canonical label used in JSON and the UI.
            pub fn label(self) -> &'static str { match self { $(Self::$variant => $label),* } }
            /// Every variant, in declaration order.
            pub fn all() -> &'static [Self] { &[$(Self::$variant),*] }
            /// Parses a token returned by the instrument (case-insensitive, aliases included).
            pub fn parse(s: &str) -> Option<Self> {
                let t = s.trim();
                $(if t.eq_ignore_ascii_case($scpi) || t.eq_ignore_ascii_case($label)
                    $(|| t.eq_ignore_ascii_case($alias))* { return Some(Self::$variant); })*
                None
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result { f.write_str(self.label()) }
        }

        impl serde::Serialize for $name {
            fn serialize<S: serde::Serializer>(&self, s: S) -> std::result::Result<S::Ok, S::Error> {
                s.serialize_str(self.label())
            }
        }

        impl<'de> serde::Deserialize<'de> for $name {
            fn deserialize<D: serde::Deserializer<'de>>(d: D) -> std::result::Result<Self, D::Error> {
                let raw = <String as serde::Deserialize>::deserialize(d)?;
                Self::parse(&raw).ok_or_else(|| {
                    serde::de::Error::custom(format!(
                        "invalid {} value {:?} (expected one of: {})",
                        stringify!($name),
                        raw,
                        Self::all().iter().map(|v| v.label()).collect::<Vec<_>>().join(", ")
                    ))
                })
            }
        }
    };
}

scpi_enum! {
    /// Measurement speed (aperture time of the integrating detector).
    Aperture {
        Fast => ("FAST", "FAST", ["FA"]),
        Medium => ("MED", "MED", ["MEDium", "MEDIUM"]),
        Slow => ("SLOW", "SLOW", ["SL"]),
    }
}

scpi_enum! {
    /// Main measurement parameter (`FUNC:IMP:A`).
    MainParameter {
        Auto => ("AUTO", "AUTO", []),
        Resistance => ("R", "R", ["RES"]),
        Capacitance => ("C", "C", ["CAP"]),
        Inductance => ("L", "L", ["IND"]),
        Impedance => ("Z", "Z", ["IMP"]),
        DcResistance => ("DCR", "DCR", ["DC"]),
        ElectrolyticCapacitance => ("ECAP", "ECAP", ["E-CAP"]),
    }
}

scpi_enum! {
    /// Secondary measurement parameter (`FUNC:IMP:B`).
    SecondaryParameter {
        Reactance => ("X", "X", []),
        Dissipation => ("D", "D", []),
        Quality => ("Q", "Q", []),
        Theta => ("THR", "THR", ["TH", "THETA", "θ", "ANGLE"]),
        Esr => ("ESR", "ESR", []),
    }
}

scpi_enum! {
    /// Series or parallel equivalent circuit.
    Equivalent {
        Series => ("SER", "SER", ["SERial", "SERIES", "S"]),
        Parallel => ("PAL", "PAL", ["PALlel", "PARALLEL", "PAR", "P"]),
    }
}

scpi_enum! {
    /// Front-panel page (`DISP:PAGE`).
    DisplayPage {
        Measurement => ("MEAS", "MEASurement", ["MEASUREMENT", "MEASURE"]),
        CompSet => ("COMPset", "COMPset", ["COMPSET", "COMP", "C"]),
        System => ("SYST", "SYSTem", ["SYSTEM", "STSTem", "STST", "S"]),
    }
}

scpi_enum! {
    /// Power-on state (`SYST:STAR`).
    StartMode {
        Default => ("DEFAULT", "Default", ["DEFAULT"]),
        Last => ("LAST", "LAST", []),
    }
}

scpi_enum! {
    /// Trigger source (`SYST:SOUR`).
    TriggerSource {
        Internal => ("INT", "INT", ["INTERNAL"]),
        Manual => ("MAN", "MAN", ["MANUAL"]),
        External => ("EXT", "EXT", ["EXTERNAL"]),
    }
}

scpi_enum! {
    /// Beep tone shape (`SYST:BEEP:PASS` / `FAIL`).
    BeepTone {
        Long => ("LON", "LON", ["LONG"]),
        Short => ("SHO", "SHO", ["SHORT"]),
        Off => ("OFF", "OFF", ["DISABLE", "NONE"]),
    }
}

scpi_enum! {
    /// MAX/MIN/AVG capture mode (`FUNC:COM`).
    MaxMinAvg {
        Max => ("MAX", "MAX", []),
        Min => ("MIN", "MIN", []),
        Avg => ("AVG", "AVG", ["AVERAGE"]),
        Off => ("OFF", "OFF", []),
    }
}

scpi_enum! {
    /// List sweep mode (`LIST:MODE`).
    ListMode {
        Step => ("STEP", "STEP", []),
        Sequence => ("SEQUENCE", "SEQUENCE", ["SEQ"]),
    }
}

impl MaxMinAvg {
    /// `true` when one of MAX/MIN/AVG is active.
    pub fn is_active(self) -> bool {
        !matches!(self, MaxMinAvg::Off)
    }
}

/// One of the eight comparator tolerance channels.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ComparatorChannel {
    Bin1Low,
    Bin1High,
    Bin2Low,
    Bin2High,
    Bin3Low,
    Bin3High,
    SecondLow,
    SecondHigh,
}

impl serde::Serialize for ComparatorChannel {
    fn serialize<S: serde::Serializer>(&self, s: S) -> std::result::Result<S::Ok, S::Error> {
        s.serialize_str(self.label())
    }
}

impl<'de> serde::Deserialize<'de> for ComparatorChannel {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> std::result::Result<Self, D::Error> {
        let raw = <String as serde::Deserialize>::deserialize(d)?;
        Self::parse(&raw)
            .ok_or_else(|| serde::de::Error::custom(format!("invalid comparator channel {raw:?}")))
    }
}

impl ComparatorChannel {
    pub fn scpi(self) -> &'static str {
        match self {
            ComparatorChannel::Bin1Low => "1L",
            ComparatorChannel::Bin1High => "1H",
            ComparatorChannel::Bin2Low => "2L",
            ComparatorChannel::Bin2High => "2H",
            ComparatorChannel::Bin3Low => "3L",
            ComparatorChannel::Bin3High => "3H",
            ComparatorChannel::SecondLow => "2NDL",
            ComparatorChannel::SecondHigh => "2NDH",
        }
    }

    pub fn label(self) -> &'static str {
        self.scpi()
    }

    pub fn all() -> &'static [ComparatorChannel] {
        &[
            ComparatorChannel::Bin1Low,
            ComparatorChannel::Bin1High,
            ComparatorChannel::Bin2Low,
            ComparatorChannel::Bin2High,
            ComparatorChannel::Bin3Low,
            ComparatorChannel::Bin3High,
            ComparatorChannel::SecondLow,
            ComparatorChannel::SecondHigh,
        ]
    }

    pub fn parse(s: &str) -> Option<Self> {
        let t = s.trim().to_ascii_uppercase();
        ComparatorChannel::all()
            .iter()
            .copied()
            .find(|c| c.scpi() == t || c.label() == t)
    }
}

/// Comparator sorting result reported by `:COMP:TOLERANCE:BIN?`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ComparatorBin {
    Bin1,
    Bin2,
    Bin3,
    Aux,
    Out,
    Unknown,
}

impl ComparatorBin {
    pub fn label(self) -> &'static str {
        match self {
            ComparatorBin::Bin1 => "1",
            ComparatorBin::Bin2 => "2",
            ComparatorBin::Bin3 => "3",
            ComparatorBin::Aux => "AUX",
            ComparatorBin::Out => "OUT",
            ComparatorBin::Unknown => "UNKNOWN",
        }
    }
}

impl serde::Serialize for ComparatorBin {
    fn serialize<S: serde::Serializer>(&self, s: S) -> std::result::Result<S::Ok, S::Error> {
        s.serialize_str(self.label())
    }
}

impl<'de> serde::Deserialize<'de> for ComparatorBin {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> std::result::Result<Self, D::Error> {
        let raw = <String as serde::Deserialize>::deserialize(d)?;
        Ok(ComparatorBin::parse(&raw))
    }
}

impl ComparatorBin {
    pub fn parse(s: &str) -> Self {
        let t = s.trim();
        match t.to_ascii_uppercase().as_str() {
            "1" | "BIN1" | "BIN:1" => ComparatorBin::Bin1,
            "2" | "BIN2" | "BIN:2" => ComparatorBin::Bin2,
            "3" | "BIN3" | "BIN:3" => ComparatorBin::Bin3,
            "AUX" | "BIN:AUX" => ComparatorBin::Aux,
            "OUT" | "BIN:OUT" => ComparatorBin::Out,
            _ => {
                // Firmware answers with a single character: O (out), etc.
                match t.chars().next().map(|c| c.to_ascii_uppercase()) {
                    Some('1') => ComparatorBin::Bin1,
                    Some('2') => ComparatorBin::Bin2,
                    Some('3') => ComparatorBin::Bin3,
                    Some('A') => ComparatorBin::Aux,
                    Some('O') => ComparatorBin::Out,
                    _ => ComparatorBin::Unknown,
                }
            }
        }
    }
}

// ---------------------------------------------------------------------------
// engineering notation
// ---------------------------------------------------------------------------

/// The SI prefixes the meter uses on its front panel.
const PREFIXES: &[(f64, &str)] = &[
    (1e12, "T"),
    (1e9, "G"),
    (1e6, "M"),
    (1e3, "k"),
    (1e0, ""),
    (1e-3, "m"),
    (1e-6, "u"),
    (1e-9, "n"),
    (1e-12, "p"),
    (1e-15, "f"),
];

/// A value split into mantissa, SI prefix and unit, exactly like the panel.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct SiValue {
    /// Mantissa in the prefixed unit (e.g. -174.95 for -174.95 kH).
    pub value: f64,
    /// SI prefix, e.g. `"k"`, `"p"`, `""`.
    pub prefix: String,
    /// Unit including the degree sign if present, e.g. `"H"`, `"F"`, `"Ω"`, `"°"`.
    pub unit: String,
    /// Lossless text equivalent to what the panel shows, e.g. `"-174.95kH"`.
    pub text: String,
}

/// Splits `value` into engineering notation using `prefix_digits` significant
/// digits (the panel shows 4-5 depending on the quantity).
pub fn to_si(value: f64, unit: &str, prefix_digits: usize) -> SiValue {
    if !value.is_finite() {
        return SiValue {
            value: f64::NAN,
            prefix: String::new(),
            unit: unit.to_string(),
            text: format!("{} {}", value, unit),
        };
    }
    if value == 0.0 {
        return SiValue {
            value: 0.0,
            prefix: String::new(),
            unit: unit.to_string(),
            text: format!("{}{}", format_sig(0.0, prefix_digits), unit),
        };
    }
    let abs = value.abs();
    let (scale, prefix) = PREFIXES
        .iter()
        .find(|(threshold, _)| abs >= *threshold)
        .copied()
        .unwrap_or((1e-15, "f"));
    let scaled = value / scale;
    let text = format!("{}{}{}", format_sig(scaled, prefix_digits), prefix, unit);
    SiValue {
        value: scaled,
        prefix: prefix.to_string(),
        unit: unit.to_string(),
        text,
    }
}

fn format_sig(v: f64, digits: usize) -> String {
    let digits = digits.clamp(1, 12);
    if v == 0.0 {
        return "0".to_string();
    }
    let abs = v.abs();
    // decimals needed to keep `digits` significant figures
    let int_digits = if abs >= 1.0 {
        abs.log10().floor() as i32 + 1
    } else {
        0
    };
    let decimals = (digits as i32 - int_digits).max(0) as usize;
    let mut s = format!("{:.*}", decimals, v);
    if s.contains('.') {
        while s.ends_with('0') {
            s.pop();
        }
        if s.ends_with('.') {
            s.pop();
        }
    }
    s
}

/// Parses a panel-style value such as `"-174.95kH"`, `"632.7MΩ"`, `"0.102pF"`.
///
/// Returns `None` for placeholders (`--OL--`, `------`, `-`).
pub fn parse_si(text: &str) -> Option<SiValue> {
    let trimmed = text.trim();
    if trimmed.is_empty()
        || trimmed.starts_with("--")
        || trimmed.chars().all(|c| c == '-' || c == ' ')
        || trimmed == "-"
    {
        return None;
    }
    let bytes: Vec<char> = trimmed.chars().collect();
    let mut idx = 0usize;
    // optional sign
    if bytes.get(idx) == Some(&'+') || bytes.get(idx) == Some(&'-') {
        idx += 1;
    }
    // digits, decimal point and exponent
    let mut went_number = false;
    while idx < bytes.len() {
        let c = bytes[idx];
        if c.is_ascii_digit() || c == '.' {
            idx += 1;
            went_number = true;
            continue;
        }
        if (c == 'e' || c == 'E') && went_number {
            // exponent only when followed by digits or a sign+digits
            let mut j = idx + 1;
            if j < bytes.len() && (bytes[j] == '+' || bytes[j] == '-') {
                j += 1;
            }
            if j < bytes.len() && bytes[j].is_ascii_digit() {
                idx = j;
                while idx < bytes.len() && bytes[idx].is_ascii_digit() {
                    idx += 1;
                }
            }
            break;
        }
        break;
    }
    if !went_number {
        return None;
    }
    let number: String = bytes[..idx].iter().collect();
    let value: f64 = number.parse().ok()?;
    // SI prefix (at most one of the known set; Ω follows directly after).
    let rest: String = bytes[idx..].iter().collect();
    let mut prefix = String::new();
    let mut unit = rest.clone();
    for p in ["da", "p", "n", "u", "μ", "m", "f", "k", "M", "G", "T"] {
        if let Some(tail) = rest.strip_prefix(p) {
            prefix = p.to_string();
            unit = tail.to_string();
            break;
        }
    }
    // `M` is ambiguous with the ohm-less mega prefix but fine here; `m` (milli)
    // never collides because the meter never prints a bare "m" unit.
    if prefix == "μ" {
        prefix = "u".to_string();
    }
    Some(SiValue {
        value,
        prefix,
        unit,
        text: trimmed.to_string(),
    })
}

/// Converts a panel-style value back to base units (e.g. `"-174.95kH"` → -174950.0).
pub fn si_to_base(text: &str) -> Option<f64> {
    let v = parse_si(text)?;
    let scale = match v.prefix.as_str() {
        "T" => 1e12,
        "G" => 1e9,
        "M" => 1e6,
        "k" => 1e3,
        "" => 1e0,
        "m" => 1e-3,
        "u" => 1e-6,
        "n" => 1e-9,
        "p" => 1e-12,
        "f" => 1e-15,
        _ => 1e0,
    };
    Some(v.value * scale)
}

/// Pretty-prints a value with SI prefix, e.g. `to_si_compact(-174950.0, "H")`.
pub fn to_si_compact(value: f64, unit: &str) -> String {
    to_si(value, unit, 5).text
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_replies() {
        assert_eq!(Reply::parse(b"exec success\r\n"), Reply::Success);
        assert_eq!(Reply::parse(b"cmd err\r\n"), Reply::UnknownCommand);
        assert_eq!(Reply::parse(b"exec err\r\n"), Reply::ExecutionError);
        assert_eq!(Reply::parse(b"\r\n"), Reply::Empty);
        assert_eq!(Reply::parse(b"1000\r\n"), Reply::Value("1000".to_string()));
    }

    #[test]
    fn decodes_gbk_ohm() {
        // "632.7MΩ" in GBK
        let raw = [0x36, 0x33, 0x32, 0x2e, 0x37, 0x4d, 0xa6, 0xb8, 0x0d, 0x0a];
        assert_eq!(decode_reply(&raw), "632.7MΩ\r\n");
    }

    #[test]
    fn parses_panel_values() {
        let v = parse_si("-174.95kH").unwrap();
        assert_eq!(v.value, -174.95);
        assert_eq!(v.prefix, "k");
        assert_eq!(v.unit, "H");
        let v = parse_si("632.7MΩ").unwrap();
        assert_eq!(
            (v.value, v.prefix.as_str(), v.unit.as_str()),
            (632.7, "M", "Ω")
        );
        let v = parse_si("0.102pF").unwrap();
        assert_eq!(
            (v.value, v.prefix.as_str(), v.unit.as_str()),
            (0.102, "p", "F")
        );
        let v = parse_si("2.3400").unwrap();
        assert_eq!(
            (v.value, v.prefix.as_str(), v.unit.as_str()),
            (2.34, "", "")
        );
        assert!(parse_si("--OL--").is_none());
        assert!(parse_si("------").is_none());
        assert!(parse_si("-").is_none());
    }

    #[test]
    fn si_round_trip() {
        for raw in [-174950.0, 1.02e-13, 6.327e8, 0.001234, 1.0, 0.0] {
            let si = to_si(raw, "H", 5);
            let back = si_to_base(&si.text).unwrap();
            if raw == 0.0 {
                assert_eq!(back, 0.0);
            } else {
                let rel = (back - raw).abs() / raw.abs();
                assert!(rel < 1e-3, "raw={raw} text={} back={back}", si.text);
            }
        }
    }

    #[test]
    fn enums_parse_firmware_spellings() {
        assert_eq!(Aperture::parse("MEDium"), Some(Aperture::Medium));
        assert_eq!(Equivalent::parse("SERial"), Some(Equivalent::Series));
        assert_eq!(Equivalent::parse("PALlel"), Some(Equivalent::Parallel));
        assert_eq!(DisplayPage::parse("STSTem"), Some(DisplayPage::System));
        assert_eq!(StartMode::parse("Default"), Some(StartMode::Default));
        assert_eq!(ListMode::parse("SEQUENCE"), Some(ListMode::Sequence));
        assert_eq!(
            ComparatorChannel::parse("2NDL"),
            Some(ComparatorChannel::SecondLow)
        );
        assert_eq!(ComparatorBin::parse("O"), ComparatorBin::Out);
    }
}

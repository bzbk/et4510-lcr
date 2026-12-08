//! A behavioural simulator of the ET4510 that speaks the same SCPI dialect.
//!
//! It exists for three reasons: the GUI can be demoed and screenshotted without
//! hardware, the MCP server can be exercised in CI, and the protocol layer gets
//! a deterministic fixture to test against.
//!
//! The simulated DUT is a 1 mH inductor with 2.2 Ω series resistance and 22 pF
//! of parasitic parallel capacitance, so frequency sweeps show the resonance
//! that makes the plot interesting.

use std::collections::VecDeque;
use std::f64::consts::PI;
use std::time::{Duration, Instant};

use crate::error::Result;
use crate::model::DeviceInfo;
use crate::protocol::{
    self, Aperture, BeepTone, ComparatorBin, ComparatorChannel, DisplayPage, Equivalent, ListMode,
    MainParameter, MaxMinAvg, SecondaryParameter, StartMode, TriggerSource, encode_gbk, limits,
};
use crate::transport::Transport;

const SERIES_R_OHM: f64 = 2.2;
const SERIES_L_HENRY: f64 = 1.0e-3;
const PARALLEL_C_FARAD: f64 = 22.0e-12;

#[derive(Debug, Clone, Default)]
struct ListEntry {
    frequency_hz: Option<f64>,
    low: Option<f64>,
    high: Option<f64>,
}

#[derive(Debug, Clone)]
struct SimState {
    frequency_hz: f64,
    level_mv: f64,
    bias_mv: f64,
    aperture: Aperture,
    main: MainParameter,
    secondary: SecondaryParameter,
    equivalent: Equivalent,
    range_auto: bool,
    deviation: bool,
    max_min_avg: MaxMinAvg,
    page: DisplayPage,
    comparator_on: bool,
    comparator_nominal: f64,
    comparator_tolerances: [Option<f64>; limits::COMPARATOR_CHANNELS],
    list_on: bool,
    list_mode: ListMode,
    list: [ListEntry; limits::LIST_POINTS],
    beeper_on: bool,
    beep_pass: BeepTone,
    beep_fail: BeepTone,
    start_mode: StartMode,
    trigger_source: TriggerSource,
    remote: bool,
}

impl Default for SimState {
    fn default() -> Self {
        Self {
            frequency_hz: 1000.0,
            level_mv: 1000.0,
            bias_mv: 0.0,
            aperture: Aperture::Slow,
            main: MainParameter::Inductance,
            secondary: SecondaryParameter::Quality,
            equivalent: Equivalent::Series,
            range_auto: true,
            deviation: false,
            max_min_avg: MaxMinAvg::Off,
            page: DisplayPage::Measurement,
            comparator_on: false,
            comparator_nominal: 0.0,
            comparator_tolerances: [None; limits::COMPARATOR_CHANNELS],
            list_on: false,
            list_mode: ListMode::Sequence,
            list: Default::default(),
            beeper_on: false,
            beep_pass: BeepTone::Long,
            beep_fail: BeepTone::Long,
            start_mode: StartMode::Default,
            trigger_source: TriggerSource::Internal,
            remote: false,
        }
    }
}

/// The simulated instrument; implements [`Transport`] so it drops straight into
/// [`crate::Et4510::new`].
pub struct SimulatedInstrument {
    rng: u64,
    state: SimState,
    info: DeviceInfo,
    input: Vec<u8>,
    output: VecDeque<Vec<u8>>,
    last_update: Instant,
    primary_base: f64,
    secondary_value: f64,
    primary_label: String,
    secondary_label: String,
    overload: bool,
}

impl SimulatedInstrument {
    pub fn new(seed: u64) -> Self {
        Self {
            rng: seed | 1,
            state: SimState::default(),
            info: DeviceInfo {
                manufacturer: "ZC".into(),
                model: "ET4510".into(),
                firmware: "V6.00.2522.079".into(),
                hardware: "V1.14.2437.010".into(),
                serial: "10772639009".into(),
            },
            input: Vec::new(),
            output: VecDeque::new(),
            last_update: Instant::now() - Duration::from_secs(1),
            primary_base: 0.0,
            secondary_value: 0.0,
            primary_label: "Ls".into(),
            secondary_label: "Q".into(),
            overload: false,
        }
    }

    fn next_rand(&mut self) -> f64 {
        // xorshift64*
        let mut x = self.rng;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.rng = x;
        let v = x.wrapping_mul(0x2545_F491_4F6C_DD1D);
        ((v >> 11) as f64) / ((1u64 << 53) as f64)
    }

    fn jitter(&mut self) -> f64 {
        1.0 + (self.next_rand() - 0.5) * 4e-4
    }

    /// Impedance of the simulated DUT at the current frequency.
    fn impedance(&self) -> (f64, f64) {
        let omega = 2.0 * PI * self.state.frequency_hz.max(1.0);
        // series R + L, in parallel with C
        let zr = SERIES_R_OHM;
        let zi = omega * SERIES_L_HENRY;
        // parallel admittance of C
        let yc_i = omega * PARALLEL_C_FARAD;
        let (zr, zi) = {
            // Z_total = 1 / (1/(R+jwL) + jwC)
            let denom = zr * zr + zi * zi;
            let g_r = zr / denom;
            let g_i = -zi / denom;
            let b_r = 0.0;
            let b_i = yc_i;
            let t_r = g_r + b_r;
            let t_i = g_i + b_i;
            let d = t_r * t_r + t_i * t_i;
            (t_r / d, -t_i / d)
        };
        (zr, zi)
    }

    fn measurement_period(&self) -> Duration {
        match self.state.aperture {
            Aperture::Fast => Duration::from_millis(40),
            Aperture::Medium => Duration::from_millis(110),
            Aperture::Slow => Duration::from_millis(280),
        }
    }

    /// Recomputes the cached measurement if the aperture period has elapsed.
    fn refresh_measurement(&mut self, force: bool) {
        if !force && self.last_update.elapsed() < self.measurement_period() {
            return;
        }
        self.last_update = Instant::now();
        let (zr, zi) = self.impedance();
        let omega = 2.0 * PI * self.state.frequency_hz.max(1.0);
        let z_abs = (zr * zr + zi * zi).sqrt();
        self.overload = !(1e-4..=1.0e8).contains(&z_abs);
        let j = self.jitter();
        let secondary_scale = if self.overload { 1.0 } else { j };

        let (plabel, pbase) = match self.state.main {
            MainParameter::Inductance => (
                label("L", self.state.equivalent),
                if omega > 0.0 { (zi / omega) * j } else { 0.0 },
            ),
            MainParameter::Capacitance => (
                label("C", self.state.equivalent),
                if zi != 0.0 {
                    (-1.0 / (omega * zi)) * j
                } else {
                    f64::INFINITY
                },
            ),
            MainParameter::Resistance => (
                label("R", self.state.equivalent),
                if self.state.equivalent == Equivalent::Series {
                    zr
                } else if zr != 0.0 {
                    (z_abs * z_abs) / zr
                } else {
                    f64::INFINITY
                },
            ),
            MainParameter::Impedance => (label("Z", self.state.equivalent), z_abs * j),
            MainParameter::DcResistance => ("DCR".to_string(), SERIES_R_OHM * j),
            MainParameter::ElectrolyticCapacitance => {
                if zi != 0.0 {
                    ("ECs".to_string(), (-1.0 / (omega * zi)) * j)
                } else {
                    ("ECs".to_string(), f64::INFINITY)
                }
            }
            MainParameter::Auto => {
                // Auto picks the "sensible" parameter for the impedance magnitude.
                if z_abs < 10.0 {
                    ("Rs".to_string(), zr)
                } else if zi > 0.0 {
                    ("Ls".to_string(), (zi / omega) * j)
                } else {
                    ("Cs".to_string(), (-1.0 / (omega * zi)) * j)
                }
            }
        };
        let (slabel, svalue) = match self.state.secondary {
            SecondaryParameter::Reactance => ("X".to_string(), zi * secondary_scale),
            SecondaryParameter::Dissipation => (
                "D".to_string(),
                if (zi * zr).abs() > 0.0 {
                    (zr / zi).abs() * secondary_scale
                } else {
                    0.0
                },
            ),
            SecondaryParameter::Quality => (
                "Q".to_string(),
                if zr != 0.0 {
                    (zi / zr).abs() * secondary_scale
                } else {
                    0.0
                },
            ),
            SecondaryParameter::Theta => {
                ("θ".to_string(), zi.atan2(zr).to_degrees() * secondary_scale)
            }
            SecondaryParameter::Esr => ("ESR".to_string(), zr * secondary_scale),
        };

        self.primary_base = pbase;
        self.primary_label = plabel;
        self.secondary_value = svalue;
        self.secondary_label = slabel;
    }

    fn primary_text(&mut self) -> String {
        if self.overload || !self.primary_base.is_finite() {
            return "--OL--".to_string();
        }
        let unit = unit_for(&self.primary_label);
        protocol::to_si(self.primary_base, unit, 5).text
    }

    fn secondary_text(&mut self) -> String {
        if self.overload {
            return "--OL--".to_string();
        }
        let unit = match self.secondary_label.as_str() {
            "X" | "ESR" => "Ω",
            "θ" => "°",
            _ => "",
        };
        protocol::to_si(self.secondary_value, unit, 5).text
    }

    fn bin(&mut self) -> ComparatorBin {
        if !self.state.comparator_on || self.state.comparator_nominal == 0.0 {
            return ComparatorBin::Unknown;
        }
        let nominal = self.state.comparator_nominal;
        let delta_pct = (self.primary_base - nominal) / nominal * 100.0;
        for bin in 0..3usize {
            let low = self.state.comparator_tolerances[bin * 2];
            let high = self.state.comparator_tolerances[bin * 2 + 1];
            let inside_low = low.map(|l| delta_pct >= l).unwrap_or(false);
            let inside_high = high.map(|h| delta_pct <= h).unwrap_or(false);
            if inside_low && inside_high {
                return match bin {
                    0 => ComparatorBin::Bin1,
                    1 => ComparatorBin::Bin2,
                    _ => ComparatorBin::Bin3,
                };
            }
        }
        ComparatorBin::Out
    }

    // -- command handling --------------------------------------------------

    fn reply(&mut self, text: impl Into<String>) {
        let mut line = text.into();
        line.push_str("\r\n");
        self.output.push_back(line.into_bytes());
    }

    fn reply_bool(&mut self, value: bool) {
        self.reply(if value { "ON" } else { "OFF" });
    }

    fn reply_gbk(&mut self, text: impl Into<String>) {
        let mut bytes = encode_gbk(&text.into());
        bytes.extend_from_slice(b"\r\n");
        self.output.push_back(bytes);
    }

    fn ok(&mut self) {
        self.reply(protocol::EXEC_OK);
    }

    fn cmd_err(&mut self) {
        self.reply(protocol::CMD_ERR);
    }

    fn exec_err(&mut self) {
        self.reply(protocol::EXEC_ERR);
    }

    fn handle_line(&mut self, raw: &str) {
        let line = raw.trim();
        if line.is_empty() {
            return;
        }
        let (cmd, mut arg) = match line.split_once(|c: char| c.is_ascii_whitespace()) {
            Some((c, a)) => (c.trim(), Some(a.trim())),
            None => (line.trim(), None),
        };
        let mut cmd_upper = cmd.to_ascii_uppercase();
        if !cmd_upper.starts_with('*') {
            cmd_upper = cmd_upper.trim_start_matches(':').to_string();
        }
        let mut is_query = cmd_upper.ends_with('?');
        if is_query {
            cmd_upper.pop();
        }
        if let Some(a) = arg {
            if a.ends_with('?') {
                is_query = true;
                arg = Some(a.trim_end_matches('?').trim());
            }
        }
        let stem = cmd_upper.trim().to_string();

        match stem.as_str() {
            "*IDN" if is_query => {
                let i = self.info.clone();
                self.reply(format!(
                    "{},{:<16},{},{},{}",
                    i.manufacturer, i.model, i.firmware, i.hardware, i.serial
                ));
            }
            "*STB" if is_query => self.reply("DO_MEASURE"),
            "*TRG" if !is_query => {
                self.refresh_measurement(true);
                self.ok();
            }
            "*RST" if !is_query => {
                self.state = SimState::default();
                self.ok();
            }
            "SYST:VERS" if is_query => self.reply("1999.0"),
            "APER" => self.handle_aperture(is_query, arg),
            "FREQ:CW" => self.handle_freq(is_query, arg),
            "VOLT:LEV" | "VOLT:LEVEL" | "VOLT" => self.handle_level(is_query, arg),
            "BIAS:VOLT:LEV" | "BIAS:VOLTAGE:LEV" | "BIAS:VOLT" => self.handle_bias(is_query, arg),
            "FUNC:IMP:A" => self.handle_main(is_query, arg),
            "FUNC:IMP:B" => self.handle_secondary(is_query, arg),
            "FUNC:IMP:EQU" | "FUNC:IMP:EQUIVALENT" => self.handle_equivalent(is_query, arg),
            "FUNC:IMP:RANG:AUTO" => self.handle_range_auto(is_query, arg),
            "FUNC:DEV:MODE" => self.handle_bool(
                is_query,
                arg,
                |s: &SimState| s.deviation,
                |s: &mut SimState, v| s.deviation = v,
            ),
            "FUNC:COM" => self.handle_max_min_avg(is_query, arg),
            "FUNC:COMV" if is_query => {
                if !self.state.max_min_avg.is_active() {
                    self.reply("OFF");
                } else {
                    self.refresh_measurement(false);
                    self.reply(if self.overload {
                        "--OL--".to_string()
                    } else {
                        fmt_num(self.primary_base)
                    });
                }
            }
            "DISP:PAGE" => self.handle_page(is_query, arg),
            "FETC" | "FETCH" if is_query => self.handle_fetch(),
            "FETC:IMP" | "FETCH:IMP" if is_query => self.handle_fetch(),
            "FETC:INT" if is_query => self.handle_fetch_display(),
            "COMP:STAT" | "COMPARATOR:STAT" | "COMPARATOR:STATE" => self.handle_bool(
                is_query,
                arg,
                |s: &SimState| s.comparator_on,
                |s: &mut SimState, v| s.comparator_on = v,
            ),
            "COMP:TOLERANCE:NOM" | "COMPARATOR:TOLERANCE:NOM" => self.handle_nominal(is_query, arg),
            "COMP:TOLERANCE:BIN" if is_query => {
                if !self.state.comparator_on {
                    self.exec_err();
                } else {
                    self.refresh_measurement(false);
                    let b = self.bin();
                    self.reply(b.label());
                }
            }
            "LIST:STAT" | "LIST:STATE" => self.handle_bool(
                is_query,
                arg,
                |s: &SimState| s.list_on,
                |s: &mut SimState, v| s.list_on = v,
            ),
            "LIST:MODE" => self.handle_list_mode(is_query, arg),
            "LIST:PARA" | "LIST:PARAMETER" => self.handle_list_para(is_query, arg),
            "SYST:BEEP:STAT" | "SYSTEM:BEEP:STAT" => self.handle_bool(
                is_query,
                arg,
                |s: &SimState| s.beeper_on,
                |s: &mut SimState, v| s.beeper_on = v,
            ),
            "SYST:BEEP:PASS" => self.handle_tone(is_query, arg, true),
            "SYST:BEEP:FAIL" => self.handle_tone(is_query, arg, false),
            "SYST:BEEP" | "SYST:BEEPER:IMMEDIATE" if !is_query => self.ok(),
            "SYST:STAR" | "SYST:START" | "SYSTEM:STAR" => self.handle_start_mode(is_query, arg),
            "SYST:SOUR" | "SYST:SOURCE" | "SYSTEM:SOUR" => {
                self.handle_trigger_source(is_query, arg)
            }
            "SYST:REM" | "SYSTEM:REMOTE" if !is_query => {
                self.state.remote = true;
                self.ok();
            }
            "SYST:LOC" | "SYSTEM:LOCAL" if !is_query => {
                self.state.remote = false;
                self.ok();
            }
            "CORR:EXEC" | "CORR:EXECUTE" | "CORRECTION:EXEC" if !is_query => self.ok(),
            _ => {
                // Tolerances carry a dynamic channel token.
                if let Some(channel) = stem
                    .strip_prefix("COMP:TOLERANCE:RANG:")
                    .or_else(|| stem.strip_prefix("COMPARATOR:TOLERANCE:RANGE:"))
                {
                    return self.handle_tolerance(is_query, channel, arg);
                }
                self.cmd_err();
            }
        }
    }

    fn handle_aperture(&mut self, is_query: bool, arg: Option<&str>) {
        if is_query {
            self.reply(self.state.aperture.label());
            return;
        }
        match arg.and_then(Aperture::parse) {
            Some(v) => {
                self.state.aperture = v;
                self.ok();
            }
            None => self.exec_err(),
        }
    }

    fn handle_freq(&mut self, is_query: bool, arg: Option<&str>) {
        if is_query {
            self.reply(fmt_num(self.state.frequency_hz));
            return;
        }
        match arg.and_then(|a| a.parse::<f64>().ok()) {
            Some(v) if (limits::FREQUENCY_HZ_MIN..=limits::FREQUENCY_HZ_MAX).contains(&v) => {
                self.state.frequency_hz = v;
                self.refresh_measurement(true);
                self.ok();
            }
            _ => self.exec_err(),
        }
    }

    fn handle_level(&mut self, is_query: bool, arg: Option<&str>) {
        if is_query {
            self.reply(fmt_num(self.state.level_mv));
            return;
        }
        match arg.and_then(|a| a.parse::<f64>().ok()) {
            Some(v) if (limits::LEVEL_MV_MIN..=limits::LEVEL_MV_MAX).contains(&v) => {
                self.state.level_mv = v;
                self.ok();
            }
            _ => self.exec_err(),
        }
    }

    fn handle_bias(&mut self, is_query: bool, arg: Option<&str>) {
        if is_query {
            self.reply(fmt_num(self.state.bias_mv));
            return;
        }
        match arg.and_then(|a| a.parse::<f64>().ok()) {
            Some(v) if (limits::BIAS_MV_MIN..=limits::BIAS_MV_MAX).contains(&v) => {
                self.state.bias_mv = v;
                self.ok();
            }
            _ => self.exec_err(),
        }
    }

    fn handle_main(&mut self, is_query: bool, arg: Option<&str>) {
        if is_query {
            self.reply(self.state.main.label());
            return;
        }
        match arg.and_then(MainParameter::parse) {
            Some(v) => {
                self.state.main = v;
                self.refresh_measurement(true);
                self.ok();
            }
            None => self.exec_err(),
        }
    }

    fn handle_secondary(&mut self, is_query: bool, arg: Option<&str>) {
        if is_query {
            self.reply(self.state.secondary.label());
            return;
        }
        match arg.and_then(SecondaryParameter::parse) {
            Some(v) => {
                self.state.secondary = v;
                self.refresh_measurement(true);
                self.ok();
            }
            None => self.exec_err(),
        }
    }

    fn handle_equivalent(&mut self, is_query: bool, arg: Option<&str>) {
        if is_query {
            self.reply(match self.state.equivalent {
                Equivalent::Series => "SERial",
                Equivalent::Parallel => "PALlel",
            });
            return;
        }
        match arg.and_then(Equivalent::parse) {
            Some(v) => {
                self.state.equivalent = v;
                self.refresh_measurement(true);
                self.ok();
            }
            None => self.exec_err(),
        }
    }

    fn handle_range_auto(&mut self, is_query: bool, arg: Option<&str>) {
        if is_query {
            self.reply_bool(self.state.range_auto);
            return;
        }
        match parse_bool_arg(arg) {
            Some(v) => {
                self.state.range_auto = v;
                self.ok();
            }
            None => self.exec_err(),
        }
    }

    fn handle_bool(
        &mut self,
        is_query: bool,
        arg: Option<&str>,
        get: impl FnOnce(&SimState) -> bool,
        set: impl FnOnce(&mut SimState, bool),
    ) {
        if is_query {
            let value = get(&self.state);
            self.reply_bool(value);
            return;
        }
        match parse_bool_arg(arg) {
            Some(v) => {
                set(&mut self.state, v);
                self.ok();
            }
            None => self.exec_err(),
        }
    }

    fn handle_max_min_avg(&mut self, is_query: bool, arg: Option<&str>) {
        if is_query {
            self.reply(self.state.max_min_avg.label());
            return;
        }
        match arg.and_then(MaxMinAvg::parse) {
            Some(v) => {
                self.state.max_min_avg = v;
                self.ok();
            }
            None => self.exec_err(),
        }
    }

    fn handle_page(&mut self, is_query: bool, arg: Option<&str>) {
        if is_query {
            // Reproduces the firmware typo for the system page.
            let text = match self.state.page {
                DisplayPage::Measurement => "MEASurement",
                DisplayPage::CompSet => "COMPset",
                DisplayPage::System => "STSTem",
            };
            self.reply(text);
            return;
        }
        match arg.and_then(DisplayPage::parse) {
            Some(v) => {
                self.state.page = v;
                self.ok();
            }
            None => self.exec_err(),
        }
    }

    fn handle_fetch(&mut self) {
        self.refresh_measurement(false);
        let p = if self.overload {
            9.9e37
        } else {
            self.primary_base
        };
        let s = if self.overload {
            9.9e37
        } else {
            self.secondary_value
        };
        self.reply(format!("{p:.6},{s:.6}"));
    }

    fn handle_fetch_display(&mut self) {
        self.refresh_measurement(false);
        if self.state.deviation {
            let delta = self.primary_base * 0.001;
            let dtext = protocol::to_si(delta, unit_for(&self.primary_label), 5).text;
            let ptext = self.primary_text();
            let text = format!("±,{dtext},{},{ptext}", self.primary_label);
            self.reply_gbk(text);
            return;
        }
        let ptext = self.primary_text();
        let stext = self.secondary_text();
        let plabel = self.primary_label.clone();
        let slabel = self.secondary_label.clone();
        if plabel == "DCR" {
            self.reply_gbk(format!("DCR,{ptext},-,{stext}"));
        } else {
            self.reply_gbk(format!("{plabel},{ptext},{slabel},{stext}"));
        }
    }

    fn handle_nominal(&mut self, is_query: bool, arg: Option<&str>) {
        if is_query {
            self.reply(format!("{:+.3e}", self.state.comparator_nominal));
            return;
        }
        match arg.and_then(|a| a.parse::<f64>().ok()) {
            Some(v) if v != 0.0 && v.is_finite() => {
                self.state.comparator_nominal = v;
                self.ok();
            }
            _ => self.exec_err(),
        }
    }

    fn handle_tolerance(&mut self, is_query: bool, channel: &str, arg: Option<&str>) {
        let upper = channel.to_ascii_uppercase();
        let Some(ch) = ComparatorChannel::parse(&upper) else {
            self.cmd_err();
            return;
        };
        let idx = ComparatorChannel::all()
            .iter()
            .position(|c| *c == ch)
            .unwrap_or(0);
        if is_query {
            match self.state.comparator_tolerances[idx] {
                Some(v) => self.reply(format!("{v:.2}")),
                None => self.reply("------"),
            }
            return;
        }
        let cleared = matches!(arg.map(str::trim), Some("--") | Some("---") | None);
        if cleared {
            self.state.comparator_tolerances[idx] = None;
            self.ok();
            return;
        }
        match arg.and_then(|a| a.parse::<f64>().ok()) {
            Some(v) if (-99.99..=99.99).contains(&v) => {
                self.state.comparator_tolerances[idx] = Some(v);
                self.ok();
            }
            _ => self.exec_err(),
        }
    }

    fn handle_list_mode(&mut self, is_query: bool, arg: Option<&str>) {
        if is_query {
            self.reply(self.state.list_mode.label());
            return;
        }
        match arg.and_then(ListMode::parse) {
            Some(v) => {
                self.state.list_mode = v;
                self.ok();
            }
            None => self.exec_err(),
        }
    }

    fn handle_list_para(&mut self, is_query: bool, arg: Option<&str>) {
        if !self.state.list_on {
            self.exec_err();
            return;
        }
        let Some(arg) = arg else {
            self.exec_err();
            return;
        };
        if is_query {
            let idx: usize = arg
                .trim_end_matches('?')
                .trim()
                .parse()
                .unwrap_or(usize::MAX);
            if idx >= limits::LIST_POINTS {
                self.exec_err();
                return;
            }
            let e = &self.state.list[idx];
            let f = e
                .frequency_hz
                .map(|v| format!("{v:06.0}"))
                .unwrap_or_else(|| "------".into());
            let lo = e
                .low
                .map(|v| format!("{v:+.3e}"))
                .unwrap_or_else(|| "------".into());
            let hi = e
                .high
                .map(|v| format!("{v:+.3e}"))
                .unwrap_or_else(|| "------".into());
            self.reply(format!("{idx},{f},{lo},{hi},------,-"));
            return;
        }
        let parts: Vec<&str> = arg.split(',').map(str::trim).collect();
        if parts.len() < 2 {
            self.exec_err();
            return;
        }
        let idx: usize = parts[0].parse().unwrap_or(usize::MAX);
        if idx >= limits::LIST_POINTS {
            self.exec_err();
            return;
        }
        let freq = parts[1]
            .parse::<f64>()
            .ok()
            .filter(|v| (limits::FREQUENCY_HZ_MIN..=limits::FREQUENCY_HZ_MAX).contains(v));
        let low = parts.get(2).and_then(|s| s.parse::<f64>().ok());
        let high = parts.get(3).and_then(|s| s.parse::<f64>().ok());
        match freq {
            Some(f) => {
                self.state.list[idx] = ListEntry {
                    frequency_hz: Some(f),
                    low,
                    high,
                };
                self.ok();
            }
            None => self.exec_err(),
        }
    }

    fn handle_tone(&mut self, is_query: bool, arg: Option<&str>, pass: bool) {
        if is_query {
            self.reply(if pass {
                self.state.beep_pass.label()
            } else {
                self.state.beep_fail.label()
            });
            return;
        }
        match arg.and_then(BeepTone::parse) {
            Some(t) => {
                if pass {
                    self.state.beep_pass = t;
                } else {
                    self.state.beep_fail = t;
                }
                self.ok();
            }
            None => self.exec_err(),
        }
    }

    fn handle_start_mode(&mut self, is_query: bool, arg: Option<&str>) {
        if is_query {
            self.reply(match self.state.start_mode {
                StartMode::Default => "Default",
                StartMode::Last => "LAST",
            });
            return;
        }
        match arg.and_then(StartMode::parse) {
            Some(v) => {
                self.state.start_mode = v;
                self.ok();
            }
            None => self.exec_err(),
        }
    }

    fn handle_trigger_source(&mut self, is_query: bool, arg: Option<&str>) {
        if is_query {
            self.reply(self.state.trigger_source.label());
            return;
        }
        match arg.and_then(TriggerSource::parse) {
            Some(v) => {
                self.state.trigger_source = v;
                self.ok();
            }
            None => self.exec_err(),
        }
    }

    fn process_input(&mut self) {
        while let Some(pos) = self.input.iter().position(|b| *b == b'\n') {
            let line: Vec<u8> = self.input.drain(..=pos).collect();
            let text = String::from_utf8_lossy(&line).to_string();
            self.handle_line(&text);
        }
    }
}

fn label(prefix: &str, equivalent: Equivalent) -> String {
    match equivalent {
        Equivalent::Series => format!("{prefix}s"),
        Equivalent::Parallel => format!("{prefix}p"),
    }
}

fn unit_for(label: &str) -> &'static str {
    match label {
        "Ls" | "Lp" => "H",
        "Cs" | "Cp" | "ECs" | "ECp" => "F",
        "Rs" | "Rp" | "Zs" | "Zp" | "DCR" => "Ω",
        _ => "",
    }
}

fn parse_bool_arg(arg: Option<&str>) -> Option<bool> {
    match arg?.trim().to_ascii_uppercase().as_str() {
        "ON" | "1" => Some(true),
        "OFF" | "0" => Some(false),
        _ => None,
    }
}

fn fmt_num(v: f64) -> String {
    if v.fract() == 0.0 && v.abs() < 1e15 {
        format!("{}", v as i64)
    } else {
        let s = format!("{v:.6}");
        let s = s.trim_end_matches('0').trim_end_matches('.');
        if s.is_empty() {
            "0".into()
        } else {
            s.to_string()
        }
    }
}

impl Transport for SimulatedInstrument {
    fn write_all(&mut self, buf: &[u8]) -> Result<()> {
        self.input.extend_from_slice(buf);
        self.process_input();
        Ok(())
    }

    fn read_line(&mut self, _timeout: Duration) -> Result<Option<Vec<u8>>> {
        Ok(self.output.pop_front())
    }

    fn drain(&mut self) -> Result<()> {
        self.output.clear();
        self.input.clear();
        Ok(())
    }

    fn describe(&self) -> String {
        "sim:ET4510 (built-in simulator)".to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn answers_identity_and_measurements() {
        let mut sim = SimulatedInstrument::new(7);
        sim.write_all(b"*IDN?\r\n").unwrap();
        let line = sim.read_line(Duration::from_millis(10)).unwrap().unwrap();
        let text = String::from_utf8_lossy(&line);
        assert!(text.contains("ET4510"), "{text}");

        sim.write_all(b":FETC?\r\n").unwrap();
        let line = sim.read_line(Duration::from_millis(10)).unwrap().unwrap();
        let text = String::from_utf8_lossy(&line);
        let mut parts = text.trim().split(',');
        let _primary: f64 = parts.next().unwrap().parse().unwrap();
        let _secondary: f64 = parts.next().unwrap().parse().unwrap();
    }

    #[test]
    fn rejects_unknown_commands_and_query_on_set_only() {
        let mut sim = SimulatedInstrument::new(1);
        sim.write_all(b":BOGUS?\r\n").unwrap();
        let line = sim.read_line(Duration::from_millis(10)).unwrap().unwrap();
        assert_eq!(String::from_utf8_lossy(&line).trim(), protocol::CMD_ERR);

        sim.write_all(b":CORR?\r\n").unwrap();
        let line = sim.read_line(Duration::from_millis(10)).unwrap().unwrap();
        assert_eq!(String::from_utf8_lossy(&line).trim(), protocol::CMD_ERR);
    }

    #[test]
    fn list_points_need_the_list_engine() {
        let mut sim = SimulatedInstrument::new(3);
        sim.write_all(b":LIST:PARA 0?\r\n").unwrap();
        let line = sim.read_line(Duration::from_millis(10)).unwrap().unwrap();
        assert_eq!(String::from_utf8_lossy(&line).trim(), protocol::EXEC_ERR);

        sim.write_all(b":LIST:STAT ON\r\n").unwrap();
        let _ = sim.read_line(Duration::from_millis(10));
        sim.write_all(b":LIST:PARA 0,2000,1,10\r\n").unwrap();
        let _ = sim.read_line(Duration::from_millis(10));
        sim.write_all(b":LIST:PARA 0?\r\n").unwrap();
        let line = sim.read_line(Duration::from_millis(10)).unwrap().unwrap();
        assert!(String::from_utf8_lossy(&line).starts_with("0,002000"));
    }
}

//! Catalogue of MCP tools exposed by the ET4510 server.

use serde_json::{Value, json};

/// One MCP tool definition.
#[derive(Debug, Clone)]
pub struct ToolDef {
    pub name: &'static str,
    pub title: &'static str,
    pub description: &'static str,
    pub input_schema: Value,
    /// Read-only tools are the only ones available under `--read-only`.
    pub read_only: bool,
}

fn schema(properties: Value, required: &[&str]) -> Value {
    json!({
        "type": "object",
        "properties": properties,
        "required": required,
        "additionalProperties": false
    })
}

fn enum_prop(values: &[&str], description: &str) -> Value {
    json!({"type": "string", "enum": values, "description": description})
}

/// Returns every tool in a stable order.
pub fn catalogue() -> Vec<ToolDef> {
    vec![
        ToolDef {
            name: "lcr_identify",
            title: "Identify instrument",
            description: "Return the instrument identity (*IDN?): manufacturer, model, firmware, hardware, serial number, plus the transport and connection state.",
            input_schema: schema(json!({}), &[]),
            read_only: true,
        },
        ToolDef {
            name: "lcr_status",
            title: "Read instrument status",
            description: "Return a full snapshot of the front-panel state: measurement function (main and secondary parameter), series/parallel model, frequency (Hz), test level (mV), DC bias (mV), aperture/speed, auto-range, deviation mode, MAX/MIN/AVG, display page, comparator, list sweep, beeper, start mode and trigger source.",
            input_schema: schema(json!({}), &[]),
            read_only: true,
        },
        ToolDef {
            name: "lcr_read",
            title: "Take one measurement",
            description: "Read the current measurement: primary and secondary values with SI prefix and unit (e.g. Ls = -174.95 kH, Q = 3.2194), the raw base-unit numbers from :FETC?, and the front-panel string.",
            input_schema: schema(json!({}), &[]),
            read_only: true,
        },
        ToolDef {
            name: "lcr_capture",
            title: "Capture a burst of readings",
            description: "Poll the meter for a while and return the samples together with min/max/mean/standard deviation of the primary value. Useful for checking stability or drift.",
            input_schema: schema(
                json!({
                    "duration_s": {"type": "number", "minimum": 0.2, "maximum": 60.0, "description": "How long to capture, in seconds. Default 2."},
                    "interval_ms": {"type": "integer", "minimum": 20, "maximum": 2000, "description": "Polling interval in milliseconds. Default 200."}
                }),
                &[],
            ),
            read_only: true,
        },
        ToolDef {
            name: "lcr_configure",
            title: "Change test conditions",
            description: "Apply any subset of front-panel settings in one call. Frequency 10..100000 Hz, level 10..2000 mV, bias 0..1500 mV. Unknown or out-of-range values are rejected before the meter is touched.",
            input_schema: schema(
                json!({
                    "main_parameter": enum_prop(&["AUTO", "R", "C", "L", "Z", "DCR", "ECAP"], "Primary measurement parameter. AUTO picks the sensible parameter automatically."),
                    "secondary_parameter": enum_prop(&["X", "D", "Q", "THR", "ESR"], "Secondary parameter: reactance, dissipation, quality, theta, ESR."),
                    "equivalent": enum_prop(&["SER", "PAL"], "Series (SER) or parallel (PAL) equivalent model."),
                    "frequency_hz": {"type": "number", "minimum": 10, "maximum": 100000, "description": "Test frequency in Hz (ET4510: 10..100000, any integer)."},
                    "level_mv": {"type": "number", "minimum": 10, "maximum": 2000, "description": "AC test level in mV."},
                    "bias_mv": {"type": "number", "minimum": 0, "maximum": 1500, "description": "DC bias in mV."},
                    "aperture": enum_prop(&["FAST", "MED", "SLOW"], "Measurement speed / integration time. SLOW is the most accurate."),
                    "range_auto": {"type": "boolean", "description": "Automatic ranging on (true) or locked at the current range (false)."},
                    "deviation_mode": {"type": "boolean", "description": "Relative (delta) measurement mode."},
                    "max_min_avg": enum_prop(&["MAX", "MIN", "AVG", "OFF"], "Track and hold the maximum, minimum or running average."),
                    "display_page": enum_prop(&["MEAS", "COMPset", "SYSTem"], "Which front-panel page to show."),
                    "comparator_on": {"type": "boolean", "description": "Enable the BIN comparator."},
                    "beeper_on": {"type": "boolean", "description": "Enable the beeper."},
                    "beep_pass": enum_prop(&["LON", "SHO", "OFF"], "Beep tone on PASS."),
                    "beep_fail": enum_prop(&["LON", "SHO", "OFF"], "Beep tone on FAIL."),
                    "start_mode": enum_prop(&["Default", "LAST"], "Power-on state: factory defaults or the last used settings."),
                    "trigger_source": enum_prop(&["INT", "MAN", "EXT"], "Trigger source: internal, manual (*TRG) or external handler."),
                    "list_enabled": {"type": "boolean", "description": "Enable the list sweep engine."},
                    "list_mode": enum_prop(&["STEP", "SEQUENCE"], "List sweep mode."),
                    "remote": {"type": "boolean", "description": "true = remote control (locks the front panel), false = local."}
                }),
                &[],
            ),
            read_only: false,
        },
        ToolDef {
            name: "lcr_set_frequency",
            title: "Set test frequency",
            description: "Set the test frequency in Hz. The ET4510 accepts any integer from 10 to 100000 Hz.",
            input_schema: schema(
                json!({"hz": {"type": "number", "minimum": 10, "maximum": 100000, "description": "Frequency in Hz."}}),
                &["hz"],
            ),
            read_only: false,
        },
        ToolDef {
            name: "lcr_set_level",
            title: "Set AC test level",
            description: "Set the AC test level in mV (10..2000). Not effective in DCR or ECAP mode.",
            input_schema: schema(
                json!({"mv": {"type": "number", "minimum": 10, "maximum": 2000, "description": "Level in millivolts RMS."}}),
                &["mv"],
            ),
            read_only: false,
        },
        ToolDef {
            name: "lcr_set_bias",
            title: "Set DC bias",
            description: "Set the internal DC bias voltage in mV (0..1500).",
            input_schema: schema(
                json!({"mv": {"type": "number", "minimum": 0, "maximum": 1500, "description": "DC bias in millivolts."}}),
                &["mv"],
            ),
            read_only: false,
        },
        ToolDef {
            name: "lcr_set_function",
            title: "Set measurement function",
            description: "Select the primary parameter (L, C, R, Z, DCR, ECAP or AUTO), the secondary parameter (X, D, Q, THR, ESR) and/or the series/parallel model.",
            input_schema: schema(
                json!({
                    "main": enum_prop(&["AUTO", "R", "C", "L", "Z", "DCR", "ECAP"], "Primary parameter."),
                    "secondary": enum_prop(&["X", "D", "Q", "THR", "ESR"], "Secondary parameter."),
                    "equivalent": enum_prop(&["SER", "PAL"], "Series or parallel model.")
                }),
                &[],
            ),
            read_only: false,
        },
        ToolDef {
            name: "lcr_set_aperture",
            title: "Set measurement speed",
            description: "Set the integration time: FAST (~40 ms per reading), MED (~110 ms) or SLOW (~280 ms, most accurate).",
            input_schema: schema(
                json!({"value": enum_prop(&["FAST", "MED", "SLOW"], "Measurement speed.")}),
                &["value"],
            ),
            read_only: false,
        },
        ToolDef {
            name: "lcr_set_range",
            title: "Set ranging mode",
            description: "Turn automatic range selection on, or lock the range at its current value (useful for fast batch measurements).",
            input_schema: schema(
                json!({"auto": {"type": "boolean", "description": "true = auto range, false = lock current range."}}),
                &["auto"],
            ),
            read_only: false,
        },
        ToolDef {
            name: "lcr_set_display_page",
            title: "Set front-panel page",
            description: "Switch the instrument display between the measurement page, the comparator setup page and the system page.",
            input_schema: schema(
                json!({"value": enum_prop(&["MEAS", "COMPset", "SYSTem"], "Display page.")}),
                &["value"],
            ),
            read_only: false,
        },
        ToolDef {
            name: "lcr_trigger",
            title: "Trigger one measurement",
            description: "Send *TRG. Only needed when the trigger source is MAN (manual); with INT (the default) the meter measures continuously.",
            input_schema: schema(json!({}), &[]),
            read_only: false,
        },
        ToolDef {
            name: "lcr_comparator",
            title: "Configure the BIN comparator",
            description: "Switch the sorting comparator on/off and set the nominal value plus the tolerance limits in percent. Channels: 1L/1H, 2L/2H, 3L/3H for the primary parameter and 2NDL/2NDH for the secondary. Use \"--\" semantics by passing null to clear a channel.",
            input_schema: schema(
                json!({
                    "on": {"type": "boolean", "description": "Comparator enable."},
                    "nominal": {"type": "number", "description": "Nominal primary value in base SI units (H, F or ohm). Must be non-zero."},
                    "tolerances": {
                        "type": "object",
                        "description": "Tolerance limits in percent, e.g. {\"1L\": -10, \"1H\": 10}.",
                        "properties": {
                            "1L": {"type": ["number", "null"]}, "1H": {"type": ["number", "null"]},
                            "2L": {"type": ["number", "null"]}, "2H": {"type": ["number", "null"]},
                            "3L": {"type": ["number", "null"]}, "3H": {"type": ["number", "null"]},
                            "2NDL": {"type": ["number", "null"]}, "2NDH": {"type": ["number", "null"]}
                        },
                        "additionalProperties": false
                    },
                    "clear": {"type": "array", "items": {"type": "string"}, "description": "Channels to clear (set to no limit), e.g. [\"1L\",\"1H\"]."}
                }),
                &[],
            ),
            read_only: false,
        },
        ToolDef {
            name: "lcr_comparator_bin",
            title: "Read sorting result",
            description: "Return the current comparator BIN: 1, 2, 3, AUX or OUT. Requires the comparator to be on.",
            input_schema: schema(json!({}), &[]),
            read_only: true,
        },
        ToolDef {
            name: "lcr_list_get",
            title: "Read the list sweep table",
            description: "Return the seven list-scan sequence points: frequency (Hz) and low/high limits. Requires the list engine, which this tool enables temporarily when needed.",
            input_schema: schema(json!({}), &[]),
            read_only: true,
        },
        ToolDef {
            name: "lcr_list_set",
            title: "Write the list sweep table",
            description: "Enable/disable and program the seven-point list scan. Each point has an index 0..6, a frequency and optional low/high limits (base SI units).",
            input_schema: schema(
                json!({
                    "enabled": {"type": "boolean", "description": "Turn the list engine on or off."},
                    "mode": enum_prop(&["STEP", "SEQUENCE"], "STEP = one point per trigger, SEQUENCE = all points per trigger."),
                    "points": {
                        "type": "array",
                        "maxItems": 7,
                        "items": {
                            "type": "object",
                            "properties": {
                                "index": {"type": "integer", "minimum": 0, "maximum": 6},
                                "frequency_hz": {"type": "number", "minimum": 10, "maximum": 100000},
                                "low": {"type": ["number", "null"]},
                                "high": {"type": ["number", "null"]}
                            },
                            "required": ["index", "frequency_hz"],
                            "additionalProperties": false
                        }
                    }
                }),
                &[],
            ),
            read_only: false,
        },
        ToolDef {
            name: "lcr_sweep",
            title: "Frequency sweep",
            description: "Sweep the test frequency and collect a measurement curve. Returns every point (frequency, primary, secondary) plus the axis labels. A 41-point logarithmic sweep from 10 Hz to 100 kHz takes a few seconds.",
            input_schema: schema(
                json!({
                    "start_hz": {"type": "number", "minimum": 10, "maximum": 100000, "description": "First frequency, default 10."},
                    "stop_hz": {"type": "number", "minimum": 10, "maximum": 100000, "description": "Last frequency, default 100000."},
                    "points": {"type": "integer", "minimum": 2, "maximum": 501, "description": "Number of frequency points, default 41."},
                    "log": {"type": "boolean", "description": "Logarithmic spacing (default true)."},
                    "samples": {"type": "integer", "minimum": 1, "maximum": 32, "description": "Readings averaged per point, default 3."},
                    "settle_ms": {"type": "integer", "minimum": 0, "maximum": 5000, "description": "Extra settling delay per point, default 60 ms."}
                }),
                &[],
            ),
            read_only: false,
        },
        ToolDef {
            name: "lcr_correction",
            title: "Run open/short correction",
            description: "Execute the instrument's circuit correction (CORRection:EXECute) for all frequency points. DESTRUCTIVE for accuracy if the fixture is not in the right state: connect nothing (open) or a shorting bar (short) as the front panel asks before running. Requires confirm=true.",
            input_schema: schema(
                json!({"confirm": {"type": "boolean", "description": "Must be true to actually run the correction."}}),
                &["confirm"],
            ),
            read_only: false,
        },
        ToolDef {
            name: "lcr_beeper",
            title: "Configure the beeper",
            description: "Enable/disable the beeper, choose the PASS and FAIL tone shapes, or beep immediately.",
            input_schema: schema(
                json!({
                    "on": {"type": "boolean"},
                    "pass_tone": enum_prop(&["LON", "SHO", "OFF"], "PASS tone."),
                    "fail_tone": enum_prop(&["LON", "SHO", "OFF"], "FAIL tone."),
                    "beep_now": {"type": "boolean", "description": "Sound one beep immediately."}
                }),
                &[],
            ),
            read_only: false,
        },
        ToolDef {
            name: "lcr_remote",
            title: "Local / remote control",
            description: "Switch between local (front panel usable) and remote (panel locked) control. The meter answers commands in either state.",
            input_schema: schema(
                json!({"remote": {"type": "boolean", "description": "true = remote, false = local."}}),
                &["remote"],
            ),
            read_only: false,
        },
        ToolDef {
            name: "lcr_raw",
            title: "Send a raw SCPI command",
            description: "Escape hatch: send one SCPI command verbatim (e.g. \":FETC?\", \"*IDN?\", \"SYST:BEEP\") and return the raw reply. Use this for commands without a dedicated tool.",
            input_schema: schema(
                json!({"command": {"type": "string", "minLength": 1, "maxLength": 128, "description": "The command, without the CR LF terminator."}}),
                &["command"],
            ),
            read_only: false,
        },
        ToolDef {
            name: "lcr_capabilities",
            title: "List device capabilities",
            description: "Return the verified SCPI command table and which high-level features (sweep, list, comparator, correction) are available.",
            input_schema: schema(json!({}), &[]),
            read_only: true,
        },
    ]
}

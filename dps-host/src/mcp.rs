//! `dps150 mcp`: Model Context Protocol server on stdin/stdout (JSON-RPC 2.0, one message
//! per line). Tools: list_devices, get_status, set_output, set_setpoint, get_presets,
//! set_preset, load_preset, save_settings, scpi, and calibration_begin / _point /
//! _reference / _apply / _end, with which an assistant calibrates the output voltage using
//! any reference meter it can read (e.g. through the meter's own MCP server).

use std::collections::HashMap;
use std::io::{BufRead, Write};
use std::time::Duration;

use anyhow::{Result, anyhow, bail};
use serde_json::{Value, json};

use crate::backend::{Backend, select, select_one};
use crate::calibrate::{self, Dev};

/// A calibration in progress on one device.
struct CalSession {
    /// setpoint and PD request to restore at the end
    prev: (f32, f32, u8),
    /// (set, reference, device reading) of the present input level
    rows: Vec<(f32, f32, f32)>,
    /// point waiting for its reference: (set, device reading)
    pending: Option<(f32, f32)>,
}

#[derive(Default)]
struct State {
    cal: HashMap<String, CalSession>,
}

const PROTOCOL: &str = "2025-06-18";

const DEVICE_DOC: &str = "Device: alias, serial number (or unique suffix of at least 4 characters), \
     port (/dev/ttyACM0) or 1-based index from list_devices. May be omitted if exactly one device is connected.";

fn tools() -> Value {
    let dev = json!({"type": "string", "description": DEVICE_DOC});
    let devs = json!({"type": "string", "description": format!("{DEVICE_DOC} Several may be given comma separated, or 'all'.")});
    let preset = json!({"type": "integer", "minimum": 1, "maximum": 6, "description": "Preset number 1..6"});
    let volt = json!({"type": "number", "minimum": 0, "maximum": 30, "description": "Volts"});
    let curr = json!({"type": "number", "minimum": 0, "maximum": 5.1, "description": "Amperes (current limit)"});
    json!([
        {
            "name": "list_devices",
            "description": "List all connected FNIRSI DPS-150 power supplies (open firmware) with their current status: setpoints, output on/off, regulation mode (CV/CC), measured output voltage/current/power, input voltage, temperature.",
            "inputSchema": {"type": "object", "properties": {}},
            "annotations": {"readOnlyHint": true}
        },
        {
            "name": "get_status",
            "description": "Status of one or more power supplies (setpoints, output state, measurements).",
            "inputSchema": {"type": "object", "properties": {"device": devs}},
            "annotations": {"readOnlyHint": true}
        },
        {
            "name": "set_output",
            "description": "Switch the output of one or more power supplies on or off. Check the setpoints first: the output immediately applies the set voltage to whatever is connected.",
            "inputSchema": {"type": "object", "properties": {"device": devs, "on": {"type": "boolean"}}, "required": ["on"]},
            "annotations": {"destructiveHint": true}
        },
        {
            "name": "set_setpoint",
            "description": "Set the output voltage and/or current limit (applied immediately if the output is on). Not stored permanently unless save_settings is called.",
            "inputSchema": {"type": "object", "properties": {"device": devs, "voltage": volt, "current": curr}},
            "annotations": {"destructiveHint": true}
        },
        {
            "name": "get_presets",
            "description": "The six presets (voltage/current pairs) of a power supply.",
            "inputSchema": {"type": "object", "properties": {"device": dev}},
            "annotations": {"readOnlyHint": true}
        },
        {
            "name": "set_preset",
            "description": "Change a preset's voltage and/or current (kept in RAM until save_settings).",
            "inputSchema": {"type": "object", "properties": {"device": dev, "preset": preset, "voltage": volt, "current": curr}, "required": ["preset"]}
        },
        {
            "name": "load_preset",
            "description": "Make a preset the active setpoint (applied immediately if the output is on).",
            "inputSchema": {"type": "object", "properties": {"device": devs, "preset": preset}, "required": ["preset"]},
            "annotations": {"destructiveHint": true}
        },
        {
            "name": "save_settings",
            "description": "Store setpoint and presets in the device's flash (only while the output is off).",
            "inputSchema": {"type": "object", "properties": {"device": devs}}
        },
        {
            "name": "calibration_begin",
            "description": "Start (or continue at another input level) the voltage calibration of a power supply. Requires a reference voltmeter that you can read (e.g. through its own MCP server) connected to the output, and NOTHING else on the output. Switches the USB-PD input to pd_level if given (the firmware keeps a separate voltage calibration per PD level 9/12/15/20 V; levels the source does not offer are reported), switches the output on with a 0.1 A limit and returns suggested set voltages per segment (< 5 V, < 15 V, >= 15 V). Procedure per level: for each suggested voltage call calibration_point, read the meter, call calibration_reference; then calibration_apply; optionally verify a few points the same way; repeat calibration_begin for other levels; finish with calibration_end (save: true to store).",
            "inputSchema": {"type": "object", "properties": {"device": dev, "pd_level": {"type": "integer", "enum": [9, 12, 15, 20]}, "points_per_segment": {"type": "integer", "minimum": 2, "maximum": 10}}},
            "annotations": {"destructiveHint": true}
        },
        {
            "name": "calibration_point",
            "description": "Set the output to a calibration voltage, wait until it is stable and record the device's own reading. Then measure the output with the reference meter and pass the value to calibration_reference.",
            "inputSchema": {"type": "object", "properties": {"device": dev, "voltage": volt}, "required": ["voltage"]},
            "annotations": {"destructiveHint": true}
        },
        {
            "name": "calibration_reference",
            "description": "The reference meter's reading (volts) for the last calibration_point. Returns the output and reading errors of the present calibration at that point.",
            "inputSchema": {"type": "object", "properties": {"device": dev, "measured_voltage": {"type": "number"}}, "required": ["measured_voltage"]}
        },
        {
            "name": "calibration_apply",
            "description": "Fit new setpoint and reading calibration lines from the recorded points (per segment with >= 2 points) and upload them for the present input level (active immediately, not yet saved). Clears the recorded points, so following points verify the new calibration.",
            "inputSchema": {"type": "object", "properties": {"device": dev}}
        },
        {
            "name": "calibration_end",
            "description": "Finish the calibration: output off, previous setpoint and PD request restored; with save: true the calibration is stored in the device flash, else it is active until the device restarts.",
            "inputSchema": {"type": "object", "properties": {"device": dev, "save": {"type": "boolean"}}, "required": ["save"]},
            "annotations": {"destructiveHint": true}
        },
        {
            "name": "scpi",
            "description": "Send a raw SCPI command line to one device and return the replies of its queries. Commands: *IDN?, VOLT <V>, CURR <A>, OUTP ON|OFF, OUTP:MODE?, MEAS:VOLT?, MEAS:CURR?, MEAS:POW?, MEAS:ALL?, MEAS:TEMP?, SYST:PD <9|12|15|20>, PRES<n>..., SYST:BEEP <Hz>,<ms>, SYST:BEEP:PLAY <rtttl>; several separated by ';'.",
            "inputSchema": {"type": "object", "properties": {"device": dev, "command": {"type": "string"}}, "required": ["command"]},
            "annotations": {"destructiveHint": true}
        }
    ])
}

fn arg_f32(a: &Value, k: &str) -> Result<Option<f32>> {
    match a.get(k) {
        None | Some(Value::Null) => Ok(None),
        Some(v) => v.as_f64().map(|x| Some(x as f32)).ok_or_else(|| anyhow!("{k} must be a number")),
    }
}

fn arg_preset(a: &Value) -> Result<u8> {
    a.get("preset")
        .and_then(Value::as_u64)
        .filter(|n| (1..=6).contains(n))
        .map(|n| n as u8)
        .ok_or_else(|| anyhow!("preset must be 1..6"))
}

/// f32 rounded for JSON (no 0.30000001).
fn r2(x: f32) -> f64 {
    (x as f64 * 100.0).round() / 100.0
}

fn r4(x: f32) -> f64 {
    (x as f64 * 10000.0).round() / 10000.0
}

fn session<'a>(st: &'a mut State, id: &str) -> Result<&'a mut CalSession> {
    st.cal.get_mut(id).ok_or_else(|| anyhow!("no calibration in progress on this device: call calibration_begin first"))
}

fn call_cal(b: &dyn Backend, st: &mut State, name: &str, a: &Value, id: String) -> Result<Value> {
    let dev = Dev { b, id: id.clone() };
    match name {
        "calibration_begin" => {
            if !st.cal.contains_key(&id) {
                if dev.q("OUTP?")?.trim() == "1" {
                    bail!("the output is on: switch it off and make sure only the voltmeter is connected");
                }
                let prev = (dev.num("VOLT?")?, dev.num("CURR?")?, dev.num("SYST:PD?")? as u8);
                st.cal.insert(id.clone(), CalSession { prev, rows: Vec::new(), pending: None });
            }
            dev.q("OUTP OFF")?;
            if let Some(l) = a.get("pd_level").and_then(Value::as_u64)
                && dev.input_level(l as u8)?.is_none()
            {
                bail!("the USB-PD source does not provide {l} V");
            }
            let vin = dev.num("MEAS:VOLT:INP?")?;
            let level = dev.num("CAL:VIN?")? as u8;
            let per_seg = a.get("points_per_segment").and_then(Value::as_u64).unwrap_or(5).clamp(2, 10) as usize;
            let plan = calibrate::plan(vin - calibrate::HEADROOM, per_seg);
            let first = plan.first().and_then(|p| p.1.first()).copied().unwrap_or(1.0);
            dev.q(&format!("CURR 0.1;VOLT {first:.3}"))?;
            dev.q("OUTP ON")?;
            let s = session(st, &id)?;
            s.rows.clear();
            s.pending = None;
            Ok(json!({
                "input_voltage": r2(vin),
                "calibration_level": if level == 0 { json!("base (input not at a USB-PD level)") } else { json!(level) },
                "suggested_points": plan
                    .iter()
                    .map(|(seg, p)| json!({"segment": seg, "voltages": p.iter().map(|&v| (v as f64 * 100.0).round() / 100.0).collect::<Vec<_>>()}))
                    .collect::<Vec<_>>(),
                "next": "for each voltage: calibration_point, read the meter, calibration_reference; then calibration_apply"
            }))
        }
        "calibration_point" => {
            let v = arg_f32(a, "voltage")?.ok_or_else(|| anyhow!("voltage missing"))?;
            // 0.2 V tolerance: the suggestions come from an earlier input voltage reading
            let max = dev.num("MEAS:VOLT:INP?")? - calibrate::HEADROOM + 0.2;
            if !(0.1..=max).contains(&v) {
                bail!("voltage must be within 0.1..{max:.1} V at this input voltage");
            }
            session(st, &id)?;
            dev.q(&format!("VOLT {v:.4}"))?;
            dev.wait_cv()?;
            std::thread::sleep(Duration::from_millis(1200));
            let fw = dev.fw_volts()?;
            session(st, &id)?.pending = Some((v, fw));
            Ok(json!({"set": v, "device_reading": r4(fw), "next": "read the reference meter now and call calibration_reference"}))
        }
        "calibration_reference" => {
            let m = arg_f32(a, "measured_voltage")?.ok_or_else(|| anyhow!("measured_voltage missing"))?;
            let s = session(st, &id)?;
            let (v, fw) = s.pending.take().ok_or_else(|| anyhow!("call calibration_point first"))?;
            if (m - v).abs() > 1.0 + v * 0.1 {
                s.pending = Some((v, fw));
                bail!("{m} V is far from the {v} V setpoint: wrong meter range or units (expects volts)?");
            }
            s.rows.push((v, m, fw));
            Ok(json!({
                "set": r4(v), "reference": r4(m), "device_reading": r4(fw),
                "output_error_mV": r2((m - v) * 1e3), "reading_error_mV": r2((fw - m) * 1e3),
                "points_recorded": s.rows.len()
            }))
        }
        "calibration_apply" => {
            let rows = session(st, &id)?.rows.clone();
            let (wo, wr) = calibrate::worst(&rows);
            let lines = calibrate::apply(&dev, &rows)?;
            session(st, &id)?.rows.clear();
            Ok(json!({
                "segments": lines,
                "before": {"worst_output_error_mV": r2(wo), "worst_reading_error_mV": r2(wr)},
                "next": "optionally verify a few points with calibration_point/calibration_reference, then calibration_begin for another level or calibration_end"
            }))
        }
        "calibration_end" => {
            let save = a.get("save").and_then(Value::as_bool).ok_or_else(|| anyhow!("save must be true or false"))?;
            let s = st.cal.remove(&id).ok_or_else(|| anyhow!("no calibration in progress on this device"))?;
            dev.q("OUTP OFF")?;
            dev.q(&format!("VOLT {:.3};CURR {:.3};SYST:PD {}", s.prev.0, s.prev.1, s.prev.2))?;
            if save {
                dev.q("CAL:SAVE")?;
            }
            Ok(json!({"saved": save, "levels_with_own_calibration": dev.q("CAL:VIN:STOR?")?}))
        }
        _ => bail!("unknown tool {name}"),
    }
}

fn call(b: &dyn Backend, st: &mut State, name: &str, a: &Value) -> Result<Value> {
    if name.starts_with("calibration_") {
        let devs = b.devices()?;
        let id = select_one(&devs, a.get("device").and_then(Value::as_str))?;
        let r = call_cal(b, st, name, a, id.clone());
        // never leave the output on after a failure in the middle of a calibration
        if r.is_err() && name != "calibration_reference" && st.cal.contains_key(&id) {
            let _ = b.set_output(&id, false);
        }
        return r;
    }
    let sel = a.get("device").and_then(Value::as_str);
    let devs = b.devices()?;
    let status_of = |ids: &[String]| -> Result<Value> {
        let all = b.devices()?;
        Ok(json!(all.into_iter().filter(|d| ids.contains(&d.id)).collect::<Vec<_>>()))
    };
    match name {
        "list_devices" => Ok(json!(devs)),
        "get_status" => {
            // without a device: all of them
            let ids = match sel {
                Some(_) => select(&devs, sel)?,
                None => devs.iter().map(|d| d.id.clone()).collect(),
            };
            Ok(json!(devs.into_iter().filter(|d| ids.contains(&d.id)).collect::<Vec<_>>()))
        }
        "set_output" => {
            let on = a.get("on").and_then(Value::as_bool).ok_or_else(|| anyhow!("on must be true or false"))?;
            let ids = select(&devs, sel)?;
            for id in &ids {
                b.set_output(id, on)?;
            }
            status_of(&ids)
        }
        "set_setpoint" => {
            let (v, i) = (arg_f32(a, "voltage")?, arg_f32(a, "current")?);
            let ids = select(&devs, sel)?;
            for id in &ids {
                b.set_setpoint(id, v, i)?;
            }
            status_of(&ids)
        }
        "get_presets" => {
            let id = select_one(&devs, sel)?;
            let p = b.presets(&id)?;
            Ok(json!(p.iter().enumerate().map(|(k, p)| json!({"preset": k + 1, "voltage": p.voltage, "current": p.current})).collect::<Vec<_>>()))
        }
        "set_preset" => {
            let id = select_one(&devs, sel)?;
            let n = arg_preset(a)?;
            b.set_preset(&id, n, arg_f32(a, "voltage")?, arg_f32(a, "current")?)?;
            let p = b.presets(&id)?[n as usize - 1];
            Ok(json!({"preset": n, "voltage": p.voltage, "current": p.current}))
        }
        "load_preset" => {
            let n = arg_preset(a)?;
            let ids = select(&devs, sel)?;
            for id in &ids {
                b.load_preset(id, n)?;
            }
            status_of(&ids)
        }
        "save_settings" => {
            let ids = select(&devs, sel)?;
            for id in &ids {
                b.save(id)?;
            }
            Ok(json!({"saved": ids}))
        }
        "scpi" => {
            let id = select_one(&devs, sel)?;
            let cmd = a.get("command").and_then(Value::as_str).ok_or_else(|| anyhow!("command missing"))?;
            Ok(json!({"reply": b.scpi(&id, cmd)?}))
        }
        _ => bail!("unknown tool {name}"),
    }
}

fn handle(b: &dyn Backend, st: &mut State, msg: &Value) -> Option<Value> {
    let id = msg.get("id").cloned();
    let method = msg.get("method").and_then(Value::as_str).unwrap_or("");
    let params = msg.get("params").cloned().unwrap_or(json!({}));
    let result: std::result::Result<Value, (i64, String)> = match method {
        "initialize" => {
            let v = params.get("protocolVersion").and_then(Value::as_str).unwrap_or(PROTOCOL);
            Ok(json!({
                "protocolVersion": v,
                "capabilities": {"tools": {}},
                "serverInfo": {"name": "dps150", "version": env!("CARGO_PKG_VERSION")},
                "instructions": "Controls FNIRSI DPS-150 lab power supplies running the open firmware. \
                    Outputs drive real hardware: confirm voltage and current limit before switching an output on."
            }))
        }
        "ping" => Ok(json!({})),
        "tools/list" => Ok(json!({"tools": tools()})),
        "tools/call" => {
            let name = params.get("name").and_then(Value::as_str).unwrap_or("");
            let args = params.get("arguments").cloned().unwrap_or(json!({}));
            Ok(match call(b, st, name, &args) {
                Ok(v) => json!({"content": [{"type": "text", "text": serde_json::to_string_pretty(&v).unwrap_or_default()}], "isError": false}),
                Err(e) => json!({"content": [{"type": "text", "text": format!("{e:#}")}], "isError": true}),
            })
        }
        m if m.starts_with("notifications/") => return None,
        _ => Err((-32601, format!("method not found: {method}"))),
    };
    let id = id?; // notifications get no answer
    Some(match result {
        Ok(r) => json!({"jsonrpc": "2.0", "id": id, "result": r}),
        Err((code, message)) => json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": message}}),
    })
}

pub fn serve(b: &dyn Backend) -> Result<()> {
    let mut st = State::default();
    let stdin = std::io::stdin();
    let mut out = std::io::stdout().lock();
    for line in stdin.lock().lines() {
        let line = line?;
        if line.trim().is_empty() {
            continue;
        }
        let reply = match serde_json::from_str::<Value>(&line) {
            Ok(msg) => handle(b, &mut st, &msg),
            Err(e) => Some(json!({"jsonrpc": "2.0", "id": null, "error": {"code": -32700, "message": format!("parse error: {e}")}})),
        };
        if let Some(r) = reply {
            writeln!(out, "{r}")?;
            out.flush()?;
        }
    }
    Ok(())
}

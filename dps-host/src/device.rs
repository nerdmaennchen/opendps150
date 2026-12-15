//! One DPS-150 with the open firmware on a USB serial port (SCPI, one line per request).

use std::io::{Read, Write};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use serialport::{ClearBuffer, SerialPort, SerialPortType};

/// pid.codes test VID/PID used by the open firmware.
pub const VID: u16 = 0x1209;
pub const PID: u16 = 0x0001;
pub const N_PRESETS: usize = 6;
pub const V_MAX: f32 = 30.0;
pub const I_MAX: f32 = 5.1;

const REPLY_TIMEOUT: Duration = Duration::from_millis(1000);

/// A port with the open firmware behind it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PortInfo {
    pub port: String,
    /// USB serial number (MCU unique ID): stable across ports and reboots
    pub serial: String,
}

/// All connected devices, sorted by serial number.
pub fn discover() -> Vec<PortInfo> {
    let mut v: Vec<PortInfo> = serialport::available_ports()
        .unwrap_or_default()
        .into_iter()
        .filter_map(|p| match p.port_type {
            SerialPortType::UsbPort(u) if u.vid == VID && u.pid == PID => {
                Some(PortInfo { serial: u.serial_number.unwrap_or_else(|| p.port_name.clone()), port: p.port_name })
            }
            _ => None,
        })
        .collect();
    v.sort_by(|a, b| a.serial.cmp(&b.serial));
    v.dedup_by(|a, b| a.serial == b.serial);
    v
}

/// Measurements and settings of one device.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Status {
    pub v_set: f32,
    pub i_set: f32,
    pub output: bool,
    /// "CV", "CC" or "OFF"
    pub mode: String,
    pub v_out: Option<f32>,
    pub i_out: Option<f32>,
    pub p_out: Option<f32>,
    pub v_in: Option<f32>,
    pub temp_c: Option<f32>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Preset {
    pub voltage: f32,
    pub current: f32,
}

pub struct Device {
    pub info: PortInfo,
    /// Firmware version from `*IDN?` when the port was opened
    pub version: Option<String>,
    port: Box<dyn SerialPort>,
    rx: Vec<u8>,
}

fn num(s: &str) -> Result<f32> {
    s.trim().parse::<f32>().with_context(|| format!("bad number {s:?}"))
}

fn opt(x: f32) -> Option<f32> {
    x.is_finite().then_some(x)
}

impl Device {
    pub fn open(info: PortInfo) -> Result<Self> {
        let port = serialport::new(&info.port, 115_200)
            .timeout(Duration::from_millis(20))
            .open()
            .with_context(|| {
                format!(
                    "cannot open {} (in use by another program? if `dps150 web` runs, use --remote http://127.0.0.1:8150)",
                    info.port
                )
            })?;
        let mut d = Self { info, version: None, port, rx: Vec::new() };
        // a binary measurement stream left on by another client would garble the replies
        d.port.write_all(b"MEAS:STRE OFF\n")?;
        std::thread::sleep(Duration::from_millis(30));
        d.discard_input();
        d.version = d.idn().ok().and_then(|r| idn_version(&r));
        Ok(d)
    }

    fn discard_input(&mut self) {
        let _ = self.port.clear(ClearBuffer::Input);
        let mut buf = [0u8; 512];
        while matches!(self.port.read(&mut buf), Ok(n) if n > 0) {}
        self.rx.clear();
    }

    fn read_line(&mut self) -> Result<String> {
        let deadline = Instant::now() + REPLY_TIMEOUT;
        loop {
            if let Some(pos) = self.rx.iter().position(|&b| b == b'\n') {
                let line: Vec<u8> = self.rx.drain(..=pos).collect();
                return Ok(String::from_utf8_lossy(&line).trim_end_matches(['\r', '\n']).to_string());
            }
            if Instant::now() > deadline {
                bail!("{}: no reply", self.info.port);
            }
            let mut buf = [0u8; 256];
            match self.port.read(&mut buf) {
                Ok(n) => self.rx.extend_from_slice(&buf[..n]),
                Err(e) if e.kind() == std::io::ErrorKind::TimedOut => {}
                Err(e) => return Err(e).with_context(|| format!("{}: read failed", self.info.port)),
            }
        }
    }

    /// Sends one SCPI line (several commands separated by `;` allowed), then checks the
    /// error queue. Returns the replies of the queries (`;`-separated, as sent by the device).
    pub fn exec(&mut self, cmd: &str) -> Result<String> {
        let cmd = cmd.trim();
        if cmd.is_empty() || cmd.contains('\n') {
            bail!("empty or multi-line command");
        }
        self.rx.clear();
        self.port.write_all(format!("{cmd};SYST:ERR?\n").as_bytes())?;
        let reply = self.read_line()?;
        let (data, err) = match reply.rfind(';') {
            Some(i) => (&reply[..i], &reply[i + 1..]),
            None => ("", reply.as_str()),
        };
        if !err.starts_with("0,") {
            bail!("device error {err} for `{cmd}`");
        }
        Ok(data.to_string())
    }

    pub fn status(&mut self) -> Result<Status> {
        let r = self.exec("VOLT?;CURR?;OUTP?;OUTP:MODE?;MEAS:ALL?")?;
        let f: Vec<&str> = r.split(';').collect();
        if f.len() != 5 {
            bail!("unexpected status reply {r:?}");
        }
        let m: Vec<f32> = f[4].split(',').map(num).collect::<Result<_>>()?;
        if m.len() != 4 {
            bail!("unexpected MEAS:ALL reply {:?}", f[4]);
        }
        let (v_out, i_out) = (opt(m[0]), opt(m[1]));
        Ok(Status {
            v_set: num(f[0])?,
            i_set: num(f[1])?,
            output: f[2].trim() == "1",
            mode: f[3].trim().to_string(),
            v_out,
            i_out,
            p_out: v_out.zip(i_out).map(|(v, i)| v * i),
            v_in: opt(m[2]),
            temp_c: opt(m[3]),
        })
    }

    pub fn presets(&mut self) -> Result<Vec<Preset>> {
        let q: Vec<String> = (1..=N_PRESETS).map(|n| format!("PRES{n}?")).collect();
        let r = self.exec(&q.join(";"))?;
        r.split(';')
            .map(|p| {
                let (v, i) = p.split_once(',').with_context(|| format!("bad preset reply {p:?}"))?;
                Ok(Preset { voltage: num(v)?, current: num(i)? })
            })
            .collect()
    }

    pub fn idn(&mut self) -> Result<String> {
        self.exec("*IDN?")
    }
}

/// Version field of an `*IDN?` reply (`opendps150,DPS-150,<serial>,<version>`).
pub fn idn_version(idn: &str) -> Option<String> {
    let v = idn.split(',').nth(3)?.trim();
    (!v.is_empty()).then(|| v.to_string())
}

/// Validates a setpoint before it is sent.
pub fn check_setpoint(v: Option<f32>, i: Option<f32>) -> Result<()> {
    if let Some(v) = v
        && !(0.0..=V_MAX).contains(&v)
    {
        bail!("voltage {v} V outside 0..{V_MAX} V");
    }
    if let Some(i) = i
        && !(0.0..=I_MAX).contains(&i)
    {
        bail!("current {i} A outside 0..{I_MAX} A");
    }
    Ok(())
}

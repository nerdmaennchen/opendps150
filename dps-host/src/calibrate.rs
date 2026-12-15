//! `dps150 calibrate`: voltage calibration per USB-PD input level.
//!
//! For every requested PD level the device is switched to that input voltage, the output
//! is set to several voltages per calibration segment (< 5 V, < 15 V, >= 15 V) and a
//! reference meter gives the true output voltage: typed in by the user or printed by any
//! command. From the points a new VSET (PWM counts per volt) and VMEAS (volts per pin volt)
//! line is fitted per segment and written with CAL:VSET / CAL:VMEAS - the firmware stores
//! them for the present input level. Optionally verified, and saved with CAL:SAVE.
//!
//! The building blocks (`Dev`, `plan`, `apply`) are also used by the MCP calibration tools,
//! so an assistant can drive the procedure with any meter it can read.

use std::io::{BufRead, Write};
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, anyhow, bail};

use crate::backend::Backend;

/// Calibration segments of the voltage setpoint: (from, to) volts.
pub const SEGMENTS: [(f32, f32); 3] = [(0.3, 4.5), (5.0, 13.5), (15.0, 26.0)];
/// Highest output voltage per input voltage (regulator headroom).
pub const HEADROOM: f32 = 1.5;

/// Where the true output voltage comes from.
pub enum Meter {
    /// typed in by the user
    Manual,
    /// shell command printing a number (the last one in its output is used)
    Command(String),
}

impl Meter {
    pub fn parse(spec: &str) -> Result<Self> {
        Ok(if spec == "manual" {
            Meter::Manual
        } else if let Some(c) = spec.strip_prefix("cmd:") {
            Meter::Command(c.to_string())
        } else {
            bail!("meter must be 'manual' or 'cmd:<command printing the voltage>'")
        })
    }

    fn is_manual(&self) -> bool {
        matches!(self, Meter::Manual)
    }

    /// One reference reading in volts (a command is run `n` times and averaged).
    fn read(&self, set: f32, n: usize) -> Result<f32> {
        match self {
            Meter::Manual => loop {
                let line = prompt(&format!("    set {set:6.3} V  ->  measured voltage [V]: "))?;
                let t = line.trim().trim_end_matches(['V', 'v']).trim().replace(',', ".");
                if t.eq_ignore_ascii_case("q") {
                    bail!("aborted by the user");
                }
                match t.parse::<f32>() {
                    Ok(v) if v.is_finite() && (v - set).abs() < 1.0 + set * 0.1 => return Ok(v),
                    Ok(v) => println!("    {v} V is far from the {set} V setpoint - typo? (q aborts)"),
                    Err(_) => println!("    please enter a number like 4.5012 (q aborts)"),
                }
            },
            Meter::Command(cmd) => {
                let mut sum = 0.0;
                for _ in 0..n.max(1) {
                    sum += run_meter(cmd)?;
                }
                Ok(sum / n.max(1) as f32)
            }
        }
    }
}

fn run_meter(cmd: &str) -> Result<f32> {
    let out = std::process::Command::new("sh").arg("-c").arg(cmd).output().context("running the meter command")?;
    if !out.status.success() {
        bail!("meter command failed: {}", String::from_utf8_lossy(&out.stderr).trim());
    }
    let text = String::from_utf8_lossy(&out.stdout);
    text.split(|c: char| c.is_whitespace() || c == ',' || c == ';')
        .filter_map(|w| w.trim_end_matches(['V', 'v']).parse::<f32>().ok())
        .next_back()
        .ok_or_else(|| anyhow!("meter command printed no number: {text:?}"))
}

fn prompt(text: &str) -> Result<String> {
    print!("{text}");
    std::io::stdout().flush()?;
    let mut line = String::new();
    if std::io::stdin().lock().read_line(&mut line)? == 0 {
        bail!("end of input");
    }
    Ok(line)
}

pub fn confirm(text: &str) -> Result<bool> {
    Ok(prompt(&format!("{text} [y/N] "))?.trim().eq_ignore_ascii_case("y"))
}

pub struct Options {
    pub levels: Vec<u8>,
    pub points: Option<usize>,
    pub nref: usize,
    pub settle: f32,
    pub verify: Option<bool>,
    pub save: Option<bool>,
    pub yes: bool,
}

/// Least squares line through the points: y = k * x + d.
pub fn fit(pts: &[(f64, f64)]) -> Result<(f64, f64)> {
    let n = pts.len() as f64;
    let mx = pts.iter().map(|p| p.0).sum::<f64>() / n;
    let my = pts.iter().map(|p| p.1).sum::<f64>() / n;
    let sxx: f64 = pts.iter().map(|p| (p.0 - mx).powi(2)).sum();
    if pts.len() < 2 || sxx < 1e-12 {
        bail!("need at least two different points per segment");
    }
    let k = pts.iter().map(|p| (p.0 - mx) * (p.1 - my)).sum::<f64>() / sxx;
    Ok((k, my - k * mx))
}

/// Calibration points: `per_seg` evenly spaced voltages per segment up to `vmax`.
pub fn plan(vmax: f32, per_seg: usize) -> Vec<(usize, Vec<f32>)> {
    SEGMENTS
        .iter()
        .enumerate()
        .filter_map(|(s, &(a, b))| {
            let b = b.min(vmax);
            if b - a < 1.0 {
                return None;
            }
            let pts = (0..per_seg).map(|k| a + (b - a) * k as f32 / (per_seg - 1).max(1) as f32).map(|v| (v * 100.0).round() / 100.0).collect();
            Some((s, pts))
        })
        .collect()
}

pub struct Dev<'a> {
    pub b: &'a dyn Backend,
    pub id: String,
}

impl Dev<'_> {
    pub fn q(&self, cmd: &str) -> Result<String> {
        self.b.scpi(&self.id, cmd)
    }

    pub fn num(&self, cmd: &str) -> Result<f32> {
        let r = self.q(cmd)?;
        r.trim().parse().with_context(|| format!("{cmd} answered {r:?}"))
    }

    fn cal(&self, name: &str, seg: usize) -> Result<(f64, f64)> {
        let r = self.q(&format!("CAL:{name}? {seg}"))?;
        let (k, d) = r.split_once(',').with_context(|| format!("bad CAL:{name}? reply {r:?}"))?;
        Ok((k.trim().parse()?, d.trim().parse()?))
    }

    /// Device reading averaged over 0.5 s (each MEAS value is a 100 ms average).
    pub fn fw_volts(&self) -> Result<f32> {
        let mut sum = 0.0;
        for _ in 0..5 {
            sum += self.num("MEAS:VOLT?")?;
            std::thread::sleep(Duration::from_millis(100));
        }
        Ok(sum / 5.0)
    }

    pub fn wait_cv(&self) -> Result<()> {
        let t = Instant::now();
        // large downward steps without load take a while
        while self.q("OUTP:MODE?")?.trim() != "CV" {
            if t.elapsed() > Duration::from_secs(10) {
                bail!("output does not reach constant voltage - is there a load on the output?");
            }
            std::thread::sleep(Duration::from_millis(200));
        }
        Ok(())
    }

    /// Switches the PD request and waits until the input and the firmware's calibration
    /// level follow. Returns the measured input voltage, or None if the source does not
    /// offer that level.
    pub fn input_level(&self, level: u8) -> Result<Option<f32>> {
        self.q(&format!("SYST:PD {level}"))?;
        let t = Instant::now();
        while t.elapsed() < Duration::from_secs(10) {
            std::thread::sleep(Duration::from_millis(300));
            let vin = self.num("MEAS:VOLT:INP?")?;
            if (vin - level as f32).abs() < 1.5 && self.num("CAL:VIN?")? as u8 == level {
                return Ok(Some(vin));
            }
        }
        Ok(None)
    }
}

/// (set, reference, device reading) per point; the output must be on.
fn measure(dev: &Dev, meter: &Meter, pts: &[f32], o: &Options) -> Result<Vec<(f32, f32, f32)>> {
    let mut out = Vec::new();
    for &v in pts {
        dev.q(&format!("VOLT {v:.4}"))?;
        dev.wait_cv()?;
        std::thread::sleep(Duration::from_secs_f32(o.settle));
        let fw = dev.fw_volts()?;
        let reference = meter.read(v, o.nref)?;
        println!(
            "    set {v:6.3} V   reference {reference:8.4} V   output error {:+6.2} mV   reading error {:+6.2} mV",
            1e3 * (reference - v),
            1e3 * (fw - reference)
        );
        out.push((v, reference, fw));
    }
    Ok(out)
}

pub fn worst(rows: &[(f32, f32, f32)]) -> (f32, f32) {
    (
        rows.iter().map(|r| (r.1 - r.0).abs()).fold(0.0, f32::max) * 1e3,
        rows.iter().map(|r| (r.2 - r.1).abs()).fold(0.0, f32::max) * 1e3,
    )
}

/// Segment (0..2) of a voltage setpoint.
pub fn segment_of(v: f32) -> usize {
    if v < 5.0 {
        0
    } else if v < 15.0 {
        1
    } else {
        2
    }
}

/// Fits new VSET/VMEAS lines from (set, reference, device reading) points for every
/// segment with at least two points and uploads them (to the active input level).
/// Returns one description line per segment.
pub fn apply(dev: &Dev, rows: &[(f32, f32, f32)]) -> Result<Vec<String>> {
    let mut out = Vec::new();
    for s in 0..3 {
        let r: Vec<&(f32, f32, f32)> = rows.iter().filter(|r| segment_of(r.0) == s).collect();
        if r.len() < 2 {
            if !r.is_empty() {
                out.push(format!("segment {s}: only one point, unchanged"));
            }
            continue;
        }
        let (ks, ds) = dev.cal("VSET", s)?;
        let (km, dm) = dev.cal("VMEAS", s)?;
        // PWM counts that were used for each point, and the pin voltage behind each reading
        let set_pts: Vec<(f64, f64)> = r.iter().map(|x| (x.1 as f64, ks * x.0 as f64 + ds)).collect();
        let meas_pts: Vec<(f64, f64)> = r.iter().map(|x| ((x.2 as f64 - dm) / km, x.1 as f64)).collect();
        let (a, b) = fit(&set_pts)?;
        let (c, e) = fit(&meas_pts)?;
        dev.q(&format!("CAL:VSET {s},{a:.6},{b:.6};CAL:VMEAS {s},{c:.6},{e:.6}"))?;
        out.push(format!("segment {s}: VSET {ks:.4}/{ds:.4} -> {a:.4}/{b:.4}   VMEAS {km:.5}/{dm:.5} -> {c:.5}/{e:.5}"));
    }
    Ok(out)
}

/// One input level: measure, fit, upload, verify.
fn level(dev: &Dev, meter: &Meter, segs: &[(usize, Vec<f32>)], o: &Options, verify: bool) -> Result<()> {
    let all: Vec<f32> = segs.iter().flat_map(|(_, p)| p.iter().copied()).collect();
    dev.q(&format!("OUTP OFF;CURR 0.1;VOLT {:.3}", all[0]))?;
    dev.q("OUTP ON")?;
    std::thread::sleep(Duration::from_millis(800));
    println!("  measuring with the present calibration:");
    let rows = measure(dev, meter, &all, o)?;
    for line in apply(dev, &rows)? {
        println!("  {line}");
    }
    let (wo, wr) = worst(&rows);
    println!("  before: worst output error {wo:.2} mV, worst reading error {wr:.2} mV");
    if verify {
        println!("  verifying the new calibration:");
        let check = measure(dev, meter, &all, o)?;
        let (wo, wr) = worst(&check);
        println!("  after:  worst output error {wo:.2} mV, worst reading error {wr:.2} mV");
    }
    dev.q("OUTP OFF")?;
    Ok(())
}

pub fn run(b: Arc<dyn Backend>, id: String, meter: Meter, o: Options) -> Result<()> {
    let dev = Dev { b: b.as_ref(), id: id.clone() };
    let manual = meter.is_manual();
    let per_seg = o.points.unwrap_or(if manual { 2 } else { 5 }).clamp(2, 10);
    let verify = o.verify.unwrap_or(!manual);

    let st = b.devices()?.into_iter().find(|d| d.id == id).and_then(|d| d.status).ok_or_else(|| anyhow!("device not answering"))?;
    if st.output {
        bail!("switch the output off first");
    }
    let prev_pd = dev.num("SYST:PD?")? as u8;
    println!("Voltage calibration of {id}");
    println!("  input levels {:?}, {per_seg} points per segment, reference: {}", o.levels, match &meter {
        Meter::Manual => "typed in".to_string(),
        Meter::Command(c) => format!("command {c:?}"),
    });
    println!("  The output is switched on (up to 26 V, current limit 0.1 A).");
    println!("  Connect ONLY the voltmeter to the output (no load, no PC-grounded instruments).");
    if !o.yes && !confirm("Start?")? {
        return Ok(());
    }
    // output off and settings back on Ctrl+C
    {
        let (b, id) = (b.clone(), id.clone());
        let (v, i) = (st.v_set, st.i_set);
        let _ = ctrlc::set_handler(move || {
            let _ = b.set_output(&id, false);
            let _ = b.scpi(&id, &format!("VOLT {v:.3};CURR {i:.3};SYST:PD {prev_pd}"));
            eprintln!("\ninterrupted: output off, setpoint and PD request restored (calibration changes are not saved)");
            std::process::exit(130);
        });
    }

    let mut done = Vec::new();
    let result = (|| -> Result<()> {
        for &l in &o.levels {
            println!("\n== input {l} V ==");
            let Some(vin) = dev.input_level(l)? else {
                println!("  the USB-PD source does not provide {l} V - skipped");
                continue;
            };
            let segs = plan(vin - HEADROOM, per_seg);
            println!("  input {vin:.2} V: calibrating segments {:?} up to {:.1} V", segs.iter().map(|s| s.0).collect::<Vec<_>>(), vin - HEADROOM);
            level(&dev, &meter, &segs, &o, verify)?;
            done.push(l);
        }
        Ok(())
    })();
    // always: output off, previous setpoint and PD request
    let _ = dev.q("OUTP OFF");
    let _ = dev.q(&format!("VOLT {:.3};CURR {:.3};SYST:PD {prev_pd}", st.v_set, st.i_set));
    result?;

    println!();
    if done.is_empty() {
        println!("nothing calibrated");
        return Ok(());
    }
    println!("calibrated input levels: {done:?} (device has own calibrations for: {})", dev.q("CAL:VIN:STOR?")?);
    let save = match o.save {
        Some(s) => s,
        None if o.yes => false,
        None => confirm("Store the calibration in the device flash?")?,
    };
    if save {
        dev.q("CAL:SAVE")?;
        println!("saved");
    } else {
        println!("not saved: active until the device restarts (dps150 save or CAL:SAVE stores it)");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fit_line() {
        let (k, d) = fit(&[(1.0, 3.0), (2.0, 5.0), (3.0, 7.0)]).unwrap();
        assert!((k - 2.0).abs() < 1e-9 && (d - 1.0).abs() < 1e-9);
        assert!(fit(&[(1.0, 1.0)]).is_err());
    }

    #[test]
    fn segments() {
        assert_eq!(segment_of(4.99), 0);
        assert_eq!(segment_of(5.0), 1);
        assert_eq!(segment_of(15.0), 2);
    }

    #[test]
    fn plans() {
        // 20 V input: all three segments, up to 18.5 V
        let p = plan(18.5, 2);
        assert_eq!(p, vec![(0, vec![0.3, 4.5]), (1, vec![5.0, 13.5]), (2, vec![15.0, 18.5])]);
        // 9 V input: segment 2 impossible, segment 1 shortened
        let p = plan(7.5, 3);
        assert_eq!(p, vec![(0, vec![0.3, 2.4, 4.5]), (1, vec![5.0, 6.25, 7.5])]);
    }

    #[test]
    fn meters() {
        assert!(matches!(Meter::parse("manual").unwrap(), Meter::Manual));
        assert!(matches!(Meter::parse("cmd:echo 1.5").unwrap(), Meter::Command(_)));
        assert!(Meter::parse("http://127.0.0.1:8040").is_err());
        assert_eq!(Meter::Command("echo 'U = 4.5012 V'".into()).read(4.5, 1).unwrap(), 4.5012);
    }
}

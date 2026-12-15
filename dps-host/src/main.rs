//! `dps150`: control FNIRSI DPS-150 power supplies (open firmware) over USB.

use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;

use anyhow::{Context, Result, anyhow, bail};
use clap::{Parser, Subcommand};

use dps_host::backend::{self, Backend, DeviceView, Local, Remote, select, select_one, short_id};
use dps_host::calibrate::confirm;
use dps_host::firmware::{self, Drive};

#[derive(Parser)]
#[command(
    name = "dps150",
    version,
    about = "Control FNIRSI DPS-150 power supplies running the open firmware",
    after_help = "DEVICES: --device takes an alias, a serial number (or a unique suffix of it), a port \
                  (/dev/ttyACM0), an index from `dps150 list`, `all`, or a comma separated list of these. \
                  Without --device the only connected device is used.\n\n\
                  A serial port can only be used by one program at a time. Run `dps150 web` (or \
                  `dps150 tui --web`) and point the other tools to it with --remote http://127.0.0.1:8150."
)]
struct Cli {
    /// Device(s) to act on
    #[arg(short, long, global = true, env = "DPS150_DEVICE")]
    device: Option<String>,
    /// Use a running `dps150 web` server instead of the USB ports
    #[arg(long, global = true, env = "DPS150_REMOTE", value_name = "URL")]
    remote: Option<String>,
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// List connected devices
    #[command(alias = "ls")]
    List,
    /// Setpoints, output state and measurements
    Status {
        #[arg(long)]
        json: bool,
    },
    /// Switch the output on
    On,
    /// Switch the output off
    Off,
    /// Set voltage and/or current limit, optionally switch the output
    Set {
        /// Voltage in V
        #[arg(short = 'u', long, alias = "volt")]
        voltage: Option<f32>,
        /// Current limit in A
        #[arg(short = 'i', long, alias = "curr")]
        current: Option<f32>,
        /// Switch the output on afterwards
        #[arg(long, conflicts_with = "off")]
        on: bool,
        /// Switch the output off afterwards
        #[arg(long)]
        off: bool,
    },
    /// Show, change or load presets
    Preset {
        #[command(subcommand)]
        cmd: PresetCmd,
    },
    /// Store setpoint and presets in the device flash (output must be off)
    Save,
    /// Send raw SCPI command lines and print the replies
    Scpi {
        #[arg(required = true)]
        commands: Vec<String>,
    },
    /// Voltage calibration per USB-PD input level with a reference voltmeter
    #[command(after_help = "METER: 'manual' (type the readings in) or 'cmd:<shell command>' that prints the \
                  voltage (run once per reading, the last number in its output counts).\n\n\
                  For a fully automatic calibration let an AI assistant drive the MCP tools \
                  calibration_begin/_point/_reference/_apply/_end together with your meter's own \
                  MCP server or command line tool (see README).\n\nOnly the voltmeter may be connected to the output.")]
    Calibrate {
        /// Reference meter
        #[arg(short, long, default_value = "manual")]
        meter: String,
        /// USB-PD input levels to calibrate
        #[arg(long, value_delimiter = ',', default_value = "9,12,15,20")]
        pd: Vec<u8>,
        /// Points per segment (default 2 when typing, 5 with a meter command)
        #[arg(long)]
        points: Option<usize>,
        /// Meter readings averaged per point
        #[arg(long, default_value_t = 5)]
        nref: usize,
        /// Seconds to wait after each step
        #[arg(long, default_value_t = 1.2)]
        settle: f32,
        /// Check the new calibration with a second pass (default with a meter)
        #[arg(long, overrides_with = "no_verify")]
        verify: bool,
        #[arg(long)]
        no_verify: bool,
        /// Store in the device flash without asking
        #[arg(long)]
        save: bool,
        /// Do not ask (start immediately; does not save unless --save)
        #[arg(short, long)]
        yes: bool,
    },
    /// Install a firmware image through the USB bootloader (output must be off)
    #[command(after_help = "Without FILE the latest release is downloaded from GitHub. The device switches \
                  to its USB bootloader (a USB drive), the image is copied onto it, the bootloader \
                  programs it and starts it; calibration and settings stay. Linux mounts the drive \
                  with udisksctl.\n\n\
                  A device that is already in bootloader mode (HOME held at power-on, e.g. with the stock \
                  firmware) is updated with --drive (found automatically, or give its mount point).")]
    Update {
        /// Firmware image (.bin)
        file: Option<PathBuf>,
        /// Only show the installed versions and the latest release
        #[arg(long)]
        check: bool,
        /// Write to a device in bootloader mode: its drive (found automatically without a path)
        #[arg(long, value_name = "MOUNT_POINT", num_args = 0..=1)]
        drive: Option<Option<PathBuf>>,
        /// Do not ask
        #[arg(short, long)]
        yes: bool,
    },
    /// Give a device a name (without NAME: remove it)
    Alias { device: String, name: Option<String> },
    /// Terminal UI
    Tui {
        /// Also serve the web UI and API on this address (e.g. 127.0.0.1:8150)
        #[arg(long, value_name = "ADDR")]
        web: Option<SocketAddr>,
    },
    /// Web UI and JSON API
    Web {
        #[arg(long, default_value = "127.0.0.1:8150")]
        listen: SocketAddr,
    },
    /// MCP server on stdin/stdout (for AI assistants)
    Mcp,
}

#[derive(Subcommand)]
enum PresetCmd {
    /// Show all six presets
    #[command(alias = "ls")]
    List,
    /// Change preset N (1..6)
    Set {
        n: u8,
        #[arg(short = 'u', long, alias = "volt")]
        voltage: Option<f32>,
        #[arg(short = 'i', long, alias = "curr")]
        current: Option<f32>,
    },
    /// Make preset N the active setpoint
    Load { n: u8 },
}

fn fmt(x: Option<f32>, d: usize) -> String {
    x.map_or("--".into(), |x| format!("{x:.d$}"))
}

fn status_line(d: &DeviceView) -> String {
    let head = format!("{:<12} {:<13}", d.name(), d.port);
    match &d.status {
        Some(s) => format!(
            "{head} {:<3} {:<3}  set {:>5.2} V {:>5.3} A   out {:>6} V {:>5} A {:>6} W   in {:>4} V  {:>4} °C",
            if s.output { "ON" } else { "off" },
            s.mode,
            s.v_set,
            s.i_set,
            fmt(s.v_out, 3),
            fmt(s.i_out, 3),
            fmt(s.p_out, 2),
            fmt(s.v_in, 1),
            fmt(s.temp_c, 1)
        ),
        None => format!("{head} error: {}", d.error.as_deref().unwrap_or("no answer")),
    }
}

fn main() {
    if let Err(e) = run() {
        eprintln!("dps150: {e:#}");
        std::process::exit(1);
    }
}

fn run() -> Result<()> {
    let cli = Cli::parse();
    let b: Arc<dyn Backend> = match &cli.remote {
        Some(url) => Arc::new(Remote::new(url)),
        None => Arc::new(Local::new()),
    };
    let sel = cli.device.as_deref();
    let devices = || b.devices();
    // acts on every selected device, reports all failures
    let each = |f: &dyn Fn(&str) -> Result<()>| -> Result<()> {
        let devs = devices()?;
        let ids = select(&devs, sel)?;
        let mut failed = 0;
        for id in &ids {
            if let Err(e) = f(id) {
                let name = devs.iter().find(|d| &d.id == id).map_or_else(|| short_id(id), |d| d.name());
                eprintln!("{name}: {e:#}");
                failed += 1;
            }
        }
        if failed > 0 {
            bail!("{failed} of {} device(s) failed", ids.len());
        }
        Ok(())
    };

    match cli.cmd {
        Cmd::List => {
            let devs = devices()?;
            if devs.is_empty() {
                println!("no DPS-150 with the open firmware connected");
            }
            for (k, d) in devs.iter().enumerate() {
                println!("{:>2}  {:<12} {:<13} {}", k + 1, d.alias.as_deref().unwrap_or("-"), d.port, d.id);
            }
        }
        Cmd::Status { json } => {
            let devs = devices()?;
            let ids = match sel {
                Some(_) => select(&devs, sel)?,
                None => devs.iter().map(|d| d.id.clone()).collect(),
            };
            let shown: Vec<&DeviceView> = devs.iter().filter(|d| ids.contains(&d.id)).collect();
            if json {
                println!("{}", serde_json::to_string_pretty(&shown)?);
            } else if shown.is_empty() {
                println!("no DPS-150 with the open firmware connected");
            } else {
                for d in shown {
                    println!("{}", status_line(d));
                }
            }
        }
        Cmd::On => each(&|id| b.set_output(id, true))?,
        Cmd::Off => each(&|id| b.set_output(id, false))?,
        Cmd::Set { voltage, current, on, off } => {
            if voltage.is_none() && current.is_none() && !on && !off {
                bail!("nothing to set: give --voltage, --current, --on or --off");
            }
            each(&|id| {
                if voltage.is_some() || current.is_some() {
                    b.set_setpoint(id, voltage, current)?;
                }
                if on || off {
                    b.set_output(id, on)?;
                }
                Ok(())
            })?;
        }
        Cmd::Preset { cmd } => match cmd {
            PresetCmd::List => {
                let devs = devices()?;
                let id = select_one(&devs, sel)?;
                for (k, p) in b.presets(&id)?.iter().enumerate() {
                    println!("P{}  {:>5.2} V  {:>5.3} A", k + 1, p.voltage, p.current);
                }
            }
            PresetCmd::Set { n, voltage, current } => each(&|id| b.set_preset(id, n, voltage, current))?,
            PresetCmd::Load { n } => each(&|id| b.load_preset(id, n))?,
        },
        Cmd::Save => each(&|id| b.save(id))?,
        Cmd::Scpi { commands } => {
            let devs = devices()?;
            let id = select_one(&devs, sel)?;
            for c in commands {
                let r = b.scpi(&id, &c)?;
                if !r.is_empty() {
                    println!("{r}");
                }
            }
        }
        Cmd::Alias { device, name } => {
            let devs = devices()?;
            let id = select_one(&devs, Some(&device))?;
            backend::store_alias(&id, name.as_deref())?;
            match name {
                Some(n) => println!("{id} is now {n:?}"),
                None => println!("alias of {id} removed"),
            }
        }
        Cmd::Calibrate { meter, pd, points, nref, settle, verify, no_verify, save, yes } => {
            for l in &pd {
                if !matches!(l, 9 | 12 | 15 | 20) {
                    bail!("PD level {l} V: only 9, 12, 15 and 20 are possible");
                }
            }
            let devs = devices()?;
            let id = select_one(&devs, sel)?;
            let opts = dps_host::calibrate::Options {
                levels: pd,
                points,
                nref: nref.max(1),
                settle,
                verify: if verify { Some(true) } else if no_verify { Some(false) } else { None },
                save: save.then_some(true),
                yes,
            };
            dps_host::calibrate::run(b.clone(), id, dps_host::calibrate::Meter::parse(&meter)?, opts)?;
        }
        Cmd::Update { file, check, drive, yes } => update(&b, sel, cli.remote.is_some(), file, check, drive, yes)?,
        Cmd::Tui { web } => {
            if let Some(addr) = web {
                dps_host::web::spawn(b.clone(), addr)?;
            }
            dps_host::tui::run(b)?;
        }
        Cmd::Web { listen } => dps_host::web::serve(b, listen)?,
        Cmd::Mcp => dps_host::mcp::serve(b.as_ref())?,
    }
    Ok(())
}

fn update(
    b: &Arc<dyn Backend>,
    sel: Option<&str>,
    remote: bool,
    file: Option<PathBuf>,
    check: bool,
    drive: Option<Option<PathBuf>>,
    yes: bool,
) -> Result<()> {
    let ask = |text: &str| -> Result<()> {
        if !yes && !confirm(text)? {
            bail!("cancelled");
        }
        Ok(())
    };
    if check {
        for d in b.devices()? {
            println!("{:<12} {:<13} firmware {}", d.name(), d.port, d.version.as_deref().unwrap_or("?"));
        }
        let r = firmware::latest_release()?;
        println!("latest release: {} ({} bytes)", r.tag, r.size);
        return Ok(());
    }
    let (image, what) = match &file {
        Some(f) => {
            let img = std::fs::read(f).with_context(|| format!("reading {}", f.display()))?;
            (img, f.display().to_string())
        }
        None => {
            let r = firmware::latest_release()?;
            println!("downloading release {} ...", r.tag);
            (firmware::download(&r)?, format!("release {}", r.tag))
        }
    };
    let info = firmware::check_image(&image)?;
    println!(
        "{what}: {} bytes, reset vector {:#010x}{}",
        info.size,
        info.reset_vector,
        if info.open_firmware { "" } else { " (not opendps150)" }
    );

    // a device already in bootloader mode: given explicitly, or the only DPS-150 around
    let devs = if drive.is_some() { Vec::new() } else { b.devices()? };
    let direct = match drive {
        Some(Some(path)) => Some(Drive::at(&path)),
        Some(None) => Some(firmware::find_drive()?.ok_or_else(|| anyhow!("no DPS-150 in bootloader mode found"))?),
        None if devs.is_empty() && !remote => firmware::find_drive()?,
        None => None,
    };
    if let Some(d) = direct {
        if remote {
            bail!("--drive works only on the machine the device is connected to");
        }
        ask(&format!("Install {what} through the bootloader drive {}?", d.describe()))?;
        let _busy = firmware::lock()?;
        firmware::write_image(&d, &image, &|m| println!("  {m}"))?;
        println!("written: the bootloader programs the image and starts it (unplug and replug if nothing happens)");
        return Ok(());
    }

    let ids = select(&devs, sel)?;
    let mut failed = 0;
    for id in &ids {
        let d = devs.iter().find(|d| &d.id == id).unwrap();
        let name = d.name();
        let run = || -> Result<()> {
            ask(&format!("Update {name} (firmware {}) with {what}?", d.version.as_deref().unwrap_or("?")))?;
            let r = b.update_firmware(id, &image, &|m| println!("  {m}"))?;
            match r.new_version {
                Some(v) => println!("{name}: firmware {} -> {v}", r.old_version.as_deref().unwrap_or("?")),
                None => println!("{name}: image installed"),
            }
            Ok(())
        };
        if let Err(e) = run() {
            eprintln!("{name}: {e:#}");
            failed += 1;
        }
    }
    if failed > 0 {
        bail!("{failed} of {} device(s) failed", ids.len());
    }
    Ok(())
}

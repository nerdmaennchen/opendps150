//! Access to all connected devices, either directly over USB (`Local`) or through a
//! running `dps150 web` instance (`Remote`). A serial port can only be opened by one
//! program, so TUI, MCP server and CLI can share the devices through one web server.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, anyhow, bail};
use serde::{Deserialize, Serialize};

use crate::device::{self, Device, N_PRESETS, PortInfo, Preset, Status, check_setpoint};
use crate::firmware::{self, UpdateResult};

/// One device as seen by the frontends.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct DeviceView {
    /// stable id: the USB serial number
    pub id: String,
    pub port: String,
    pub alias: Option<String>,
    pub status: Option<Status>,
    /// set when the device did not answer
    pub error: Option<String>,
    /// firmware version (`*IDN?`)
    #[serde(default)]
    pub version: Option<String>,
}

impl DeviceView {
    /// Alias if set, else the last 8 characters of the serial number.
    pub fn name(&self) -> String {
        self.alias.clone().unwrap_or_else(|| short_id(&self.id))
    }
}

pub fn short_id(id: &str) -> String {
    id[id.len().saturating_sub(8)..].to_string()
}

pub trait Backend: Send + Sync {
    fn devices(&self) -> Result<Vec<DeviceView>>;
    fn set_output(&self, id: &str, on: bool) -> Result<()>;
    fn set_setpoint(&self, id: &str, voltage: Option<f32>, current: Option<f32>) -> Result<()>;
    fn presets(&self, id: &str) -> Result<Vec<Preset>>;
    /// `n` = 1..=6
    fn set_preset(&self, id: &str, n: u8, voltage: Option<f32>, current: Option<f32>) -> Result<()>;
    fn load_preset(&self, id: &str, n: u8) -> Result<()>;
    /// Stores setpoint and presets in the device flash (output must be off).
    fn save(&self, id: &str) -> Result<()>;
    /// Raw SCPI line; returns the query replies.
    fn scpi(&self, id: &str, command: &str) -> Result<String>;
    /// Installs a firmware image through the USB bootloader (output must be off) and waits
    /// until the device is back. `log` receives progress messages.
    fn update_firmware(&self, id: &str, image: &[u8], log: &dyn Fn(&str)) -> Result<UpdateResult>;
}

fn check_preset(n: u8) -> Result<()> {
    if !(1..=N_PRESETS as u8).contains(&n) {
        bail!("preset {n} outside 1..{N_PRESETS}");
    }
    Ok(())
}

fn set_cmd(prefix: &str, voltage: Option<f32>, current: Option<f32>) -> Result<String> {
    check_setpoint(voltage, current)?;
    let mut parts = Vec::new();
    if let Some(v) = voltage {
        parts.push(format!("{prefix}VOLT {v:.3}"));
    }
    if let Some(i) = current {
        parts.push(format!("{prefix}CURR {i:.3}"));
    }
    if parts.is_empty() {
        bail!("neither voltage nor current given");
    }
    Ok(parts.join(";"))
}

// ---------------------------------------------------------------- aliases

/// `serial name` per line in `$XDG_CONFIG_HOME/dps150/aliases` (or `~/.config/...`).
pub fn alias_file() -> Option<std::path::PathBuf> {
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .map(std::path::PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| std::path::PathBuf::from(h).join(".config")))?;
    Some(base.join("dps150").join("aliases"))
}

pub fn load_aliases() -> BTreeMap<String, String> {
    let Some(path) = alias_file() else { return BTreeMap::new() };
    let Ok(text) = std::fs::read_to_string(path) else { return BTreeMap::new() };
    text.lines()
        .filter_map(|l| {
            let l = l.trim();
            if l.is_empty() || l.starts_with('#') {
                return None;
            }
            let (id, name) = l.split_once(char::is_whitespace)?;
            Some((id.to_string(), name.trim().to_string()))
        })
        .collect()
}

/// Sets (or with `None` removes) the alias of `id`.
pub fn store_alias(id: &str, name: Option<&str>) -> Result<()> {
    let path = alias_file().ok_or_else(|| anyhow!("no config directory ($HOME unset)"))?;
    let mut map = load_aliases();
    match name {
        Some(n) => {
            if n.is_empty() || n.contains(char::is_whitespace) || n.contains(',') {
                bail!("alias must be one word without commas");
            }
            if let Some((other, _)) = map.iter().find(|(k, v)| v.as_str() == n && k.as_str() != id) {
                bail!("alias {n:?} is already used for {other}");
            }
            map.insert(id.to_string(), n.to_string());
        }
        None => {
            map.remove(id);
        }
    }
    std::fs::create_dir_all(path.parent().unwrap())?;
    let text: String = map.iter().map(|(k, v)| format!("{k} {v}\n")).collect();
    std::fs::write(&path, format!("# DPS-150 aliases: <usb serial> <name>\n{text}"))
        .with_context(|| format!("writing {}", path.display()))
}

// ---------------------------------------------------------------- local (USB)

struct Entry {
    info: PortInfo,
    dev: Mutex<Option<Device>>,
}

/// Devices on this machine; re-scans for plugged/unplugged devices at most once a second.
pub struct Local {
    entries: Mutex<Vec<Arc<Entry>>>,
    last_scan: Mutex<Option<Instant>>,
}

impl Default for Local {
    fn default() -> Self {
        Self::new()
    }
}

impl Local {
    pub fn new() -> Self {
        Self { entries: Mutex::new(Vec::new()), last_scan: Mutex::new(None) }
    }

    fn rescan(&self, force: bool) {
        let mut last = self.last_scan.lock().unwrap();
        if !force && last.is_some_and(|t| t.elapsed() < Duration::from_secs(1)) {
            return;
        }
        *last = Some(Instant::now());
        let found = device::discover();
        let mut entries = self.entries.lock().unwrap();
        entries.retain(|e| found.contains(&e.info));
        for info in found {
            if !entries.iter().any(|e| e.info == info) {
                entries.push(Arc::new(Entry { info, dev: Mutex::new(None) }));
            }
        }
        entries.sort_by(|a, b| a.info.serial.cmp(&b.info.serial));
    }

    fn entry(&self, id: &str) -> Result<Arc<Entry>> {
        self.rescan(false);
        self.entries
            .lock()
            .unwrap()
            .iter()
            .find(|e| e.info.serial == id)
            .cloned()
            .ok_or_else(|| anyhow!("device {id} not connected"))
    }

    /// Runs `f` on the opened device; a failing port is closed (reopened next time).
    fn with<T>(&self, id: &str, f: impl FnOnce(&mut Device) -> Result<T>) -> Result<T> {
        let e = self.entry(id)?;
        with_entry(&e, f)
    }
}

fn with_entry<T>(e: &Entry, f: impl FnOnce(&mut Device) -> Result<T>) -> Result<T> {
    let mut slot = e.dev.lock().unwrap();
    if slot.is_none() {
        *slot = Some(Device::open(e.info.clone())?);
    }
    let r = f(slot.as_mut().unwrap());
    if let Err(err) = &r
        && !err.to_string().starts_with("device error")
    {
        *slot = None; // I/O problem: reopen next time
    }
    r
}

impl Backend for Local {
    fn devices(&self) -> Result<Vec<DeviceView>> {
        self.rescan(false);
        let aliases = load_aliases();
        let entries = self.entries.lock().unwrap().clone();
        Ok(entries
            .iter()
            .map(|e| {
                let st = with_entry(e, |d| Ok((d.status()?, d.version.clone())));
                let error = st.as_ref().err().map(|x| format!("{x:#}"));
                let (status, version) = st.map_or((None, None), |(s, v)| (Some(s), v));
                DeviceView {
                    id: e.info.serial.clone(),
                    port: e.info.port.clone(),
                    alias: aliases.get(&e.info.serial).cloned(),
                    error,
                    status,
                    version,
                }
            })
            .collect())
    }

    fn set_output(&self, id: &str, on: bool) -> Result<()> {
        self.with(id, |d| d.exec(if on { "OUTP ON" } else { "OUTP OFF" }).map(drop))
            .map_err(|e| if e.to_string().contains("-203") { anyhow!("{e:#} (switching over USB is not permitted in the device settings)") } else { e })
    }

    fn set_setpoint(&self, id: &str, voltage: Option<f32>, current: Option<f32>) -> Result<()> {
        let cmd = set_cmd("", voltage, current)?;
        self.with(id, |d| d.exec(&cmd).map(drop))
    }

    fn presets(&self, id: &str) -> Result<Vec<Preset>> {
        self.with(id, |d| d.presets())
    }

    fn set_preset(&self, id: &str, n: u8, voltage: Option<f32>, current: Option<f32>) -> Result<()> {
        check_preset(n)?;
        let cmd = set_cmd(&format!("PRES{n}:"), voltage, current)?;
        self.with(id, |d| d.exec(&cmd).map(drop))
    }

    fn load_preset(&self, id: &str, n: u8) -> Result<()> {
        check_preset(n)?;
        self.with(id, |d| d.exec(&format!("PRES{n}:LOAD")).map(drop))
    }

    fn save(&self, id: &str) -> Result<()> {
        self.with(id, |d| d.exec("SYST:SAVE").map(drop))
            .map_err(|e| if e.to_string().contains("-221") { anyhow!("cannot save while the output is on") } else { e })
    }

    fn scpi(&self, id: &str, command: &str) -> Result<String> {
        self.with(id, |d| d.exec(command))
    }

    fn update_firmware(&self, id: &str, image: &[u8], log: &dyn Fn(&str)) -> Result<UpdateResult> {
        let info = firmware::check_image(image)?;
        let _busy = firmware::lock()?;
        if let Some(d) = firmware::find_drive()? {
            bail!(
                "a DPS-150 in bootloader mode is already connected ({}): update that one first (`dps150 update --drive`) or unplug it",
                d.describe()
            );
        }
        let e = self.entry(id)?;
        let old_version = with_entry(&e, |d| {
            if d.status()?.output {
                bail!("switch the output off first");
            }
            d.exec("SYST:BOOT").map_err(|err| {
                let text = err.to_string();
                if text.contains("-221") {
                    anyhow!("switch the output off first")
                } else if text.contains("-113") {
                    anyhow!(
                        "this firmware cannot switch to the bootloader yet (needs 0.2.0): power the device up with HOME held, then use `dps150 update --drive`"
                    )
                } else if text.contains("-200") {
                    anyhow!("the device's bootloader is not the known one: power it up with HOME held, then use `dps150 update --drive`")
                } else {
                    err
                }
            })?;
            Ok(d.version.clone())
        })?;
        *e.dev.lock().unwrap() = None; // close the port before the device re-enumerates
        log("device switched to the USB bootloader, waiting for its drive");
        let drive = firmware::wait_drive(Duration::from_secs(20))?;
        log(&format!("bootloader drive: {}", drive.describe()));
        firmware::write_image(&drive, image, log)?;
        if !info.open_firmware {
            log("image is not opendps150: the device will not come back as an opendps150 serial port");
            return Ok(UpdateResult { old_version, new_version: None });
        }
        log("image written, waiting for the device to restart");
        let t0 = Instant::now();
        loop {
            std::thread::sleep(Duration::from_millis(500));
            self.rescan(true);
            if let Ok(e) = self.entry(id)
                && let Ok(v) = with_entry(&e, |d| Ok(d.version.clone()))
            {
                log(&format!("device is back, firmware {}", v.as_deref().unwrap_or("?")));
                return Ok(UpdateResult { old_version, new_version: v });
            }
            if t0.elapsed() > Duration::from_secs(40) {
                let still = firmware::find_drive().ok().flatten().map_or(String::new(), |d| {
                    format!(" The bootloader drive is still there ({}): the image was not accepted.", d.describe())
                });
                bail!("the device did not come back within 40 s.{still} Unplug it and plug it in again.");
            }
        }
    }
}

// ---------------------------------------------------------------- remote (HTTP)

/// Talks to the JSON API of `dps150 web` (see `web.rs`).
pub struct Remote {
    base: String,
    agent: ureq::Agent,
}

#[derive(Serialize, Deserialize)]
pub struct SetBody {
    pub voltage: Option<f32>,
    pub current: Option<f32>,
}

#[derive(Serialize, Deserialize)]
pub struct OutputBody {
    pub on: bool,
}

#[derive(Serialize, Deserialize)]
pub struct ScpiBody {
    pub command: String,
}

#[derive(Serialize, Deserialize)]
pub struct ScpiReply {
    pub reply: String,
}

#[derive(Serialize, Deserialize)]
pub struct ErrorBody {
    pub error: String,
}

impl Remote {
    /// A firmware update takes up to a minute.
    fn long_agent() -> ureq::Agent {
        ureq::Agent::config_builder()
            .timeout_global(Some(Duration::from_secs(120)))
            .http_status_as_error(false)
            .build()
            .into()
    }

    pub fn new(url: &str) -> Self {
        let agent = ureq::Agent::config_builder()
            .timeout_global(Some(Duration::from_secs(10)))
            .http_status_as_error(false)
            .build()
            .into();
        Self { base: url.trim_end_matches('/').to_string(), agent }
    }

    fn url(&self, path: &str) -> String {
        format!("{}/api{path}", self.base)
    }

    fn check(mut r: ureq::http::Response<ureq::Body>) -> Result<ureq::http::Response<ureq::Body>> {
        if r.status().is_success() {
            return Ok(r);
        }
        let status = r.status();
        match r.body_mut().read_json::<ErrorBody>() {
            Ok(e) => bail!("{}", e.error),
            Err(_) => bail!("server answered {status}"),
        }
    }

    fn get<T: serde::de::DeserializeOwned>(&self, path: &str) -> Result<T> {
        let r = self.agent.get(&self.url(path)).call().with_context(|| format!("cannot reach {}", self.base))?;
        Ok(Self::check(r)?.body_mut().read_json()?)
    }

    fn post<B: Serialize>(&self, path: &str, body: &B) -> Result<ureq::http::Response<ureq::Body>> {
        let r = self.agent.post(&self.url(path)).send_json(body).with_context(|| format!("cannot reach {}", self.base))?;
        Self::check(r)
    }
}

fn enc(id: &str) -> String {
    id.chars().filter(|c| c.is_ascii_alphanumeric() || "-_.".contains(*c)).collect()
}

impl Backend for Remote {
    fn devices(&self) -> Result<Vec<DeviceView>> {
        self.get("/devices")
    }

    fn set_output(&self, id: &str, on: bool) -> Result<()> {
        self.post(&format!("/devices/{}/output", enc(id)), &OutputBody { on }).map(drop)
    }

    fn set_setpoint(&self, id: &str, voltage: Option<f32>, current: Option<f32>) -> Result<()> {
        self.post(&format!("/devices/{}/setpoint", enc(id)), &SetBody { voltage, current }).map(drop)
    }

    fn presets(&self, id: &str) -> Result<Vec<Preset>> {
        self.get(&format!("/devices/{}/presets", enc(id)))
    }

    fn set_preset(&self, id: &str, n: u8, voltage: Option<f32>, current: Option<f32>) -> Result<()> {
        self.post(&format!("/devices/{}/presets/{n}", enc(id)), &SetBody { voltage, current }).map(drop)
    }

    fn load_preset(&self, id: &str, n: u8) -> Result<()> {
        self.post(&format!("/devices/{}/presets/{n}/load", enc(id)), &()).map(drop)
    }

    fn save(&self, id: &str) -> Result<()> {
        self.post(&format!("/devices/{}/save", enc(id)), &()).map(drop)
    }

    fn scpi(&self, id: &str, command: &str) -> Result<String> {
        let mut r = self.post(&format!("/devices/{}/scpi", enc(id)), &ScpiBody { command: command.to_string() })?;
        Ok(r.body_mut().read_json::<ScpiReply>()?.reply)
    }

    fn update_firmware(&self, id: &str, image: &[u8], log: &dyn Fn(&str)) -> Result<UpdateResult> {
        firmware::check_image(image)?;
        log(&format!("sending the image to {}, which installs it", self.base));
        let r = Self::long_agent()
            .post(&self.url(&format!("/devices/{}/firmware", enc(id))))
            .header("Content-Type", "application/octet-stream")
            .send(image)
            .with_context(|| format!("cannot reach {}", self.base))?;
        Ok(Self::check(r)?.body_mut().read_json()?)
    }
}

// ---------------------------------------------------------------- device selection

/// Resolves a selector to device ids. A selector is a comma separated list of: `all`, an
/// alias, a serial number (or its unique suffix), a port (`/dev/ttyACM0`) or a 1-based
/// index from `dps150 list`. `None` = the only connected device.
pub fn select(devs: &[DeviceView], sel: Option<&str>) -> Result<Vec<String>> {
    let list = || devs.iter().map(|d| format!("{} ({})", d.name(), d.port)).collect::<Vec<_>>().join(", ");
    let Some(sel) = sel.map(str::trim).filter(|s| !s.is_empty()) else {
        return match devs {
            [] => bail!("no DPS-150 with the open firmware connected"),
            [d] => Ok(vec![d.id.clone()]),
            _ => bail!("{} devices connected, choose one with --device: {}", devs.len(), list()),
        };
    };
    if devs.is_empty() {
        bail!("no DPS-150 with the open firmware connected");
    }
    let mut out: Vec<String> = Vec::new();
    for part in sel.split(',').map(str::trim) {
        if part.eq_ignore_ascii_case("all") {
            out.extend(devs.iter().map(|d| d.id.clone()));
            continue;
        }
        let by_index = part.parse::<usize>().ok().filter(|&n| n >= 1 && n <= devs.len() && part.len() <= 2);
        let found: Vec<&DeviceView> = if let Some(n) = by_index {
            vec![&devs[n - 1]]
        } else {
            let exact: Vec<_> = devs
                .iter()
                .filter(|d| d.alias.as_deref() == Some(part) || d.id == part || d.port == part)
                .collect();
            if exact.is_empty() {
                devs.iter().filter(|d| part.len() >= 4 && d.id.ends_with(part)).collect()
            } else {
                exact
            }
        };
        match found.as_slice() {
            [d] => out.push(d.id.clone()),
            [] => bail!("no device matches {part:?}; connected: {}", list()),
            _ => bail!("{part:?} matches several devices; connected: {}", list()),
        }
    }
    out.dedup();
    Ok(out)
}

/// Selects exactly one device.
pub fn select_one(devs: &[DeviceView], sel: Option<&str>) -> Result<String> {
    let ids = select(devs, sel)?;
    match ids.as_slice() {
        [id] => Ok(id.clone()),
        _ => bail!("this needs exactly one device, {:?} selects {}", sel.unwrap_or(""), ids.len()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn view(id: &str, port: &str, alias: Option<&str>) -> DeviceView {
        DeviceView { id: id.into(), port: port.into(), alias: alias.map(Into::into), status: None, error: None, version: None }
    }

    #[test]
    fn selection() {
        let devs = [
            view("0195210E7478000005103704", "/dev/ttyACM0", Some("bench")),
            view("0195210E7478000005109999", "/dev/ttyACM1", None),
        ];
        assert_eq!(select(&devs, Some("bench")).unwrap(), vec![devs[0].id.clone()]);
        assert_eq!(select(&devs, Some("2")).unwrap(), vec![devs[1].id.clone()]);
        assert_eq!(select(&devs, Some("9999")).unwrap(), vec![devs[1].id.clone()]);
        assert_eq!(select(&devs, Some("/dev/ttyACM1")).unwrap(), vec![devs[1].id.clone()]);
        assert_eq!(select(&devs, Some("all")).unwrap().len(), 2);
        assert_eq!(select(&devs, Some("bench,2")).unwrap().len(), 2);
        assert!(select(&devs, None).is_err()); // ambiguous
        assert!(select(&devs, Some("nope")).is_err());
        assert!(select(&devs, Some("0195")).is_err()); // suffix only, not prefix
        assert!(select_one(&devs, Some("all")).is_err());
        assert_eq!(select(&devs[..1], None).unwrap(), vec![devs[0].id.clone()]);
    }

    #[test]
    fn commands() {
        assert_eq!(set_cmd("", Some(5.0), Some(1.0)).unwrap(), "VOLT 5.000;CURR 1.000");
        assert_eq!(set_cmd("PRES2:", None, Some(0.25)).unwrap(), "PRES2:CURR 0.250");
        assert!(set_cmd("", Some(31.0), None).is_err());
        assert!(set_cmd("", None, None).is_err());
    }
}

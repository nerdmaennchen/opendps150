//! Firmware update through the stock USB bootloader (USB drive "Msc iap", label `DPS-150`).
//!
//! The running open firmware enters the bootloader on `SYST:BOOT` (output off). The image
//! is then copied onto the drive; the bootloader programs it, detaches and starts the new
//! firmware by itself. The bootloader and the calibration sector are never touched.

use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, anyhow, bail};
use serde::{Deserialize, Serialize};

/// Start of the application area (behind the bootloader).
pub const APP: u32 = 0x0800_7800;
/// End of the application area: the last two sectors hold settings and the bootloader flag.
pub const APP_END: u32 = 0x0803_F000;
/// File name on the drive (any name works, this is the one of the releases).
pub const FILE_NAME: &str = "APP_DPS-150_OPEN.bin";
/// GitHub repository with the releases.
pub const REPO: &str = "nerdmaennchen/opendps150";

/// SCSI model string (Linux) and volume label (macOS, Windows) of the bootloader's drive.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
const DRIVE_MODEL: &str = "Msc iap";
#[cfg_attr(target_os = "linux", allow(dead_code))]
const DRIVE_LABEL: &str = "DPS-150";

/// What a firmware image looks like.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ImageInfo {
    pub size: usize,
    pub stack_pointer: u32,
    pub reset_vector: u32,
    /// Contains the open firmware's identification (it comes back as a serial port with
    /// the same serial number); `false` for e.g. the FNIRSI or Joy-it firmware.
    pub open_firmware: bool,
}

/// Checks an app image like `tools/check_image.py`: fits the app area, initial stack
/// pointer in RAM, reset vector a Thumb address inside the image.
pub fn check_image(img: &[u8]) -> Result<ImageInfo> {
    if img.len() < 8 {
        bail!("image too small ({} bytes)", img.len());
    }
    if img.len() > (APP_END - APP) as usize {
        bail!("image too large: {} bytes, the app area holds {}", img.len(), APP_END - APP);
    }
    let word = |o: usize| u32::from_le_bytes(img[o..o + 4].try_into().unwrap());
    let (sp, reset) = (word(0), word(4));
    if sp & 0x2FFF_8000 != 0x2000_0000 {
        bail!("not a DPS-150 app image: initial stack pointer {sp:#010x} is not in RAM");
    }
    let target = reset & !1;
    if reset & 1 == 0 || !(APP..APP + img.len() as u32).contains(&target) {
        bail!("not a DPS-150 app image: reset vector {reset:#010x} is not inside the image at {APP:#010x}");
    }
    let open_firmware = img.windows(19).any(|w| w == b"opendps150,DPS-150,");
    Ok(ImageInfo { size: img.len(), stack_pointer: sp, reset_vector: reset, open_firmware })
}

// ---------------------------------------------------------------- releases

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Release {
    pub tag: String,
    pub url: String,
    pub size: u64,
}

fn agent() -> ureq::Agent {
    ureq::Agent::config_builder().timeout_global(Some(Duration::from_secs(60))).build().into()
}

/// The latest release of the open firmware on GitHub.
pub fn latest_release() -> Result<Release> {
    let api = format!("https://api.github.com/repos/{REPO}/releases/latest");
    let v: serde_json::Value = agent()
        .get(&api)
        .header("User-Agent", "dps150")
        .header("Accept", "application/vnd.github+json")
        .call()
        .context("cannot reach GitHub")?
        .body_mut()
        .read_json()?;
    let tag = v["tag_name"].as_str().ok_or_else(|| anyhow!("no tag in the GitHub reply"))?.to_string();
    let asset = v["assets"]
        .as_array()
        .and_then(|a| a.iter().find(|x| x["name"] == FILE_NAME))
        .ok_or_else(|| anyhow!("release {tag} has no {FILE_NAME}"))?;
    Ok(Release {
        tag,
        url: asset["browser_download_url"].as_str().unwrap_or_default().to_string(),
        size: asset["size"].as_u64().unwrap_or(0),
    })
}

/// Downloads and checks a release image.
pub fn download(r: &Release) -> Result<Vec<u8>> {
    let img = agent()
        .get(&r.url)
        .header("User-Agent", "dps150")
        .call()
        .with_context(|| format!("downloading {}", r.url))?
        .body_mut()
        .with_config()
        .limit(1 << 20)
        .read_to_vec()?;
    check_image(&img).with_context(|| format!("release {}", r.tag))?;
    Ok(img)
}

// ---------------------------------------------------------------- bootloader drive

/// The bootloader's USB drive.
#[derive(Clone, Debug)]
pub struct Drive {
    /// Mount point, if mounted
    pub mount: Option<PathBuf>,
    /// Block device (Linux), used to mount and unmount it
    pub block: Option<PathBuf>,
}

impl Drive {
    pub fn at(path: &Path) -> Self {
        Self { mount: Some(path.to_path_buf()), block: None }
    }

    pub fn describe(&self) -> String {
        match (&self.block, &self.mount) {
            (Some(b), Some(m)) => format!("{} at {}", b.display(), m.display()),
            (Some(b), None) => b.display().to_string(),
            (None, Some(m)) => m.display().to_string(),
            (None, None) => "?".into(),
        }
    }
}

/// Finds a connected bootloader drive. More than one is an error (which device is which
/// cannot be told apart).
pub fn find_drive() -> Result<Option<Drive>> {
    let found = find_drives();
    match found.len() {
        0 => Ok(None),
        1 => Ok(found.into_iter().next()),
        n => bail!("{n} DPS-150 drives in bootloader mode connected: update one at a time"),
    }
}

#[cfg(target_os = "linux")]
fn find_drives() -> Vec<Drive> {
    let mut out = Vec::new();
    let Ok(dir) = std::fs::read_dir("/sys/block") else { return out };
    for e in dir.flatten() {
        let name = e.file_name().to_string_lossy().to_string();
        let model = std::fs::read_to_string(e.path().join("device/model")).unwrap_or_default();
        if model.trim() != DRIVE_MODEL {
            continue;
        }
        // file system on the whole disk (as seen so far) or on its first partition
        let part = std::fs::read_dir(e.path())
            .into_iter()
            .flatten()
            .flatten()
            .map(|p| p.file_name().to_string_lossy().to_string())
            .filter(|p| p.starts_with(&name) && p != &name)
            .min();
        let block = PathBuf::from(format!("/dev/{}", part.unwrap_or(name)));
        let mount = mount_point(&block);
        out.push(Drive { mount, block: Some(block) });
    }
    out
}

/// Mount point of a block device from /proc/mounts.
#[cfg(target_os = "linux")]
fn mount_point(block: &Path) -> Option<PathBuf> {
    let mounts = std::fs::read_to_string("/proc/mounts").ok()?;
    let dev = block.to_string_lossy();
    mounts.lines().find_map(|l| {
        let mut f = l.split(' ');
        (f.next()? == dev).then(|| PathBuf::from(f.next().unwrap_or("").replace("\\040", " ")))
    })
}

#[cfg(target_os = "macos")]
fn find_drives() -> Vec<Drive> {
    let p = PathBuf::from("/Volumes").join(DRIVE_LABEL);
    if p.is_dir() { vec![Drive::at(&p)] } else { Vec::new() }
}

#[cfg(windows)]
fn find_drives() -> Vec<Drive> {
    let mut out = Vec::new();
    for l in b'D'..=b'Z' {
        let root = format!("{}:\\", l as char);
        if !Path::new(&root).exists() {
            continue;
        }
        let vol = std::process::Command::new("cmd").args(["/C", "vol", &root[..2]]).output();
        if vol.is_ok_and(|o| String::from_utf8_lossy(&o.stdout).contains(DRIVE_LABEL)) {
            out.push(Drive::at(Path::new(&root)));
        }
    }
    out
}

#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
fn find_drives() -> Vec<Drive> {
    Vec::new()
}

/// Waits until a bootloader drive shows up.
pub fn wait_drive(timeout: Duration) -> Result<Drive> {
    let t0 = Instant::now();
    loop {
        if let Some(d) = find_drive()? {
            // give the OS a moment to read the file system (and to auto-mount it)
            std::thread::sleep(Duration::from_millis(1500));
            return Ok(find_drive()?.unwrap_or(d));
        }
        if t0.elapsed() > timeout {
            bail!("the bootloader drive did not show up within {} s", timeout.as_secs());
        }
        std::thread::sleep(Duration::from_millis(250));
    }
}

/// Mounts the drive if needed (Linux: udisksctl), returns the mount point.
fn mount(d: &Drive) -> Result<PathBuf> {
    if let Some(m) = &d.mount {
        return Ok(m.clone());
    }
    let Some(block) = &d.block else { bail!("drive has neither a mount point nor a block device") };
    let out = std::process::Command::new("udisksctl")
        .args(["mount", "--no-user-interaction", "-b"])
        .arg(block)
        .output()
        .map_err(|e| anyhow!("cannot run udisksctl ({e}): mount {} yourself and use --drive <mount point>", block.display()))?;
    #[cfg(target_os = "linux")]
    if let Some(m) = mount_point(block) {
        return Ok(m);
    }
    bail!(
        "mounting {} failed: {} (mount it yourself and use --drive <mount point>)",
        block.display(),
        String::from_utf8_lossy(&out.stderr).trim()
    )
}

/// Copies the image onto the drive and flushes it. The bootloader programs it, detaches
/// and starts it; errors after the data is written (the drive vanishing during the flush
/// or unmount) are reported through `log` only.
pub fn write_image(d: &Drive, img: &[u8], log: &dyn Fn(&str)) -> Result<()> {
    use std::io::Write;
    check_image(img)?;
    let dir = mount(d)?;
    let path = dir.join(FILE_NAME);
    log(&format!("writing {} bytes to {}", img.len(), path.display()));
    let mut f = std::fs::File::create(&path).with_context(|| format!("creating {}", path.display()))?;
    f.write_all(img).with_context(|| format!("writing {}", path.display()))?;
    if let Err(e) = f.sync_all() {
        log(&format!("flush: {e} (the drive may already be gone)"));
    }
    drop(f);
    #[cfg(unix)]
    let _ = std::process::Command::new("sync").status();
    if let Some(block) = &d.block {
        // the drive usually detaches by itself once the image is programmed
        let _ = std::process::Command::new("udisksctl")
            .args(["unmount", "--no-user-interaction", "-b"])
            .arg(block)
            .output();
    }
    Ok(())
}

/// Only one update at a time: two drives at once cannot be told apart.
static UPDATING: Mutex<()> = Mutex::new(());

pub fn lock() -> Result<std::sync::MutexGuard<'static, ()>> {
    UPDATING.try_lock().map_err(|_| anyhow!("another firmware update is running"))
}

/// Result of an update.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct UpdateResult {
    /// Version before the update (from `*IDN?`)
    pub old_version: Option<String>,
    /// Version after the update; `None` for a firmware other than opendps150
    pub new_version: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn image(sp: u32, reset: u32, len: usize) -> Vec<u8> {
        let mut v = vec![0u8; len];
        v[0..4].copy_from_slice(&sp.to_le_bytes());
        v[4..8].copy_from_slice(&reset.to_le_bytes());
        v
    }

    #[test]
    fn image_checks() {
        let ok = image(0x2000_7FF0, 0x0800_7971, 4096);
        let info = check_image(&ok).unwrap();
        assert!(!info.open_firmware);
        let mut open = ok.clone();
        open[100..119].copy_from_slice(b"opendps150,DPS-150,");
        assert!(check_image(&open).unwrap().open_firmware);
        assert!(check_image(&image(0x2001_0000, 0x0800_7971, 4096)).is_err()); // SP outside RAM check
        assert!(check_image(&image(0x2000_7FF0, 0x0800_7970, 4096)).is_err()); // not Thumb
        assert!(check_image(&image(0x2000_7FF0, 0x0800_0101, 4096)).is_err()); // in the bootloader
        assert!(check_image(&image(0x2000_7FF0, 0x0800_9001, 4096)).is_err()); // past the image
        assert!(check_image(&image(0x2000_7FF0, 0x0800_7971, (APP_END - APP) as usize + 1)).is_err());
        assert!(check_image(&[0; 4]).is_err());
    }
}

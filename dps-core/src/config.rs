//! Our own persistent record (flash sector 0x0803F000): calibration and settings.
//!
//! Layout, little endian: "DPSC", u16 version, u16 payload length, payload, u32 CRC-32
//! (zlib) over everything before it. Never touches the stock page at 0x0803F800.

use crate::calib::{Calibration, Linear, Segmented, VIN_LEVELS, VoltCal};
use crate::setpoint::{N_PRESETS, Setpoints};
use crate::stock::Limits;

pub const MAGIC: &[u8; 4] = b"DPSC";
/// 2: presets appended, 3: voltage calibrations per input level appended,
/// 4: protection limits and backlight brightness appended,
/// 5: auto-off time appended
/// (older records are still read, without the newer parts)
pub const VERSION: u16 = 5;
/// v1: 4 segmented (8 f32) + 4 single (2 f32) calibrations + v_mv, i_ma, pd_v, flags (u32 each)
const PAYLOAD_LEN_V1: usize = 4 * 8 * 4 + 4 * 2 * 4 + 4 * 4;
/// v2: v1 + `N_PRESETS` x (v_mv, i_ma)
const PAYLOAD_LEN_V2: usize = PAYLOAD_LEN_V1 + N_PRESETS * 2 * 4;
/// v3: v2 + per `VIN_LEVELS` entry: u32 present flag + 6 segments (k, d)
const PAYLOAD_LEN_V3: usize = PAYLOAD_LEN_V2 + VIN_LEVELS.len() * (4 + 6 * 2 * 4);
/// v4: v3 + u32 limits present flag + 5 f32 limits + u32 brightness
const PAYLOAD_LEN_V4: usize = PAYLOAD_LEN_V3 + 4 + 5 * 4 + 4;
/// v5: v4 + u32 auto-off minutes
pub const PAYLOAD_LEN: usize = PAYLOAD_LEN_V4 + 4;
pub const RECORD_LEN: usize = 8 + PAYLOAD_LEN + 4;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Config {
    pub calibration: Calibration,
    pub setpoint: Setpoints,
    /// requested USB-PD input voltage (9/12/15/20)
    pub pd_volts: u32,
    /// options (output switching permissions, UI, sound)
    pub flags: u32,
    /// `None` in version 1 records
    pub presets: Option<[Setpoints; N_PRESETS]>,
    /// voltage calibration per input level (`VIN_LEVELS`); all `None` before version 3
    pub vin_cal: [Option<VoltCal>; 4],
    /// protection limits set by the user (`None`: the stock page's limits)
    pub limits: Option<Limits>,
    /// backlight 1..=14 (0: default; older records)
    pub brightness: u8,
    /// display sleep after this many minutes with the output off (0 = never);
    /// `AUTO_OFF_DEFAULT_MIN` in records before version 5
    pub auto_off_min: u16,
}

/// Auto-off time of records without one (and of a fresh device).
pub const AUTO_OFF_DEFAULT_MIN: u16 = 5;

/// Who may switch the output. The RUN key can always switch it off (local emergency off).
/// Stored inverted in `Config::flags` so that 0 (older records) means "everything allowed".
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OutputPolicy {
    pub key_on: bool,
    pub usb_on: bool,
    pub usb_off: bool,
}

const DENY_KEY_ON: u32 = 1 << 0;
const DENY_USB_ON: u32 = 1 << 1;
const DENY_USB_OFF: u32 = 1 << 2;

impl Default for OutputPolicy {
    fn default() -> Self {
        Self { key_on: true, usb_on: true, usb_off: true }
    }
}

impl OutputPolicy {
    pub fn from_flags(flags: u32) -> Self {
        Self {
            key_on: flags & DENY_KEY_ON == 0,
            usb_on: flags & DENY_USB_ON == 0,
            usb_off: flags & DENY_USB_OFF == 0,
        }
    }

    /// `flags` with the policy bits replaced.
    pub fn to_flags(self, flags: u32) -> u32 {
        let mut f = flags & !(DENY_KEY_ON | DENY_USB_ON | DENY_USB_OFF);
        if !self.key_on {
            f |= DENY_KEY_ON;
        }
        if !self.usb_on {
            f |= DENY_USB_ON;
        }
        if !self.usb_off {
            f |= DENY_USB_OFF;
        }
        f
    }
}

/// Selected user interface (0 = classic, 1.. = dashboard themes) in flags bits 8..11.
pub fn ui_from_flags(flags: u32) -> u8 {
    ((flags >> 8) & 0xF) as u8
}

pub fn ui_to_flags(flags: u32, ui: u8) -> u32 {
    (flags & !(0xF << 8)) | ((ui as u32 & 0xF) << 8)
}

/// Selectable buzzer volumes (100 = 50 % duty; 50 is already loud).
pub const VOLUME_STEPS: [u8; 10] = [0, 2, 5, 10, 15, 20, 30, 50, 70, 100];

/// Buzzer settings. Volumes 0..=100 (0 = silent): `volume` for jingles and notices,
/// `click` for key clicks, `alarm` for protection trips (one of `VOLUME_STEPS`), and the
/// alarm tone `alarm_tone`.
///
/// Flags: bit 3 = volume/click stored (bits 12..18 / 20..26), bit 27 = alarm stored
/// (tone in bits 4..7, volume as `VOLUME_STEPS` index in bits 28..31). Older records get
/// the defaults.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Sound {
    pub volume: u8,
    pub click: u8,
    pub alarm: u8,
    pub alarm_tone: u8,
}

const SOUND_STORED: u32 = 1 << 3;

/// Flags bit 19: no "USB ground" notice when the output is switched on with a PC connected
/// (set = off, so older records keep the notice).
pub const NO_USB_GROUND_NOTICE: u32 = 1 << 19;
const ALARM_STORED: u32 = 1 << 27;

impl Default for Sound {
    fn default() -> Self {
        Self { volume: 20, click: 5, alarm: 30, alarm_tone: 0 }
    }
}

/// Index of the `VOLUME_STEPS` entry closest to `v`.
pub fn volume_index(v: u8) -> usize {
    (0..VOLUME_STEPS.len()).min_by_key(|&k| (VOLUME_STEPS[k] as i32 - v as i32).abs()).unwrap_or(0)
}

impl Sound {
    pub fn from_flags(flags: u32) -> Self {
        let d = Self::default();
        let (volume, click) = if flags & SOUND_STORED == 0 {
            (d.volume, d.click)
        } else {
            ((((flags >> 12) & 0x7F) as u8).min(100), (((flags >> 20) & 0x7F) as u8).min(100))
        };
        let (alarm, alarm_tone) = if flags & ALARM_STORED == 0 {
            (d.alarm, d.alarm_tone)
        } else {
            let k = ((flags >> 28) as usize).min(VOLUME_STEPS.len() - 1);
            (VOLUME_STEPS[k], ((flags >> 4) & 0xF) as u8)
        };
        Self { volume, click, alarm, alarm_tone }
    }

    pub fn to_flags(self, flags: u32) -> u32 {
        (flags & !(0x7F << 12) & !(0x7F << 20) & !(0xF << 4) & !(0xF << 28))
            | SOUND_STORED
            | ALARM_STORED
            | ((self.volume.min(100) as u32) << 12)
            | ((self.click.min(100) as u32) << 20)
            | ((self.alarm_tone as u32 & 0xF) << 4)
            | ((volume_index(self.alarm) as u32) << 28)
    }
}

/// Setpoint journal behind the record: every change of U/I is appended as an 8-byte entry
/// into the erased rest of the sector (programming only, no erase, so it works with the
/// output on). The last valid entry overrides the record's setpoint; a full record save
/// erases the sector and so empties the journal.
pub const JOURNAL_OFFSET: usize = 0x400;
pub const JOURNAL_END: usize = 0x800;
pub const JOURNAL_ENTRY: usize = 8;
const JOURNAL_TAG: u16 = 0x5053; // "SP"
const _: () = assert!(RECORD_LEN <= JOURNAL_OFFSET);

/// Entry: u16 mV, u16 mA, u16 tag, u16 check = !(mV ^ mA ^ tag).
pub fn journal_entry(sp: Setpoints) -> [u8; JOURNAL_ENTRY] {
    let v = sp.v_mv.min(u16::MAX as u32) as u16;
    let i = sp.i_ma.min(u16::MAX as u32) as u16;
    let mut e = [0u8; JOURNAL_ENTRY];
    e[0..2].copy_from_slice(&v.to_le_bytes());
    e[2..4].copy_from_slice(&i.to_le_bytes());
    e[4..6].copy_from_slice(&JOURNAL_TAG.to_le_bytes());
    e[6..8].copy_from_slice(&(!(v ^ i ^ JOURNAL_TAG)).to_le_bytes());
    e
}

/// Scans the journal area (sector bytes `JOURNAL_OFFSET..JOURNAL_END`): the last valid
/// setpoint and the sector offset of the first free (erased) slot, `None` when full.
/// Broken entries (interrupted write) are skipped.
pub fn journal_scan(area: &[u8]) -> (Option<Setpoints>, Option<usize>) {
    let mut last = None;
    for (n, e) in area.chunks_exact(JOURNAL_ENTRY).enumerate() {
        if e.iter().all(|&b| b == 0xFF) {
            return (last, Some(JOURNAL_OFFSET + n * JOURNAL_ENTRY));
        }
        let h = |k: usize| u16::from_le_bytes([e[k], e[k + 1]]);
        let (v, i, tag, chk) = (h(0), h(2), h(4), h(6));
        if tag == JOURNAL_TAG && chk == !(v ^ i ^ tag) {
            last = Some(Setpoints { v_mv: v as u32, i_ma: i as u32 });
        }
    }
    (last, None)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LoadError {
    /// erased flash or something else than our record
    NoRecord,
    BadVersion(u16),
    BadCrc,
}

pub fn crc32(data: &[u8]) -> u32 {
    let mut c = !0u32;
    for &b in data {
        c ^= b as u32;
        for _ in 0..8 {
            c = (c >> 1) ^ (0xEDB8_8320 & 0u32.wrapping_sub(c & 1));
        }
    }
    !c
}

struct W<'a> {
    buf: &'a mut [u8],
    pos: usize,
}

impl W<'_> {
    fn u32(&mut self, v: u32) {
        self.buf[self.pos..self.pos + 4].copy_from_slice(&v.to_le_bytes());
        self.pos += 4;
    }
    fn f32(&mut self, v: f32) {
        self.u32(v.to_bits());
    }
    fn lin(&mut self, l: &Linear) {
        self.f32(l.k);
        self.f32(l.d);
    }
    fn seg(&mut self, s: &Segmented) {
        for l in &s.seg {
            self.lin(l);
        }
        self.f32(s.t1);
        self.f32(s.t2);
    }
}

struct R<'a> {
    buf: &'a [u8],
    pos: usize,
}

impl R<'_> {
    fn u32(&mut self) -> u32 {
        let v = u32::from_le_bytes([self.buf[self.pos], self.buf[self.pos + 1], self.buf[self.pos + 2], self.buf[self.pos + 3]]);
        self.pos += 4;
        v
    }
    fn f32(&mut self) -> f32 {
        f32::from_bits(self.u32())
    }
    fn lin(&mut self) -> Linear {
        Linear { k: self.f32(), d: self.f32() }
    }
    fn seg(&mut self) -> Segmented {
        let seg = [self.lin(), self.lin(), self.lin()];
        Segmented { seg, t1: self.f32(), t2: self.f32() }
    }
}

impl Config {
    pub fn to_bytes(&self) -> [u8; RECORD_LEN] {
        let mut out = [0u8; RECORD_LEN];
        out[0..4].copy_from_slice(MAGIC);
        out[4..6].copy_from_slice(&VERSION.to_le_bytes());
        out[6..8].copy_from_slice(&(PAYLOAD_LEN as u16).to_le_bytes());
        let c = &self.calibration;
        let mut w = W { buf: &mut out, pos: 8 };
        w.seg(&c.v_meas);
        w.seg(&c.v_set);
        w.seg(&c.i_meas);
        w.seg(&c.i_set);
        w.lin(&c.v_meas_single);
        w.lin(&c.i_meas_single);
        w.lin(&c.v_set_single);
        w.lin(&c.i_set_single);
        w.u32(self.setpoint.v_mv);
        w.u32(self.setpoint.i_ma);
        w.u32(self.pd_volts);
        w.u32(self.flags);
        for p in self.presets.unwrap_or([Setpoints { v_mv: 0, i_ma: 0 }; N_PRESETS]) {
            w.u32(p.v_mv);
            w.u32(p.i_ma);
        }
        for vc in &self.vin_cal {
            w.u32(vc.is_some() as u32);
            let vc = vc.unwrap_or(VoltCal { v_set: [Linear { k: 0.0, d: 0.0 }; 3], v_meas: [Linear { k: 0.0, d: 0.0 }; 3] });
            for l in vc.v_set.iter().chain(&vc.v_meas) {
                w.lin(l);
            }
        }
        w.u32(self.limits.is_some() as u32);
        let l = self.limits.unwrap_or(Limits { ovp_v: 0.0, ocp_a: 0.0, opp_w: 0.0, otp_c: 0.0, lvp_v: 0.0 });
        for v in [l.ovp_v, l.ocp_a, l.opp_w, l.otp_c, l.lvp_v] {
            w.f32(v);
        }
        w.u32(self.brightness as u32);
        w.u32(self.auto_off_min as u32);
        let end = 8 + PAYLOAD_LEN;
        let crc = crc32(&out[..end]);
        out[end..end + 4].copy_from_slice(&crc.to_le_bytes());
        out
    }

    pub fn from_bytes(b: &[u8]) -> Result<Self, LoadError> {
        if b.len() < 8 || &b[0..4] != MAGIC {
            return Err(LoadError::NoRecord);
        }
        let version = u16::from_le_bytes([b[4], b[5]]);
        let len = match version {
            1 => PAYLOAD_LEN_V1,
            2 => PAYLOAD_LEN_V2,
            3 => PAYLOAD_LEN_V3,
            4 => PAYLOAD_LEN_V4,
            VERSION => PAYLOAD_LEN,
            _ => return Err(LoadError::BadVersion(version)),
        };
        if u16::from_le_bytes([b[6], b[7]]) as usize != len {
            return Err(LoadError::BadVersion(version));
        }
        let end = 8 + len;
        if b.len() < end + 4 {
            return Err(LoadError::NoRecord);
        }
        let crc = u32::from_le_bytes([b[end], b[end + 1], b[end + 2], b[end + 3]]);
        if crc != crc32(&b[..end]) {
            return Err(LoadError::BadCrc);
        }
        let mut r = R { buf: b, pos: 8 };
        let calibration = Calibration {
            v_meas: r.seg(),
            v_set: r.seg(),
            i_meas: r.seg(),
            i_set: r.seg(),
            v_meas_single: r.lin(),
            i_meas_single: r.lin(),
            v_set_single: r.lin(),
            i_set_single: r.lin(),
        };
        let setpoint = Setpoints { v_mv: r.u32(), i_ma: r.u32() };
        let (pd_volts, flags) = (r.u32(), r.u32());
        let presets = (version >= 2).then(|| {
            let mut p = [Setpoints { v_mv: 0, i_ma: 0 }; N_PRESETS];
            for x in p.iter_mut() {
                *x = Setpoints { v_mv: r.u32(), i_ma: r.u32() }.clamped();
            }
            p
        });
        let mut vin_cal = [None; 4];
        if version >= 3 {
            for slot in vin_cal.iter_mut() {
                let present = r.u32() != 0;
                let v_set = [r.lin(), r.lin(), r.lin()];
                let v_meas = [r.lin(), r.lin(), r.lin()];
                let ok = v_set.iter().chain(&v_meas).all(|l| l.k.is_finite() && l.d.is_finite());
                if present && ok {
                    *slot = Some(VoltCal { v_set, v_meas });
                }
            }
        }
        let (mut limits, mut brightness) = (None, 0);
        if version >= 4 {
            let present = r.u32() != 0;
            let v = [r.f32(), r.f32(), r.f32(), r.f32(), r.f32()];
            if present && v.iter().all(|x| x.is_finite() && *x >= 0.0) {
                limits = Some(Limits { ovp_v: v[0], ocp_a: v[1], opp_w: v[2], otp_c: v[3], lvp_v: v[4] });
            }
            brightness = r.u32().min(14) as u8;
        }
        let auto_off_min = if version >= 5 { r.u32().min(u16::MAX as u32) as u16 } else { AUTO_OFF_DEFAULT_MIN };
        Ok(Self { calibration, setpoint, pd_volts, flags, presets, vin_cal, limits, brightness, auto_off_min })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::stock::StockSettings;

    const PAGE: &[u8] = include_bytes!("../testdata/stock_settings_page.bin");

    fn sample() -> Config {
        let s = StockSettings::parse(PAGE).unwrap();
        let mut calibration = s.calibration;
        calibration.v_set.seg[0] = Linear { k: 555.727, d: -31.37 };
        let mut presets = [Setpoints { v_mv: 5000, i_ma: 1000 }; N_PRESETS];
        let mut vin_cal = [None; 4];
        let mut vc = calibration.volt();
        vc.v_meas[1].d = -0.012;
        vin_cal[3] = Some(vc);
        presets[5] = Setpoints { v_mv: 30000, i_ma: 5100 };
        Config { calibration, setpoint: Setpoints { v_mv: 3300, i_ma: 250 }, pd_volts: 15, flags: 0, presets: Some(presets), vin_cal,
            limits: Some(Limits { ovp_v: 12.5, ocp_a: 2.0, opp_w: 60.0, otp_c: 70.0, lvp_v: 6.0 }), brightness: 9, auto_off_min: 15 }
    }

    /// The current record cut down to an older version (header and CRC fixed up).
    fn older(c: &Config, version: u16, len: usize) -> [u8; RECORD_LEN] {
        let mut b = [0u8; RECORD_LEN];
        b[..8 + len].copy_from_slice(&c.to_bytes()[..8 + len]);
        b[4..6].copy_from_slice(&version.to_le_bytes());
        b[6..8].copy_from_slice(&(len as u16).to_le_bytes());
        let crc = crc32(&b[..8 + len]);
        b[8 + len..12 + len].copy_from_slice(&crc.to_le_bytes());
        b
    }

    #[test]
    fn reads_older_versions() {
        let c = sample();
        assert_eq!(
            Config::from_bytes(&older(&c, 1, PAYLOAD_LEN_V1)),
            Ok(Config { presets: None, vin_cal: [None; 4], limits: None, brightness: 0, auto_off_min: AUTO_OFF_DEFAULT_MIN, ..c })
        );
        let v4 = Config { auto_off_min: AUTO_OFF_DEFAULT_MIN, ..c };
        let v3 = Config { limits: None, brightness: 0, ..v4 };
        assert_eq!(Config::from_bytes(&older(&c, 2, PAYLOAD_LEN_V2)), Ok(Config { vin_cal: [None; 4], ..v3 }));
        assert_eq!(Config::from_bytes(&older(&c, 3, PAYLOAD_LEN_V3)), Ok(v3));
        assert_eq!(Config::from_bytes(&older(&c, 4, PAYLOAD_LEN_V4)), Ok(v4));
    }

    #[test]
    fn roundtrip() {
        let c = sample();
        assert_eq!(Config::from_bytes(&c.to_bytes()), Ok(c));
    }

    #[test]
    fn rejects_damage() {
        let mut b = sample().to_bytes();
        b[20] ^= 1;
        assert_eq!(Config::from_bytes(&b), Err(LoadError::BadCrc));
        assert_eq!(Config::from_bytes(&[0xFF; RECORD_LEN]), Err(LoadError::NoRecord));
        let mut b = sample().to_bytes();
        b[4] = 9;
        assert_eq!(Config::from_bytes(&b), Err(LoadError::BadVersion(9)));
    }

    #[test]
    fn output_policy_flags() {
        assert_eq!(OutputPolicy::from_flags(0), OutputPolicy::default());
        let p = OutputPolicy { key_on: false, usb_on: true, usb_off: false };
        let f = p.to_flags(0x100);
        assert_eq!(f & 0x100, 0x100); // other bits kept
        assert_eq!(OutputPolicy::from_flags(f), p);
    }

    #[test]
    fn ui_flags() {
        let f = OutputPolicy { key_on: false, usb_on: true, usb_off: true }.to_flags(0);
        let f = ui_to_flags(f, 3);
        assert_eq!(ui_from_flags(f), 3);
        assert!(!OutputPolicy::from_flags(f).key_on);
        assert_eq!(ui_from_flags(0), 0);
    }

    #[test]
    fn sound_flags() {
        assert_eq!(Sound::from_flags(0), Sound::default());
        // a record from before the alarm settings: volumes kept, alarm defaults
        let old = (1 << 3) | (30 << 12) | (10 << 20);
        assert_eq!(Sound::from_flags(old), Sound { volume: 30, click: 10, ..Sound::default() });
        assert_eq!(volume_index(31), 6);
        let s = Sound { volume: 0, click: 100, alarm: 70, alarm_tone: 3 };
        let f = s.to_flags(ui_to_flags(OutputPolicy { key_on: false, usb_on: true, usb_off: false }.to_flags(0), 2));
        assert_eq!(Sound::from_flags(f), s);
        assert_eq!(ui_from_flags(f), 2);
        assert_eq!(OutputPolicy::from_flags(f), OutputPolicy { key_on: false, usb_on: true, usb_off: false });
    }

    #[test]
    fn journal() {
        let mut area = [0xFFu8; JOURNAL_END - JOURNAL_OFFSET];
        assert_eq!(journal_scan(&area), (None, Some(JOURNAL_OFFSET)));
        let a = Setpoints { v_mv: 12345, i_ma: 1500 };
        let b = Setpoints { v_mv: 30000, i_ma: 5100 };
        area[..8].copy_from_slice(&journal_entry(a));
        area[8..16].copy_from_slice(&journal_entry(b));
        assert_eq!(journal_scan(&area), (Some(b), Some(JOURNAL_OFFSET + 16)));
        // an interrupted write is skipped, the slot after it is used next
        area[16..20].copy_from_slice(&journal_entry(a)[..4]);
        assert_eq!(journal_scan(&area), (Some(b), Some(JOURNAL_OFFSET + 24)));
        // full
        for e in area.chunks_exact_mut(JOURNAL_ENTRY) {
            e.copy_from_slice(&journal_entry(a));
        }
        assert_eq!(journal_scan(&area), (Some(a), None));
    }

    #[test]
    fn crc_matches_zlib() {
        assert_eq!(crc32(b"123456789"), 0xCBF4_3926);
    }
}

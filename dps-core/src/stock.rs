//! The stock firmware's settings page at `0x0803FC00` (written by FUN_0800b128).
//!
//! Layout (verified against the stock firmware's RAM structures, 53/53 values):
//! - `u16` header; its low byte is the bootloader's "start app" flag (must be 0x00)
//! - 53 `f32` values packed as little-endian halfword pairs from byte offset 2
//! - three packed `u16` with UI settings (not decoded yet)

use crate::calib::{Calibration, Linear, Segmented};

/// Flash address of the page.
pub const PAGE_ADDR: u32 = 0x0803_FC00;
/// Bytes written by the stock firmware.
pub const PAGE_LEN: usize = 400;
const N_FLOATS: usize = 53;

/// Protection limits as configured in the stock menu.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Limits {
    pub ovp_v: f32,
    pub ocp_a: f32,
    pub opp_w: f32,
    pub otp_c: f32,
    pub lvp_v: f32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Preset {
    pub v: f32,
    pub i: f32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct StockSettings {
    /// Low byte of the header: 0 = boot the app, anything else = stay in the bootloader.
    pub boot_flag: u8,
    pub limits: Limits,
    pub v_set: f32,
    pub i_set: f32,
    pub calibration: Calibration,
    pub presets: [Preset; 6],
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ParseError {
    TooShort,
    /// A value is NaN/inf or outside a plausible range (e.g. erased flash).
    Implausible { index: usize },
}

fn float(page: &[u8], index: usize) -> f32 {
    let o = 2 + 4 * index;
    f32::from_le_bytes([page[o], page[o + 1], page[o + 2], page[o + 3]])
}

impl StockSettings {
    pub fn parse(page: &[u8]) -> Result<Self, ParseError> {
        if page.len() < 2 + 4 * N_FLOATS {
            return Err(ParseError::TooShort);
        }
        let mut v = [0f32; N_FLOATS];
        for (i, x) in v.iter_mut().enumerate() {
            *x = float(page, i);
            if !x.is_finite() || x.abs() > 1.0e5 {
                return Err(ParseError::Implausible { index: i });
            }
        }
        let lin = |i: usize| Linear { k: v[i], d: v[i + 1] };
        // calibration struct offsets in stock RAM (0x200043F0 + off) -> index in the page:
        //   +0x0c..+0x20 -> 7..14, +0x24..+0x50 -> 15..26, +0x6c..+0x98 -> 27..38
        // segment thresholds (+0x58/+0x60, +0xa0/+0xa8) are not in the page: they are
        // constants of the stock firmware (5 V / 15 V and 2 A / 3 A).
        let calibration = Calibration {
            i_meas_single: lin(7),  // +0x0c/+0x10
            v_meas_single: lin(9),  // +0x04/+0x08
            i_set_single: lin(11),  // +0x1c/+0x20
            v_set_single: lin(13),  // +0x14/+0x18
            v_meas: Segmented { seg: [lin(15), lin(17), lin(19)], t1: 5.0, t2: 15.0 },
            v_set: Segmented { seg: [lin(21), lin(23), lin(25)], t1: 5.0, t2: 15.0 },
            i_meas: Segmented { seg: [lin(27), lin(29), lin(31)], t1: 2.0, t2: 3.0 },
            i_set: Segmented { seg: [lin(33), lin(35), lin(37)], t1: 2.0, t2: 3.0 },
        };
        let mut presets = [Preset { v: 0.0, i: 0.0 }; 6];
        for (n, p) in presets.iter_mut().enumerate() {
            *p = Preset { v: v[41 + 2 * n], i: v[42 + 2 * n] };
        }
        let s = Self {
            boot_flag: page[0],
            limits: Limits { ovp_v: v[0], ocp_a: v[1], opp_w: v[2], otp_c: v[3], lvp_v: v[4] },
            v_set: v[5],
            i_set: v[6],
            calibration,
            presets,
        };
        // sanity: slopes must be in the ballpark of the stock values
        let c = &s.calibration;
        for (i, k, lo, hi) in [
            (15, c.v_meas.seg[0].k, 5.0, 20.0),
            (21, c.v_set.seg[0].k, 300.0, 900.0),
            (27, c.i_meas.seg[0].k, 1.0, 3.0),
            (33, c.i_set.seg[0].k, 2000.0, 5000.0),
        ] {
            if !(lo..=hi).contains(&k) {
                return Err(ParseError::Implausible { index: i });
            }
        }
        Ok(s)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // RAM copy of this device's page (header differs: RAM 0x6600, flash 0x0000)
    const PAGE: &[u8] = include_bytes!("../testdata/stock_settings_page.bin");

    fn close(a: f32, b: f32) -> bool {
        (a - b).abs() < 1e-3 * b.abs().max(1.0)
    }

    #[test]
    fn parses_device_page() {
        let s = StockSettings::parse(PAGE).unwrap();
        assert!(close(s.limits.ovp_v, 30.0) && close(s.limits.ocp_a, 5.1));
        assert!(close(s.limits.opp_w, 150.0) && close(s.limits.otp_c, 80.0) && close(s.limits.lvp_v, 5.0));
        assert!(close(s.v_set, 3.56) && close(s.i_set, 1.0));
        let c = &s.calibration;
        assert!(close(c.v_set.seg[0].k, 554.666) && close(c.v_set.seg[0].d, -25.9705));
        assert!(close(c.i_set.seg[0].k, 3539.61) && close(c.i_set.seg[0].d, 1087.05));
        assert!(close(c.v_meas.seg[0].k, 10.9625) && close(c.i_meas.seg[0].k, 1.88679));
    }

    #[test]
    fn conversions_match_stock() {
        let c = StockSettings::parse(PAGE).unwrap().calibration;
        // 3.56 V -> 3.56 * 554.666 - 25.97 = 1948.6
        assert_eq!(c.vset_pwm(3.56), 1949);
        // 0 A still gives the offset, as seen live on TMR9 CH2 (1087)
        assert_eq!(c.iset_pwm(0.0), 1087);
        assert_eq!(c.vset_pwm(0.0), 0);
        assert_eq!(c.vset_pwm(1000.0), crate::calib::SET_PWM_MAX);
        // fine (q8) values agree with the integer ones and resolve the fraction
        let q = c.vset_pwm_q8(3.56);
        assert_eq!((q + 128) >> 8, 1949);
        assert!(c.vset_pwm_q8(3.561) > q); // 1 mV is about 0.55 PWM steps = 142/256
        assert_eq!(c.vset_pwm_q8(1000.0), (crate::calib::SET_PWM_MAX as u32) << 8);
        // current offset: 0.169 V at the pin with output off -> ~0 A
        assert!(c.output_current(0.169) < 0.01);
        // input divider: 0.843 V at the pin -> 12.05 V
        assert!(close(crate::calib::input_voltage(0.843), 12.05));
    }

    #[test]
    fn rejects_erased_page() {
        assert!(StockSettings::parse(&[0xFF; PAGE_LEN]).is_err());
        assert_eq!(StockSettings::parse(&[0; 10]), Err(ParseError::TooShort));
    }
}

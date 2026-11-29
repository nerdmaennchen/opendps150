//! Editing the protection limits like the stock "Power" menu page: each limit is a
//! fixed-point number with a fixed number of digits (e.g. OVP "30.00" V), edited digit by
//! digit with the encoder. Values are kept as integers in the field's smallest unit, so
//! digit steps never accumulate rounding errors.

use crate::stock::Limits;

/// The five protection limits, in menu order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LimitItem {
    Ovp,
    Ocp,
    Opp,
    Otp,
    Lvp,
}

pub const LIMIT_ITEMS: [LimitItem; 5] = [LimitItem::Ovp, LimitItem::Ocp, LimitItem::Opp, LimitItem::Otp, LimitItem::Lvp];

/// Digits before and after the decimal point and the maximum (in units of the last digit).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NumFormat {
    pub int: u8,
    pub frac: u8,
    pub max: u32,
}

impl LimitItem {
    pub fn label(self) -> &'static str {
        match self {
            LimitItem::Ovp => "Over voltage",
            LimitItem::Ocp => "Over current",
            LimitItem::Opp => "Over power",
            LimitItem::Otp => "Over temperature",
            LimitItem::Lvp => "Under voltage",
        }
    }

    pub fn unit(self) -> &'static str {
        match self {
            LimitItem::Ovp | LimitItem::Lvp => "V",
            LimitItem::Ocp => "A",
            LimitItem::Opp => "W",
            LimitItem::Otp => "\u{b0}C",
        }
    }

    /// Ranges as in the manual: 0..30 V, 0..5.1 A, 0..150 W, 0..99 °C, 0..30 V.
    pub fn format(self) -> NumFormat {
        match self {
            LimitItem::Ovp | LimitItem::Lvp => NumFormat { int: 2, frac: 2, max: 3000 },
            LimitItem::Ocp => NumFormat { int: 1, frac: 3, max: 5100 },
            LimitItem::Opp => NumFormat { int: 3, frac: 2, max: 15000 },
            LimitItem::Otp => NumFormat { int: 2, frac: 0, max: 99 },
        }
    }

    pub fn get(self, l: &Limits) -> f32 {
        match self {
            LimitItem::Ovp => l.ovp_v,
            LimitItem::Ocp => l.ocp_a,
            LimitItem::Opp => l.opp_w,
            LimitItem::Otp => l.otp_c,
            LimitItem::Lvp => l.lvp_v,
        }
    }

    pub fn set(self, l: &mut Limits, v: f32) {
        let f = self.format();
        let v = v.clamp(0.0, f.max as f32 / pow10(f.frac) as f32);
        match self {
            LimitItem::Ovp => l.ovp_v = v,
            LimitItem::Ocp => l.ocp_a = v,
            LimitItem::Opp => l.opp_w = v,
            LimitItem::Otp => l.otp_c = v,
            LimitItem::Lvp => l.lvp_v = v,
        }
    }

    /// Value in units of the last digit (rounded, clamped to the range).
    pub fn units(self, l: &Limits) -> u32 {
        let f = self.format();
        let v = self.get(l) * pow10(f.frac) as f32;
        if v.is_nan() || v <= 0.0 { 0 } else { ((v + 0.5) as u32).min(f.max) }
    }

    pub fn set_units(self, l: &mut Limits, u: u32) {
        let f = self.format();
        self.set(l, u.min(f.max) as f32 / pow10(f.frac) as f32);
    }

    /// Number of editable digits.
    pub fn digits(self) -> usize {
        let f = self.format();
        (f.int + f.frac) as usize
    }

    /// Changes digit `digit` (0 = most significant) by `steps`, clamped to the range.
    pub fn step(self, l: &mut Limits, digit: usize, steps: i32) {
        let f = self.format();
        let w = pow10((self.digits() - 1 - digit.min(self.digits() - 1)) as u8) as i64;
        let u = (self.units(l) as i64 + steps as i64 * w).clamp(0, f.max as i64) as u32;
        self.set_units(l, u);
    }

    /// Text with leading zeros ("05.00") and the text position of every digit.
    pub fn text(self, l: &Limits) -> ([u8; 8], usize, [usize; 6]) {
        let f = self.format();
        let n = self.digits();
        let u = self.units(l);
        let mut out = [b' '; 8];
        let mut pos = [0usize; 6];
        let mut k = 0;
        for d in 0..n {
            if d == f.int as usize && f.frac > 0 {
                out[k] = b'.';
                k += 1;
            }
            out[k] = b'0' + ((u / pow10((n - 1 - d) as u8)) % 10) as u8;
            pos[d] = k;
            k += 1;
        }
        (out, k, pos)
    }
}

fn pow10(e: u8) -> u32 {
    10u32.pow(e as u32)
}

#[cfg(test)]
mod tests {
    extern crate std;
    use super::*;
    use std::string::String;

    const L: Limits = Limits { ovp_v: 30.0, ocp_a: 5.1, opp_w: 150.0, otp_c: 80.0, lvp_v: 5.0 };

    fn text(item: LimitItem, l: &Limits) -> String {
        let (b, n, _) = item.text(l);
        String::from_utf8(b[..n].to_vec()).unwrap()
    }

    #[test]
    fn formatting() {
        assert_eq!(text(LimitItem::Ovp, &L), "30.00");
        assert_eq!(text(LimitItem::Ocp, &L), "5.100");
        assert_eq!(text(LimitItem::Opp, &L), "150.00");
        assert_eq!(text(LimitItem::Otp, &L), "80");
        assert_eq!(text(LimitItem::Lvp, &L), "05.00");
        assert_eq!(LimitItem::Opp.text(&L).2[..5], [0, 1, 2, 4, 5]);
    }

    #[test]
    fn stepping() {
        let mut l = L;
        LimitItem::Ovp.step(&mut l, 1, -3); // 30.00 -> 27.00
        assert_eq!(text(LimitItem::Ovp, &l), "27.00");
        LimitItem::Ovp.step(&mut l, 0, 5); // clamps at 30.00
        assert_eq!(l.ovp_v, 30.0);
        LimitItem::Ocp.step(&mut l, 3, -7); // 5.100 -> 5.093
        assert_eq!(text(LimitItem::Ocp, &l), "5.093");
        LimitItem::Lvp.step(&mut l, 0, -1); // 05.00 -> clamps at 0
        assert_eq!(text(LimitItem::Lvp, &l), "00.00");
        LimitItem::Otp.step(&mut l, 1, 25); // 80 -> 99 (max)
        assert_eq!(l.otp_c, 99.0);
    }
}

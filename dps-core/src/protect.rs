//! Software protections, same set as the stock firmware: OVP, OCP, OPP, OTP, LVP.
//! The current limit itself is analog (ISET into the CC loop); these checks switch
//! the output off when a configured limit is exceeded.

use crate::meas::Measurements;
use crate::stock::Limits;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fault {
    /// Output voltage above the OVP limit.
    Ovp,
    /// Output current above the OCP limit.
    Ocp,
    /// Output power above the OPP limit.
    Opp,
    /// Temperature above the OTP limit (or sensor out of range).
    Otp,
    /// Input voltage below the LVP limit.
    Lvp,
}

impl Fault {
    pub fn label(self) -> &'static str {
        match self {
            Fault::Ovp => "OVP",
            Fault::Ocp => "OCP",
            Fault::Opp => "OPP",
            Fault::Otp => "OTP",
            Fault::Lvp => "LVP",
        }
    }
}

/// First violated limit, checked in order of severity. Without a calibration (no
/// output values) only the input/temperature checks can run.
pub fn check(m: &Measurements, temp_c: Option<f32>, l: &Limits) -> Option<Fault> {
    if let Some(v) = m.v_out
        && v > l.ovp_v
    {
        return Some(Fault::Ovp);
    }
    if let Some(i) = m.i_out
        && i > l.ocp_a
    {
        return Some(Fault::Ocp);
    }
    if let Some(p) = m.power()
        && p > l.opp_w
    {
        return Some(Fault::Opp);
    }
    match temp_c {
        Some(t) if t <= l.otp_c => {}
        _ => return Some(Fault::Otp),
    }
    if m.v_in < l.lvp_v {
        return Some(Fault::Lvp);
    }
    None
}

/// NTC on PA4 (stock FUN_080111bc): 10 kOhm / B 3950 to GND, 10 kOhm pull-up to 3.3 V.
/// Returns `None` outside -40..150 degC (open/short sensor).
pub fn ntc_celsius(pin_v: f32) -> Option<f32> {
    const VREF: f32 = 3.3;
    if !(0.01..VREF - 0.01).contains(&pin_v) {
        return None;
    }
    let r = 10_000.0 * pin_v / (VREF - pin_v);
    let inv_t = libm_ln(r / 10_000.0) / 3950.0 + 1.0 / 298.15;
    let t = 1.0 / inv_t - 273.15;
    (-40.0..150.0).contains(&t).then_some(t)
}

/// Natural logarithm without libm: ln(x) = 2 * atanh((x-1)/(x+1)), after scaling x into
/// [0.5, 2) by powers of two. Accurate to ~1e-6 for the NTC range used here.
fn libm_ln(mut x: f32) -> f32 {
    const LN2: f32 = core::f32::consts::LN_2;
    let mut k = 0i32;
    while x >= 2.0 {
        x *= 0.5;
        k += 1;
    }
    while x < 0.5 {
        x *= 2.0;
        k -= 1;
    }
    let y = (x - 1.0) / (x + 1.0);
    let y2 = y * y;
    let mut term = y;
    let mut sum = 0.0;
    let mut n = 1.0;
    for _ in 0..12 {
        sum += term / n;
        term *= y2;
        n += 2.0;
    }
    2.0 * sum + k as f32 * LN2
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::meas::Measurements;

    const LIMITS: Limits = Limits { ovp_v: 30.0, ocp_a: 5.1, opp_w: 150.0, otp_c: 80.0, lvp_v: 5.0 };

    fn m(v_in: f32, v: f32, i: f32) -> Measurements {
        Measurements { v_in, v_out: Some(v), i_out: Some(i), temp_pin: 1.6, status_pin: 0.0 }
    }

    #[test]
    fn ln_is_accurate() {
        for x in [0.05f32, 0.3, 0.9749, 1.0, 2.5, 13.0] {
            assert!((libm_ln(x) - (x as f64).ln() as f32).abs() < 1e-5, "{x}");
        }
    }

    #[test]
    fn ntc_matches_stock_formula() {
        // 1.629 V at the pin -> R = 9749 Ohm -> 25.57 degC
        let t = ntc_celsius(1.629).unwrap();
        assert!((t - 25.574).abs() < 0.01, "{t}"); // reference: Python, same formula
        assert!(ntc_celsius(0.0).is_none());
        assert!(ntc_celsius(3.3).is_none());
    }

    #[test]
    fn limits() {
        assert_eq!(check(&m(20.0, 5.0, 1.0), Some(25.0), &LIMITS), None);
        assert_eq!(check(&m(20.0, 30.5, 0.1), Some(25.0), &LIMITS), Some(Fault::Ovp));
        assert_eq!(check(&m(20.0, 5.0, 5.2), Some(25.0), &LIMITS), Some(Fault::Ocp));
        assert_eq!(check(&m(20.0, 30.0, 5.05), Some(25.0), &LIMITS), Some(Fault::Opp));
        assert_eq!(check(&m(20.0, 5.0, 1.0), Some(85.0), &LIMITS), Some(Fault::Otp));
        assert_eq!(check(&m(20.0, 5.0, 1.0), None, &LIMITS), Some(Fault::Otp));
        assert_eq!(check(&m(4.0, 1.0, 0.1), Some(25.0), &LIMITS), Some(Fault::Lvp));
    }
}

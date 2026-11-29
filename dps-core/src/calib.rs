//! Piecewise linear calibration as used by the stock firmware.
//!
//! Every quantity has up to three segments `y = x * k + d`, selected by comparing a
//! reference value (e.g. the voltage setpoint) against two thresholds.

/// One linear segment `y = x * k + d`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Linear {
    pub k: f32,
    pub d: f32,
}

impl Linear {
    pub fn apply(&self, x: f32) -> f32 {
        x * self.k + self.d
    }
}

/// Three segments with switch-over points `t1 < t2` on a reference value.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Segmented {
    pub seg: [Linear; 3],
    pub t1: f32,
    pub t2: f32,
}

impl Segmented {
    /// Segment for reference value `r`: `r < t1` -> 0, `r < t2` -> 1, else 2.
    pub fn select(&self, r: f32) -> &Linear {
        if r < self.t1 {
            &self.seg[0]
        } else if r < self.t2 {
            &self.seg[1]
        } else {
            &self.seg[2]
        }
    }
}

/// Calibration of one device, as stored by the stock firmware.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Calibration {
    /// Output voltage measurement: V_pin(PA2) -> V, segment chosen by the voltage setpoint.
    pub v_meas: Segmented,
    /// Voltage setpoint: V -> TMR9 CH1 compare value, segment chosen by the setpoint.
    pub v_set: Segmented,
    /// Output current measurement: V_pin(PA3) -> A (stock uses segments 0/1, see `i_meas_range`).
    pub i_meas: Segmented,
    /// Current setpoint: A -> TMR9 CH2 compare value, segment chosen by the setpoint.
    pub i_set: Segmented,
    /// Single-segment variants also present in the page (meaning not yet clear).
    pub v_meas_single: Linear,
    pub i_meas_single: Linear,
    pub v_set_single: Linear,
    pub i_set_single: Linear,
}

/// USB-PD input levels that can have their own voltage calibration (the 3.3 V reference
/// of PWM and ADC shifts a little with the input voltage: about -1.5 mV output and +5 mV
/// reading between 12 V and 20 V input).
pub const VIN_LEVELS: [u8; 4] = [9, 12, 15, 20];

/// Index into `VIN_LEVELS` of the level `vin` belongs to (within 1.5 V), if any.
pub fn vin_level(vin: f32) -> Option<usize> {
    VIN_LEVELS.iter().position(|&l| (vin - l as f32).abs() < 1.5)
}

/// Voltage calibration (setpoint and reading) for one input level; the segment thresholds
/// are those of the base calibration.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct VoltCal {
    pub v_set: [Linear; 3],
    pub v_meas: [Linear; 3],
}

impl Calibration {
    /// The voltage part of this calibration.
    pub fn volt(&self) -> VoltCal {
        VoltCal { v_set: self.v_set.seg, v_meas: self.v_meas.seg }
    }

    /// This calibration with the voltage part replaced by `vc`.
    pub fn with_volt(&self, vc: &VoltCal) -> Calibration {
        let mut c = *self;
        c.v_set.seg = vc.v_set;
        c.v_meas.seg = vc.v_meas;
        c
    }

    /// Effective calibration at input level `level` (index into `VIN_LEVELS`).
    pub fn for_level(&self, levels: &[Option<VoltCal>; 4], level: Option<usize>) -> Calibration {
        match level.and_then(|l| levels[l].as_ref()) {
            Some(vc) => self.with_volt(vc),
            None => *self,
        }
    }
}

/// Pin voltage on PA3 above which the stock firmware switches to the second current
/// measurement segment (constant in FUN_0800c60c).
pub const I_MEAS_PIN_THRESHOLD: f32 = 0.5958;

impl Calibration {
    /// Output voltage from the PA2 pin voltage; `v_setpoint` picks the segment like stock.
    pub fn output_voltage(&self, pin_v: f32, v_setpoint: f32) -> f32 {
        self.v_meas.select(v_setpoint).apply(pin_v)
    }

    /// Output current from the PA3 pin voltage. Negative results (offset) clip to 0.
    pub fn output_current(&self, pin_v: f32) -> f32 {
        let seg = if pin_v < I_MEAS_PIN_THRESHOLD { &self.i_meas.seg[0] } else { &self.i_meas.seg[1] };
        seg.apply(pin_v).max(0.0)
    }

    /// TMR9 CH1 compare value (0..=20000) for a voltage setpoint.
    pub fn vset_pwm(&self, volts: f32) -> u16 {
        to_pwm(self.v_set.select(volts).apply(volts))
    }

    /// TMR9 CH2 compare value (0..=20000) for a current setpoint.
    pub fn iset_pwm(&self, amps: f32) -> u16 {
        to_pwm(self.i_set.select(amps).apply(amps))
    }

    /// TMR9 CH1 compare value in 1/256 steps (for sigma-delta dithering of the PWM).
    pub fn vset_pwm_q8(&self, volts: f32) -> u32 {
        to_pwm_q8(self.v_set.select(volts).apply(volts))
    }

    /// TMR9 CH2 compare value in 1/256 steps.
    pub fn iset_pwm_q8(&self, amps: f32) -> u32 {
        to_pwm_q8(self.i_set.select(amps).apply(amps))
    }
}

/// TMR9 period in the stock firmware (PR = 20000).
pub const SET_PWM_MAX: u16 = 20000;

fn to_pwm_q8(v: f32) -> u32 {
    let max = (SET_PWM_MAX as u32) << 8;
    if v.is_nan() || v <= 0.0 {
        0
    } else if v * 256.0 >= max as f32 {
        max
    } else {
        (v * 256.0 + 0.5) as u32
    }
}

fn to_pwm(v: f32) -> u16 {
    if v.is_nan() || v <= 0.0 {
        0
    } else if v >= SET_PWM_MAX as f32 {
        SET_PWM_MAX
    } else {
        (v + 0.5) as u16
    }
}

/// Input voltage from the PA0 pin voltage (fixed divider, stock factor).
pub fn input_voltage(pin_v: f32) -> f32 {
    pin_v * 14.3
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vin_levels() {
        assert_eq!(vin_level(20.1), Some(3));
        assert_eq!(vin_level(11.2), Some(1));
        assert_eq!(vin_level(5.0), None);
        assert_eq!(vin_level(24.0), None);
        assert_eq!(vin_level(16.4), Some(2));
    }
}

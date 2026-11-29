//! Conversion of averaged ADC pin voltages into physical quantities.

use crate::calib::{Calibration, input_voltage};

/// Pin voltages in scan order: PA0 (Vin), PA2 (Vout), PA3 (Iout), PA4 (temp), PB1 (status).
pub type PinVolts = [f32; 5];

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Measurements {
    pub v_in: f32,
    /// `None` without a valid calibration.
    pub v_out: Option<f32>,
    pub i_out: Option<f32>,
    /// Raw pin voltages of the not yet decoded signals.
    pub temp_pin: f32,
    pub status_pin: f32,
}

impl Measurements {
    pub fn power(&self) -> Option<f32> {
        Some(self.v_out? * self.i_out?)
    }
}

/// `v_setpoint` selects the voltage measurement segment, like the stock firmware does.
pub fn convert(pin: &PinVolts, cal: Option<&Calibration>, v_setpoint: f32) -> Measurements {
    Measurements {
        v_in: input_voltage(pin[0]),
        v_out: cal.map(|c| c.output_voltage(pin[1], v_setpoint).max(0.0)),
        i_out: cal.map(|c| c.output_current(pin[2])),
        temp_pin: pin[3],
        status_pin: pin[4],
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::stock::StockSettings;

    const PAGE: &[u8] = include_bytes!("../testdata/stock_settings_page.bin");

    #[test]
    fn idle_readings_from_the_device() {
        // pin voltages seen with output off and 12 V PD input
        let cal = StockSettings::parse(PAGE).unwrap().calibration;
        let m = convert(&[0.843, 0.0, 0.169, 1.606, 0.158], Some(&cal), 3.56);
        assert!((m.v_in - 12.05).abs() < 0.01);
        assert!(m.v_out.unwrap() < 0.01);
        assert!(m.i_out.unwrap() < 0.01);
        assert!(m.power().unwrap() < 0.001);
    }

    #[test]
    fn without_calibration_only_raw_values() {
        let m = convert(&[0.25, 1.0, 1.0, 1.6, 0.1], None, 0.0);
        assert!(m.v_out.is_none() && m.i_out.is_none() && m.power().is_none());
        assert!((m.v_in - 3.575).abs() < 1e-3);
    }
}

/// Display smoothing: exponential average that follows big jumps immediately
/// (output switched, load step) and only smooths small noise.
#[derive(Clone, Copy, Debug, Default)]
pub struct Smooth {
    y: Option<f32>,
}

impl Smooth {
    /// `alpha`: weight of the new sample (0..1]; `jump`: absolute difference above
    /// which the filter resets to the new value.
    pub fn update(&mut self, x: f32, alpha: f32, jump: f32) -> f32 {
        let y = match self.y {
            Some(y) if (x - y).abs() <= jump => y + alpha * (x - y),
            _ => x,
        };
        self.y = Some(y);
        y
    }
}

#[cfg(test)]
mod smooth_tests {
    use super::Smooth;

    #[test]
    fn smooths_noise_follows_jumps() {
        let mut s = Smooth::default();
        assert_eq!(s.update(1.0, 0.25, 0.1), 1.0);
        let y = s.update(1.02, 0.25, 0.1);
        assert!((y - 1.005).abs() < 1e-6);
        assert_eq!(s.update(5.0, 0.25, 0.1), 5.0);
    }
}

//! Setpoint editing like the stock UI: one field (voltage or current) is selected,
//! one digit of it is selected, the encoder changes that digit's place value.
//! Values are integers (1 mV / 1 mA steps; the UI edits voltage in 10 mV digits), so repeated steps never accumulate
//! rounding errors.

/// Maximum voltage setpoint in mV (30.000 V).
pub const V_MAX_MV: u32 = 30000;
/// Maximum current setpoint in mA (5.100 A, stock limit).
pub const I_MAX_MA: u32 = 5100;
/// Number of presets (like the stock firmware: P1..P6).
pub const N_PRESETS: usize = 6;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Field {
    Voltage,
    Current,
}

/// Place values of the editable digits, most significant first.
const V_WEIGHTS: [u32; 4] = [10000, 1000, 100, 10]; // 10 V, 1 V, 0.1 V, 0.01 V (in mV)
const I_WEIGHTS: [u32; 4] = [1000, 100, 10, 1]; // 1 A, 0.1 A, 0.01 A, 0.001 A (in mA)

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Setpoints {
    /// Voltage in mV.
    pub v_mv: u32,
    /// Current in mA.
    pub i_ma: u32,
}

impl Setpoints {
    pub fn from_float(v: f32, i: f32) -> Self {
        let r = |x: f32, scale: f32, max: u32| {
            if x.is_nan() || x <= 0.0 { 0 } else { ((x * scale + 0.5) as u32).min(max) }
        };
        Self { v_mv: r(v, 1000.0, V_MAX_MV), i_ma: r(i, 1000.0, I_MAX_MA) }
    }

    /// Limited to the allowed ranges.
    pub fn clamped(self) -> Self {
        Self { v_mv: self.v_mv.min(V_MAX_MV), i_ma: self.i_ma.min(I_MAX_MA) }
    }

    pub fn volts(&self) -> f32 {
        self.v_mv as f32 / 1000.0
    }

    pub fn amps(&self) -> f32 {
        self.i_ma as f32 / 1000.0
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Editor {
    pub field: Field,
    /// Selected digit, 0 = most significant.
    pub digit: usize,
    /// Preset selection instead of `field` is active (main screen only).
    pub preset_mode: bool,
    /// Preset shown/selected in preset mode (0-based).
    pub preset: u8,
}

impl Default for Editor {
    fn default() -> Self {
        // start on the 0.1 V digit, the most common adjustment
        Self { field: Field::Voltage, digit: 2, preset_mode: false, preset: 0 }
    }
}

impl Editor {
    /// V -> I -> V (setting editors without presets).
    pub fn switch_field(&mut self) {
        self.field = match self.field {
            Field::Voltage => Field::Current,
            Field::Current => Field::Voltage,
        };
    }

    /// V -> I -> preset -> V (main screen).
    pub fn rotate(&mut self) {
        if self.preset_mode {
            self.preset_mode = false;
            self.field = Field::Voltage;
        } else if self.field == Field::Current {
            self.preset_mode = true;
        } else {
            self.switch_field();
        }
    }

    /// `field` is being edited (not in preset mode).
    pub fn selected(&self, field: Field) -> bool {
        !self.preset_mode && self.field == field
    }

    /// Moves the preset selection by `detents` (clamped to P1..P6). True if it changed.
    pub fn step_preset(&mut self, detents: i32) -> bool {
        let new = (self.preset as i32 + detents).clamp(0, N_PRESETS as i32 - 1) as u8;
        let changed = new != self.preset;
        self.preset = new;
        changed
    }

    /// `<`: towards the more significant digit (stops at the first).
    pub fn left(&mut self) {
        self.digit = self.digit.saturating_sub(1);
    }

    /// `>`: towards the less significant digit (stops at the last).
    pub fn right(&mut self) {
        self.digit = (self.digit + 1).min(3);
    }

    /// Applies `detents` encoder steps to the selected digit; clamps at 0 and the maximum.
    /// Returns true if the value changed.
    pub fn step(&self, sp: &mut Setpoints, detents: i32) -> bool {
        if self.preset_mode {
            return false;
        }
        let (val, w, max) = match self.field {
            Field::Voltage => (&mut sp.v_mv, V_WEIGHTS[self.digit], V_MAX_MV),
            Field::Current => (&mut sp.i_ma, I_WEIGHTS[self.digit], I_MAX_MA),
        };
        let new = (*val as i64 + detents as i64 * w as i64).clamp(0, max as i64) as u32;
        let changed = new != *val;
        *val = new;
        changed
    }
}

/// Text of a field as shown on screen ("03.56" / "1.000") and the character index of
/// each editable digit (most significant first).
pub fn field_text(sp: &Setpoints, field: Field) -> ([u8; 5], [usize; 4]) {
    let d = |x: u32| b'0' + (x % 10) as u8;
    match field {
        Field::Voltage => {
            let v = sp.v_mv / 10; // shown with 10 mV resolution
            ([d(v / 1000), d(v / 100), b'.', d(v / 10), d(v)], [0, 1, 3, 4])
        }
        Field::Current => {
            let i = sp.i_ma;
            ([d(i / 1000), b'.', d(i / 100), d(i / 10), d(i)], [0, 2, 3, 4])
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stepping_and_clamping() {
        let mut sp = Setpoints::from_float(3.56, 1.0);
        assert_eq!(sp, Setpoints { v_mv: 3560, i_ma: 1000 });
        let mut e = Editor::default(); // voltage, 0.1 V digit
        assert!(e.step(&mut sp, 3));
        assert_eq!(sp.v_mv, 3860);
        e.left(); // 1 V
        e.step(&mut sp, -10);
        assert_eq!(sp.v_mv, 0);
        e.left();
        e.left(); // stays at 10 V digit
        assert_eq!(e.digit, 0);
        e.step(&mut sp, 5);
        assert_eq!(sp.v_mv, V_MAX_MV);
        assert!(!e.step(&mut sp, 1));
        e.switch_field();
        e.right();
        e.right();
        e.right();
        e.right(); // stays at 1 mA digit
        assert_eq!(e.digit, 3);
        e.step(&mut sp, -1);
        assert_eq!(sp.i_ma, 999);
    }

    #[test]
    fn preset_rotation() {
        let mut e = Editor::default();
        let mut sp = Setpoints { v_mv: 5000, i_ma: 1000 };
        e.rotate();
        assert!(e.selected(Field::Current));
        e.rotate();
        assert!(e.preset_mode && !e.selected(Field::Current) && !e.selected(Field::Voltage));
        assert!(!e.step(&mut sp, 3)); // the encoder does not touch the setpoints
        assert_eq!(sp, Setpoints { v_mv: 5000, i_ma: 1000 });
        assert!(e.step_preset(2));
        assert_eq!(e.preset, 2);
        assert!(e.step_preset(10));
        assert_eq!(e.preset, 5);
        assert!(!e.step_preset(1));
        e.rotate();
        assert!(e.selected(Field::Voltage));
        assert_eq!(e.preset, 5); // remembered for the next round
    }

    #[test]
    fn text_and_digit_positions() {
        let sp = Setpoints { v_mv: 3560, i_ma: 1005 };
        let (t, pos) = field_text(&sp, Field::Voltage);
        assert_eq!(&t, b"03.56");
        assert_eq!(t[pos[3]], b'6');
        let (t, pos) = field_text(&sp, Field::Current);
        assert_eq!(&t, b"1.005");
        assert_eq!(t[pos[0]], b'1');
        let (t, _) = field_text(&Setpoints { v_mv: 30000, i_ma: 5100 }, Field::Voltage);
        assert_eq!(&t, b"30.00");
    }

    #[test]
    fn float_conversion() {
        assert_eq!(Setpoints::from_float(29.999, -1.0), Setpoints { v_mv: 29999, i_ma: 0 });
        assert_eq!(Setpoints::from_float(31.0, 0.0).v_mv, V_MAX_MV);
        assert!((Setpoints { v_mv: 1234, i_ma: 456 }.volts() - 1.234).abs() < 1e-6);
        assert_eq!(Setpoints::from_float(1.0034, 0.0).v_mv, 1003);
        assert_eq!(Setpoints::from_float(f32::NAN, 99.0).i_ma, I_MAX_MA);
    }
}

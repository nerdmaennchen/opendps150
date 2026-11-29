//! Preset page (from the settings), in the look of the stock menu: P1..P6, each with a
//! voltage and a current box.
//!
//! Encoder selects a preset; `⇆` cycles select -> edit V -> edit I -> select; while
//! editing, the encoder changes the selected digit (inverted) and `<` `>` move it; M copies
//! the current output setpoint into the selected preset; HOME goes back.
//!
//! Rows are redrawn only when they changed, without blanking.

use dps_core::setpoint::{Editor, Field, N_PRESETS, Setpoints, field_text};

use crate::canvas::{Canvas, HEIGHT, WIDTH};
use crate::fonts::{MENU, MENU_BOLD};
use crate::settings::Hash;
use crate::style::{Align, BG, DIM, TAB_H, row_label, separator, tab_bar, text_in, value_box};

const ROW_Y: i32 = TAB_H + 3;
const ROW_H: i32 = 30;
const BOX_H: i32 = 22;
const V_X: i32 = 70;
const V_W: i32 = 112;
const I_X: i32 = 194;
const I_W: i32 = 118;
const FOOT_Y: i32 = HEIGHT - 20;

pub struct PresetScreen {
    /// per row: hash of what is drawn (0 = not drawn)
    drawn: [u32; N_PRESETS],
}

impl Default for PresetScreen {
    fn default() -> Self {
        Self::new()
    }
}

impl PresetScreen {
    pub const fn new() -> Self {
        Self { drawn: [0; N_PRESETS] }
    }

    pub fn draw_static<C: Canvas>(&mut self, c: &mut C) {
        self.drawn = [0; N_PRESETS];
        c.fill(0, 0, WIDTH, HEIGHT, BG);
        tab_bar(c, &MENU_BOLD, &["Presets"], 0, false);
        separator(c, FOOT_Y - 3);
        text_in(c, 6, FOOT_Y, WIDTH - 12, 18, &MENU, "\u{21c6}: edit V / I   < >: digit   M: take output", DIM, BG, Align::Left);
    }

    /// `editing`: the selected preset is being edited (`ed.field`, `ed.digit`).
    pub fn draw_rows<C: Canvas>(&mut self, c: &mut C, presets: &[Setpoints; N_PRESETS], selected: usize, editing: Option<&Editor>) {
        for (n, p) in presets.iter().enumerate() {
            let sel = n == selected;
            let ed = editing.filter(|_| sel);
            let (ef, ed_digit) = ed.map_or((0, 0), |e| (1 + e.field as usize, 1 + e.digit));
            let hash = Hash::new().num(p.v_mv as usize).num(p.i_ma as usize).num(sel as usize).num(ef).num(ed_digit).done();
            if self.drawn[n] == hash {
                continue;
            }
            self.drawn[n] = hash;
            let y = ROW_Y + n as i32 * ROW_H;
            let label = ["P1", "P2", "P3", "P4", "P5", "P6"][n];
            row_label(c, y, ROW_H - 1, V_X - 4, &MENU, label, sel);
            let by = y + (ROW_H - 1 - BOX_H) / 2;
            for (field, x, w, unit) in [(Field::Voltage, V_X, V_W, "V"), (Field::Current, I_X, I_W, "A")] {
                let (text, pos) = field_text(p, field);
                let t = core::str::from_utf8(&text).unwrap_or("?");
                let editing_this = ed.filter(|e| e.field == field);
                value_box(c, x, by, w, BOX_H, &MENU, t, Some(unit), editing_this.is_some(), editing_this.map(|e| pos[e.digit]));
            }
            // gaps around the boxes
            c.fill(V_X - 4, y, 4, ROW_H - 1, BG);
            c.fill(V_X, y, WIDTH - V_X, by - y, BG);
            c.fill(V_X, by + BOX_H, WIDTH - V_X, y + ROW_H - 1 - by - BOX_H, BG);
            c.fill(V_X + V_W, by, I_X - V_X - V_W, BOX_H, BG);
            c.fill(I_X + I_W, by, WIDTH - I_X - I_W, BOX_H, BG);
            separator(c, y + ROW_H - 1);
        }
    }
}

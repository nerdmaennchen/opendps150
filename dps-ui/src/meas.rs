//! Classic main screen in the look of the stock settings menu: a header like the tab bar,
//! measured voltage and current in big outlined boxes with unit badges, a setpoint row
//! with value boxes (the digit being edited inverted), limits and the output state.
//!
//! All parts are redrawn in place without blanking (fixed boxes, text cells paint their
//! own background).

use core::fmt::Write;

use dps_core::meas::Measurements;
use dps_core::setpoint::{Editor, Field, Setpoints, field_text};
use dps_core::stock::Limits;

use crate::canvas::{Canvas, HEIGHT, WIDTH};
use crate::fonts::{LARGE, MENU, MENU_BOLD};
use crate::style::{ACCENT, Align, BG, DIM, ON_LIGHT, OK, SLATE, TAB_H, TEXT, WARN, marker, outline, separator, text_in, value_box};
use crate::text::StrBuf;

const BIG_Y: i32 = TAB_H + 8;
const BIG_H: i32 = 44;
const BIG_W: i32 = 150;
const INFO_Y: i32 = BIG_Y + BIG_H + 6;
const SET_Y: i32 = INFO_Y + 30;
const SET_H: i32 = 34;
const LIM_Y: i32 = SET_Y + SET_H + 8;
const FOOT_Y: i32 = HEIGHT - 30;
const V_X: i32 = 70;
const V_W: i32 = 112;
const I_X: i32 = 194;
const I_W: i32 = 118;
const BOX_H: i32 = 24;
const HEAD_W: i32 = 104;

/// Output state shown in the footer.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum OutputState<'a> {
    /// Power stage not available in this build / without calibration.
    Locked,
    Off,
    /// On, with regulation mode label ("CV"/"CC") if known.
    On(Option<&'a str>),
    /// Switched off by a protection.
    Tripped(&'a str),
    /// Short-lived message instead of the state.
    Notice(&'a str),
}

pub struct MeasScreen;

/// Big value box: outline, value in the large font, unit badge.
fn big_box<C: Canvas>(c: &mut C, x: i32, text: &str, unit: &str) {
    outline(c, x, BIG_Y, BIG_W, BIG_H, SLATE);
    let bw = 30;
    text_in(c, x + 1, BIG_Y + 1, BIG_W - 2 - bw, BIG_H - 2, &LARGE, text, TEXT, BG, Align::Center);
    text_in(c, x + BIG_W - 1 - bw, BIG_Y + 1, bw, BIG_H - 2, &MENU_BOLD, unit, ON_LIGHT, SLATE, Align::Center);
}

impl MeasScreen {
    pub fn draw_static<C: Canvas>(&self, c: &mut C, limits: Option<&Limits>) {
        c.fill(0, 0, WIDTH, HEIGHT, BG);
        text_in(c, 0, 0, HEAD_W, TAB_H, &MENU_BOLD, "DPS-150", ON_LIGHT, ACCENT, Align::Center);
        c.fill(HEAD_W, 0, 1, TAB_H, BG);
        c.fill(HEAD_W + 1, 0, WIDTH - HEAD_W - 1, TAB_H, SLATE);
        separator(c, SET_Y - 4);
        separator(c, SET_Y + SET_H + 2);
        let mut t = StrBuf::<48>::new();
        let (text, col) = match limits {
            Some(l) => {
                let _ = write!(t, "OVP {:.1} V    OCP {:.2} A    OPP {:.0} W", l.ovp_v, l.ocp_a, l.opp_w);
                (t.as_str(), DIM)
            }
            None => ("No calibration found!", WARN),
        };
        text_in(c, 16, LIM_Y, WIDTH - 32, 20, &MENU, text, col, BG, Align::Left);
        separator(c, FOOT_Y - 4);
        text_in(c, WIDTH - 90, FOOT_Y, 84, 26, &MENU, "M: Diag", DIM, BG, Align::Right);
    }

    /// Setpoint row "▸ Set [12.00 V] [1.000 A]": the selected field outlined yellow with its
    /// digit inverted. In preset mode (`preset_view` = values of the selected preset) the
    /// row shows "▸ P3" and the preset values.
    pub fn draw_setpoints<C: Canvas>(&self, c: &mut C, sp: &Setpoints, ed: &Editor, preset_view: Option<Setpoints>) {
        let sp = &preset_view.unwrap_or(*sp);
        let mut label = StrBuf::<8>::new();
        match preset_view {
            Some(_) => {
                let _ = write!(label, "P{}", ed.preset + 1);
            }
            None => {
                let _ = write!(label, "Set");
            }
        }
        let col = if preset_view.is_some() { ACCENT } else { TEXT };
        c.fill(0, SET_Y, 8, SET_H, BG);
        marker(c, 8, SET_Y + SET_H / 2, col);
        c.fill(12, SET_Y, 4, SET_H, BG);
        text_in(c, 16, SET_Y, V_X - 20, SET_H, &MENU, label.as_str(), col, BG, Align::Left);
        c.fill(V_X - 4, SET_Y, 4, SET_H, BG);
        let by = SET_Y + (SET_H - BOX_H) / 2;
        for (field, x, w, unit) in [(Field::Voltage, V_X, V_W, "V"), (Field::Current, I_X, I_W, "A")] {
            let (text, pos) = field_text(sp, field);
            let t = core::str::from_utf8(&text).unwrap_or("?");
            let sel = ed.selected(field);
            value_box(c, x, by, w, BOX_H, &MENU, t, Some(unit), sel, sel.then(|| pos[ed.digit]));
        }
        c.fill(V_X, SET_Y, WIDTH - V_X, by - SET_Y, BG);
        c.fill(V_X, by + BOX_H, WIDTH - V_X, SET_Y + SET_H - by - BOX_H, BG);
        c.fill(V_X + V_W, by, I_X - V_X - V_W, BOX_H, BG);
        c.fill(I_X + I_W, by, WIDTH - I_X - I_W, BOX_H, BG);
    }

    /// Big measured values (already smoothed by the caller); `None` = no calibration.
    pub fn draw_values<C: Canvas>(&self, c: &mut C, m: &Measurements, v_out: Option<f32>, i_out: Option<f32>) {
        let mut t = StrBuf::<16>::new();
        match v_out {
            Some(v) => { let _ = write!(t, "{v:6.3}"); }
            None => { let _ = write!(t, "  --.---"); }
        }
        big_box(c, 6, t.as_str(), "V");
        let mut t = StrBuf::<16>::new();
        match i_out {
            Some(i) => { let _ = write!(t, "{i:5.3}"); }
            None => { let _ = write!(t, "-.---"); }
        }
        big_box(c, WIDTH - 6 - BIG_W, t.as_str(), "A");
        c.fill(6 + BIG_W, BIG_Y, WIDTH - 12 - 2 * BIG_W, BIG_H, BG);

        let mut p = StrBuf::<24>::new();
        match (v_out, i_out) {
            (Some(v), Some(i)) => { let _ = write!(p, "{:.3} W", v * i); }
            _ => { let _ = write!(p, "-- W"); }
        }
        let mut u = StrBuf::<24>::new();
        let _ = write!(u, "{:.2} V", m.v_in);
        text_in(c, 16, INFO_Y, 60, 22, &MENU, "Power", DIM, BG, Align::Left);
        text_in(c, 76, INFO_Y, 90, 22, &MENU, p.as_str(), TEXT, BG, Align::Left);
        text_in(c, 170, INFO_Y, 50, 22, &MENU, "Input", DIM, BG, Align::Left);
        text_in(c, 220, INFO_Y, 92, 22, &MENU, u.as_str(), TEXT, BG, Align::Left);
    }

    pub fn draw_output<C: Canvas>(&self, c: &mut C, state: OutputState) {
        let mut t = StrBuf::<24>::new();
        // (text, pill colour, filled)
        let (fg, bg, filled) = match state {
            OutputState::Locked => {
                let _ = write!(t, "Output locked");
                (DIM, BG, false)
            }
            OutputState::Off => {
                let _ = write!(t, "Output OFF");
                (TEXT, BG, false)
            }
            OutputState::On(mode) => {
                let _ = write!(t, "Output ON  {}", mode.unwrap_or(""));
                (ON_LIGHT, OK, true)
            }
            OutputState::Tripped(f) => {
                let _ = write!(t, "OFF: {f}!");
                (ON_LIGHT, WARN, true)
            }
            OutputState::Notice(m) => {
                let _ = write!(t, "{m}");
                (ON_LIGHT, ACCENT, true)
            }
        };
        let (x, y, w, h) = (8, FOOT_Y + 1, 200, 24);
        outline(c, x, y, w, h, if filled { bg } else { SLATE });
        text_in(c, x + 1, y + 1, w - 2, h - 2, &MENU_BOLD, t.as_str(), fg, bg, Align::Center);
    }

    /// Header right side: temperature and measurement rate.
    pub fn draw_status<C: Canvas>(&self, c: &mut C, temp_c: Option<f32>, updates_per_s: u32) {
        let mut t = StrBuf::<32>::new();
        match temp_c {
            Some(tc) => { let _ = write!(t, "{tc:.1} \u{b0}C    {updates_per_s} /s"); }
            None => { let _ = write!(t, "--.- \u{b0}C    {updates_per_s} /s"); }
        }
        text_in(c, HEAD_W + 1, 0, WIDTH - HEAD_W - 9, TAB_H, &MENU_BOLD, t.as_str(), ON_LIGHT, SLATE, Align::Right);
    }
}

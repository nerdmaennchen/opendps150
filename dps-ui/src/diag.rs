//! Hardware bring-up screen: key states, encoder, raw ADC voltages.
//! Each `draw_*` only repaints its own area, so callers redraw on change.

use core::fmt::Write;

use crate::canvas::{Canvas, HEIGHT, WIDTH, rgb565};
use crate::fonts::{LARGE, SMALL};
use crate::text::{StrBuf, draw_text};

pub const C_BG: u16 = rgb565(14, 15, 18);
pub const C_BAR: u16 = rgb565(104, 118, 142);
pub const C_TEXT: u16 = rgb565(220, 224, 232);
pub const C_DIM: u16 = rgb565(120, 128, 144);
pub const C_KEY_OFF: u16 = rgb565(44, 48, 60);
pub const C_KEY_ON: u16 = rgb565(80, 200, 120);
pub const C_WARN: u16 = rgb565(232, 88, 72);
pub const C_VALUE: u16 = rgb565(246, 192, 38);

const KEY_Y: i32 = 54;
const KEY_W: i32 = 44;
const ENC_Y: i32 = 82;
const ADC_Y: i32 = 145;
const FOOT_Y: i32 = 215;

pub struct Diag<'a> {
    pub key_labels: &'a [&'a str],
    pub adc_labels: &'a [&'a str],
}

impl Diag<'_> {
    pub fn draw_static<C: Canvas>(&self, c: &mut C) {
        c.fill(0, 0, WIDTH, HEIGHT, C_BG);
        c.fill(0, 0, WIDTH, 26, C_BAR);
        draw_text(c, 4, 1, &SMALL, "DPS-150 open fw (Rust)", C_TEXT, C_BAR);
        draw_text(c, 4, 29, &SMALL, "Keys:", C_DIM, C_BG);
        draw_text(c, 4, ENC_Y + 9, &SMALL, "Encoder", C_DIM, C_BG);
        draw_text(c, 4, ADC_Y - 23, &SMALL, "ADC (pin voltage)", C_DIM, C_BG);
        c.fill(0, FOOT_Y, WIDTH, 1, C_KEY_OFF);
        draw_text(c, 4, FOOT_Y + 2, &SMALL, "Output: OFF (locked)", C_WARN, C_BG);
    }

    /// `pressed`: bit n set = key n pressed.
    pub fn draw_keys<C: Canvas>(&self, c: &mut C, pressed: u32) {
        for (i, label) in self.key_labels.iter().enumerate() {
            let x = 2 + i as i32 * (KEY_W + 2);
            let w = KEY_W.min(WIDTH - x); // the last box ends at the screen edge
            let on = pressed >> i & 1 == 1;
            let (bg, fg) = if on { (C_KEY_ON, C_BG) } else { (C_KEY_OFF, C_TEXT) };
            c.fill(x, KEY_Y, w, 25, bg);
            let tx = x + ((w - SMALL.text_width(label)) / 2).max(0);
            draw_text(c, tx, KEY_Y + 1, &SMALL, label, fg, bg);
        }
    }

    /// `detents`: encoder position in mechanical detents, `raw`: quarter steps, `ab`: pin levels.
    pub fn draw_encoder<C: Canvas>(&self, c: &mut C, detents: i32, raw: i32, ab: u8) {
        let mut s = StrBuf::<16>::new();
        let _ = write!(s, "{detents:>+6}");
        draw_text(c, 96, ENC_Y, &LARGE, s.as_str(), C_VALUE, C_BG);
        let mut s = StrBuf::<16>::new();
        let _ = write!(s, "{:>5} AB{}{}", raw, ab >> 1 & 1, ab & 1);
        draw_text(c, 210, ENC_Y + 9, &SMALL, s.as_str(), C_DIM, C_BG);
    }

    /// `millivolts`: one value per entry of `adc_labels`.
    pub fn draw_adc<C: Canvas>(&self, c: &mut C, millivolts: &[u32]) {
        for (i, (label, mv)) in self.adc_labels.iter().zip(millivolts).enumerate() {
            let mut s = StrBuf::<24>::new();
            let _ = write!(s, "{label} {}.{:03}V", mv / 1000, mv % 1000);
            let x = 4 + (i as i32 % 2) * 160;
            let y = ADC_Y + (i as i32 / 2) * 23;
            draw_text(c, x, y, &SMALL, s.as_str(), C_TEXT, C_BG);
        }
    }

    /// Requested PD voltage and the measured input voltage (`< / >` change the request).
    pub fn draw_pd<C: Canvas>(&self, c: &mut C, requested: u32, v_in: f32) {
        let mut s = StrBuf::<24>::new();
        let _ = write!(s, "PD{requested:>2}V:{v_in:6.2}V");
        draw_text(c, 164, ADC_Y + 2 * 23, &SMALL, s.as_str(), C_VALUE, C_BG);
    }

    pub fn draw_uptime<C: Canvas>(&self, c: &mut C, seconds: u32) {
        let mut s = StrBuf::<12>::new();
        let _ = write!(s, "{seconds:>5}s");
        draw_text(c, WIDTH - 6 * SMALL.max_width() - 4, 1, &SMALL, s.as_str(), C_TEXT, C_BAR);
    }
}

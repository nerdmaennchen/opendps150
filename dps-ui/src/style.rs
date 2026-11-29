//! Look of the stock settings menu (manual, "Menu interfaces"): near-black background, a
//! tab bar with a back button (active tab yellow, others slate), rows with a small
//! triangle marker and thin separators, outlined value boxes with unit badges, option
//! pills and segmented level bars. Used by the settings, preset and classic screens.
//!
//! Every widget is flicker-free: text cells paint their own background and only the gaps
//! around them are filled, so redrawing a widget never blanks it first.

use crate::canvas::{Canvas, WIDTH};
use crate::font::Font;
use crate::gfx::{fill_round, hline, vline};
use crate::rgb565;
use crate::text::draw_text;

pub const BG: u16 = rgb565(14, 15, 18);
pub const TEXT: u16 = rgb565(236, 238, 242);
pub const DIM: u16 = rgb565(128, 136, 150);
pub const ACCENT: u16 = rgb565(246, 192, 38);
pub const SLATE: u16 = rgb565(104, 118, 142);
pub const ON_LIGHT: u16 = rgb565(26, 28, 32);
pub const LINE: u16 = rgb565(46, 50, 58);
pub const BACK: u16 = rgb565(58, 128, 214);
pub const OK: u16 = rgb565(80, 200, 120);
pub const WARN: u16 = rgb565(236, 84, 70);

pub const TAB_H: i32 = 30;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Align {
    Left,
    Center,
    Right,
}

#[allow(clippy::too_many_arguments)]
/// `text` inside the rectangle on `bg`: the glyphs paint their cells, then the four gaps
/// around the text are filled. Text wider than the rectangle is cut.
pub fn text_in<C: Canvas>(c: &mut C, x: i32, y: i32, w: i32, h: i32, font: &Font, text: &str, fg: u16, bg: u16, align: Align) {
    let fh = font.h as i32;
    let tw = font.text_width(text).min(w);
    let tx = match align {
        Align::Left => x,
        Align::Center => x + (w - tw) / 2,
        Align::Right => x + w - tw,
    };
    let ty = y + (h - fh) / 2;
    // draw clipped to the rectangle: whole glyphs only
    let mut end = tx;
    for ch in text.chars() {
        let Some((gw, _)) = font.glyph(ch) else { continue };
        if end + gw as i32 > x + w {
            break;
        }
        let mut b = [0u8; 4];
        end = draw_text(c, end, ty, font, ch.encode_utf8(&mut b), fg, bg);
    }
    c.fill(x, y, w, ty - y, bg);
    c.fill(x, ty + fh, w, y + h - ty - fh, bg);
    c.fill(x, ty, tx - x, fh, bg);
    c.fill(end, ty, x + w - end, fh, bg);
}

/// 1 px rounded outline (radius 3) without touching the inside.
pub fn outline<C: Canvas>(c: &mut C, x: i32, y: i32, w: i32, h: i32, col: u16) {
    hline(c, x + 3, y, w - 6, col);
    hline(c, x + 3, y + h - 1, w - 6, col);
    vline(c, x, y + 3, h - 6, col);
    vline(c, x + w - 1, y + 3, h - 6, col);
    for (dx, dy) in [(1, 2), (2, 1)] {
        let (l, r, t, b) = (x + dx, x + w - 1 - dx, y + dy, y + h - 1 - dy);
        c.fill(l, t, 1, 1, col);
        c.fill(r, t, 1, 1, col);
        c.fill(l, b, 1, 1, col);
        c.fill(r, b, 1, 1, col);
    }
}

/// Back button: blue rounded square with a white return arrow.
pub fn back_button<C: Canvas>(c: &mut C, x: i32, y: i32, s: i32) {
    fill_round(c, x, y, s, s, 4, BACK);
    let (l, r, t, b) = (x + 6, x + s - 7, y + 8, y + s - 9);
    // hook: right side down, then left along the bottom with an arrow head
    vline(c, r, t, b - t + 1, TEXT);
    vline(c, r - 1, t, b - t + 1, TEXT);
    hline(c, l + 2, b, r - l - 1, TEXT);
    hline(c, l + 2, b - 1, r - l - 1, TEXT);
    for k in 0..4 {
        vline(c, l + k, b - 1 - k, 2 * k + 2, TEXT);
    }
}

/// Tab bar: back button, then the tabs (the active one yellow; `focus` = the selection
/// is on the tab bar, shown by a yellow line under the active tab).
pub fn tab_bar<C: Canvas>(c: &mut C, font: &Font, tabs: &[&str], active: usize, focus: bool) {
    let x0 = TAB_H + 2;
    c.fill(0, 0, x0, TAB_H, SLATE);
    back_button(c, 3, 3, TAB_H - 6);
    let n = tabs.len().max(1) as i32;
    let w = (WIDTH - x0) / n;
    for (k, t) in tabs.iter().enumerate() {
        let x = x0 + k as i32 * w;
        let tw = if k as i32 == n - 1 { WIDTH - x } else { w - 1 };
        let bg = if k == active { ACCENT } else { SLATE };
        text_in(c, x, 0, tw, TAB_H - 2, font, t, ON_LIGHT, bg, Align::Center);
        let line = if k == active && focus { TEXT } else { bg };
        c.fill(x, TAB_H - 2, tw, 2, line);
        if (k as i32) < n - 1 {
            c.fill(x + tw, 0, 1, TAB_H, BG);
        }
    }
}

/// Small right-pointing triangle (row marker).
pub fn marker<C: Canvas>(c: &mut C, x: i32, cy: i32, col: u16) {
    for k in 0..4 {
        vline(c, x + k, cy - 3 + k, 7 - 2 * k, col);
    }
}

/// Row label with marker (yellow when selected), filling the label area up to `w`.
pub fn row_label<C: Canvas>(c: &mut C, y: i32, h: i32, w: i32, font: &Font, label: &str, selected: bool) {
    let col = if selected { ACCENT } else { TEXT };
    c.fill(0, y, 8, h, BG);
    marker(c, 8, y + h / 2, col);
    c.fill(12, y, 4, h, BG);
    text_in(c, 16, y, w - 16, h, font, label, col, BG, Align::Left);
}

/// Value box: outlined text field with an optional unit badge at the right. `cursor` =
/// index of a character shown inverted (digit being edited).
#[allow(clippy::too_many_arguments)]
pub fn value_box<C: Canvas>(
    c: &mut C,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    font: &Font,
    text: &str,
    unit: Option<&str>,
    selected: bool,
    cursor: Option<usize>,
) {
    let edge = if selected { ACCENT } else { SLATE };
    outline(c, x, y, w, h, edge);
    let bw = if unit.is_some() { h - 2 } else { 0 };
    // badge
    if let Some(u) = unit {
        let bx = x + w - 1 - bw;
        text_in(c, bx, y + 1, bw, h - 2, font, u, ON_LIGHT, edge, Align::Center);
    }
    // inner text area (inside the outline, left of the badge)
    let (ix, iy, iw, ih) = (x + 1, y + 1, w - 2 - bw, h - 2);
    match cursor {
        None => text_in(c, ix, iy, iw, ih, font, text, TEXT, BG, Align::Center),
        Some(k) => {
            // per character so the cursor cell can be inverted
            let tw = font.text_width(text);
            let tx = ix + (iw - tw) / 2;
            let ty = iy + (ih - font.h as i32) / 2;
            c.fill(ix, iy, iw, ty - iy, BG);
            c.fill(ix, ty + font.h as i32, iw, iy + ih - ty - font.h as i32, BG);
            c.fill(ix, ty, tx - ix, font.h as i32, BG);
            let mut cx = tx;
            for (n, ch) in text.chars().enumerate() {
                let (fg, bg) = if n == k { (ON_LIGHT, ACCENT) } else { (TEXT, BG) };
                let mut b = [0u8; 4];
                cx = draw_text(c, cx, ty, font, ch.encode_utf8(&mut b), fg, bg);
            }
            c.fill(cx, ty, ix + iw - cx, font.h as i32, BG);
        }
    }
}

#[allow(clippy::too_many_arguments)]
/// Option pills (e.g. "Yes" / "No"): the chosen one filled (yellow when the row is
/// selected, else slate), the others outlined.
pub fn pills<C: Canvas>(c: &mut C, x: i32, y: i32, w: i32, h: i32, font: &Font, options: &[&str], chosen: usize, selected: bool) {
    let n = options.len().max(1) as i32;
    let gap = 8;
    let pw = (w - gap * (n - 1)) / n;
    for (k, o) in options.iter().enumerate() {
        let px = x + k as i32 * (pw + gap);
        if k == chosen {
            let fill = if selected { ACCENT } else { SLATE };
            outline(c, px, y, pw, h, fill);
            text_in(c, px + 1, y + 1, pw - 2, h - 2, font, o, ON_LIGHT, fill, Align::Center);
        } else {
            outline(c, px, y, pw, h, DIM);
            text_in(c, px + 1, y + 1, pw - 2, h - 2, font, o, TEXT, BG, Align::Center);
        }
        if k + 1 < options.len() {
            c.fill(px + pw, y, gap, h, BG);
        }
    }
}

#[allow(clippy::too_many_arguments)]
/// Segmented level bar with `steps` segments, the first `level` filled.
pub fn level_bar<C: Canvas>(c: &mut C, x: i32, y: i32, w: i32, h: i32, steps: usize, level: usize, selected: bool) {
    outline(c, x, y, w, h, if selected { ACCENT } else { SLATE });
    let n = steps.max(1) as i32;
    let inner = w - 6;
    c.fill(x + 1, y + 1, w - 2, 2, BG);
    c.fill(x + 1, y + h - 3, w - 2, 2, BG);
    c.fill(x + 1, y + 3, 2, h - 6, BG);
    let on = if selected { ACCENT } else { TEXT };
    let mut px = x + 3;
    for k in 0..n {
        let end = x + 3 + inner * (k + 1) / n;
        let seg = end - px;
        c.fill(px, y + 3, seg - 2, h - 6, if (k as usize) < level { on } else { LINE });
        c.fill(px + seg - 2, y + 3, 2, h - 6, BG);
        px = end;
    }
    c.fill(px, y + 3, x + w - 1 - px, h - 6, BG);
}

/// Thin separator line.
pub fn separator<C: Canvas>(c: &mut C, y: i32) {
    c.fill(0, y, WIDTH, 1, LINE);
}

//! Settings page in the look of the stock menu: tabs (back button, pages), rows with a
//! marker, the setting's name and a widget (Yes/No pills, a value box, a level bar or an
//! "open" button), and info pages without rows.
//!
//! Only rows whose content or selection changed are redrawn, and without blanking; only a
//! page change clears the content area.

use crate::canvas::{Canvas, HEIGHT, WIDTH};
use crate::fonts::{MENU, MENU_BOLD};
use crate::style::{Align, BG, DIM, TAB_H, TEXT, level_bar, pills, row_label, separator, tab_bar, text_in, value_box};

pub const MAX_ROWS: usize = 5;
const ROW_Y: i32 = TAB_H + 4;
const ROW_H: i32 = 36;
const WIDGET_X: i32 = 176;
const WIDGET_W: i32 = WIDTH - WIDGET_X - 8;
const WIDGET_H: i32 = 24;
const FOOT_Y: i32 = HEIGHT - 20;

/// What a row shows at the right.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Widget<'a> {
    /// Yes / No pills
    YesNo(bool),
    /// a value in a box (theme name, tone name, ...)
    Value(&'a str),
    /// level `0..=steps`, e.g. a volume
    Level(usize, usize),
    /// opens a sub page
    Open,
    /// number with unit badge; `Some(k)`: being edited, character `k` is the cursor
    Number(&'a str, &'a str, Option<usize>),
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Item<'a> {
    pub label: &'a str,
    pub widget: Widget<'a>,
}

/// Where the selection is.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Focus {
    Tabs,
    Row(usize),
}

pub struct SettingsScreen {
    /// hashes of what is drawn: tab bar, rows, info block (0 = not drawn)
    tabs_drawn: u32,
    rows_drawn: [u32; MAX_ROWS],
    info_drawn: u32,
    page: Option<usize>,
}

impl Default for SettingsScreen {
    fn default() -> Self {
        Self::new()
    }
}

/// FNV-1a over a few fields; never 0 (= "not drawn").
pub(crate) struct Hash(u32);

impl Hash {
    pub(crate) fn new() -> Self {
        Self(0x811C_9DC5)
    }
    pub(crate) fn bytes(mut self, b: &[u8]) -> Self {
        for &x in b.iter().chain([0xFFu8].iter()) {
            self.0 = (self.0 ^ x as u32).wrapping_mul(0x0100_0193);
        }
        self
    }
    pub(crate) fn num(self, n: usize) -> Self {
        self.bytes(&(n as u32).to_le_bytes())
    }
    pub(crate) fn done(self) -> u32 {
        self.0 | 1
    }
}

fn widget_hash(h: Hash, w: &Widget) -> Hash {
    match w {
        Widget::YesNo(b) => h.num(1).num(*b as usize),
        Widget::Value(s) => h.num(2).bytes(s.as_bytes()),
        Widget::Level(l, n) => h.num(3).num(*l).num(*n),
        Widget::Open => h.num(4),
        Widget::Number(t, u, k) => h.num(5).bytes(t.as_bytes()).bytes(u.as_bytes()).num(k.map_or(0, |k| k + 1)),
    }
}

impl SettingsScreen {
    pub const fn new() -> Self {
        Self { tabs_drawn: 0, rows_drawn: [0; MAX_ROWS], info_drawn: 0, page: None }
    }

    pub fn draw_static<C: Canvas>(&mut self, c: &mut C) {
        *self = Self::new();
        c.fill(0, 0, WIDTH, HEIGHT, BG);
        separator(c, FOOT_Y - 3);
        text_in(c, 6, FOOT_Y, WIDTH - 12, 18, &MENU, "Turn: select   < > \u{21c6}: change   M: page", DIM, BG, Align::Left);
    }

    /// Draws page `tab` of `tabs` with its rows (`items`) or, for a page without rows, the
    /// `info` lines (label, value).
    pub fn draw<C: Canvas>(&mut self, c: &mut C, tabs: &[&str], tab: usize, items: &[Item], info: &[(&str, &str)], focus: Focus) {
        if self.page != Some(tab) {
            // another page: clear the content once
            c.fill(0, TAB_H, WIDTH, FOOT_Y - 3 - TAB_H, BG);
            self.rows_drawn = [0; MAX_ROWS];
            self.info_drawn = 0;
            self.page = Some(tab);
        }
        let th = tabs.iter().fold(Hash::new().num(tab).num((focus == Focus::Tabs) as usize), |h, t| h.bytes(t.as_bytes())).done();
        if th != self.tabs_drawn {
            tab_bar(c, &MENU_BOLD, tabs, tab, focus == Focus::Tabs);
            self.tabs_drawn = th;
        }
        for (k, it) in items.iter().enumerate().take(MAX_ROWS) {
            let y = ROW_Y + k as i32 * ROW_H;
            let sel = focus == Focus::Row(k);
            let h = widget_hash(Hash::new().bytes(it.label.as_bytes()).num(sel as usize), &it.widget).done();
            if self.rows_drawn[k] == h {
                continue;
            }
            self.rows_drawn[k] = h;
            let wy = y + (ROW_H - 1 - WIDGET_H) / 2;
            row_label(c, y, ROW_H - 1, WIDGET_X - 6, &MENU, it.label, sel);
            // gaps around the widget
            c.fill(WIDGET_X - 6, y, 6, ROW_H - 1, BG);
            c.fill(WIDGET_X, y, WIDTH - WIDGET_X, wy - y, BG);
            c.fill(WIDGET_X, wy + WIDGET_H, WIDTH - WIDGET_X, y + ROW_H - 1 - wy - WIDGET_H, BG);
            c.fill(WIDGET_X + WIDGET_W, wy, WIDTH - WIDGET_X - WIDGET_W, WIDGET_H, BG);
            match it.widget {
                Widget::YesNo(b) => pills(c, WIDGET_X, wy, WIDGET_W, WIDGET_H, &MENU, &["Yes", "No"], if b { 0 } else { 1 }, sel),
                Widget::Value(v) => value_box(c, WIDGET_X, wy, WIDGET_W, WIDGET_H, &MENU, v, None, sel, None),
                Widget::Level(l, n) => level_bar(c, WIDGET_X, wy, WIDGET_W, WIDGET_H, n, l, sel),
                Widget::Open => value_box(c, WIDGET_X, wy, WIDGET_W, WIDGET_H, &MENU, "\u{21c6} open", None, sel, None),
                Widget::Number(t, u, k) => {
                    let w = 120;
                    let x = WIDGET_X + WIDGET_W - w;
                    c.fill(WIDGET_X, wy, x - WIDGET_X, WIDGET_H, BG);
                    value_box(c, x, wy, w, WIDGET_H, &MENU, t, Some(u), sel, k)
                }
            }
            separator(c, y + ROW_H - 1);
        }
        if items.is_empty() && !info.is_empty() {
            let ih = info.iter().fold(Hash::new(), |h, (a, b)| h.bytes(a.as_bytes()).bytes(b.as_bytes())).done();
            if ih != self.info_drawn {
                self.info_drawn = ih;
                for (k, (label, value)) in info.iter().enumerate() {
                    let y = ROW_Y + 8 + k as i32 * 26;
                    text_in(c, 16, y, 100, 22, &MENU, label, DIM, BG, Align::Left);
                    text_in(c, 116, y, WIDTH - 124, 22, &MENU, value, TEXT, BG, Align::Left);
                }
            }
        }
    }
}

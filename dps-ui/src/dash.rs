//! "Dashboard" screen after the UI drafts: voltage and current boxes, power
//! bar, trend graph with tabs, four status tiles. One layout, several themes.

use core::fmt::Write;

use dps_core::setpoint::{Editor, Field, Setpoints, field_text};

use crate::canvas::{Canvas, HEIGHT, WIDTH, rgb565};
use crate::font::Font;
use crate::fonts::{LCARS_BIG, LCARS_MED, LCARS_SMALL, NEON_BIG, NEON_MED, NEON_SMALL};
use crate::gfx::*;
use crate::text::{StrBuf, draw_text, draw_text_update, mix};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Style {
    /// thin glowing chamfered outlines
    Neon,
    /// filled rounded bars and pill labels
    Lcars,
}

pub struct Theme {
    pub name: &'static str,
    pub style: Style,
    pub bg: u16,
    pub text: u16,
    pub dim: u16,
    /// voltage box / trace
    pub volt: u16,
    /// current box / trace
    pub amp: u16,
    pub power: u16,
    /// frames of the graph and the tiles
    pub frame: u16,
    /// title bar decoration
    pub accent: u16,
    pub accent2: u16,
    pub ok: u16,
    pub warn: u16,
    pub protect: u16,
    pub grid: u16,
    pub big: &'static Font,
    pub med: &'static Font,
    pub small: &'static Font,
}

pub static THEMES: [Theme; 3] = [
    Theme {
        name: "Neon Cyan",
        style: Style::Neon,
        bg: rgb565(4, 8, 12),
        text: rgb565(200, 240, 250),
        dim: rgb565(70, 120, 140),
        volt: rgb565(60, 225, 255),
        amp: rgb565(255, 210, 30),
        power: rgb565(60, 225, 255),
        frame: rgb565(50, 190, 220),
        accent: rgb565(255, 210, 30),
        accent2: rgb565(255, 210, 30),
        ok: rgb565(40, 230, 90),
        warn: rgb565(255, 70, 60),
        protect: rgb565(255, 210, 30),
        grid: rgb565(18, 52, 64),
        big: &NEON_BIG,
        med: &NEON_MED,
        small: &NEON_SMALL,
    },
    Theme {
        name: "Cyberpunk",
        style: Style::Neon,
        bg: rgb565(6, 8, 20),
        text: rgb565(200, 230, 250),
        dim: rgb565(80, 100, 150),
        volt: rgb565(50, 230, 255),
        amp: rgb565(255, 45, 160),
        power: rgb565(50, 230, 255),
        frame: rgb565(60, 110, 160),
        accent: rgb565(150, 60, 220),
        accent2: rgb565(50, 230, 255),
        ok: rgb565(40, 230, 110),
        warn: rgb565(255, 60, 90),
        protect: rgb565(255, 45, 160),
        grid: rgb565(20, 36, 66),
        big: &NEON_BIG,
        med: &NEON_MED,
        small: &NEON_SMALL,
    },
    Theme {
        name: "LCARS",
        style: Style::Lcars,
        bg: rgb565(0, 0, 0),
        text: rgb565(220, 220, 255),
        dim: rgb565(160, 160, 210),
        volt: rgb565(140, 215, 255),
        amp: rgb565(255, 205, 60),
        power: rgb565(140, 215, 255),
        frame: rgb565(170, 165, 230),
        accent: rgb565(255, 170, 70),
        accent2: rgb565(220, 110, 80),
        ok: rgb565(80, 230, 80),
        warn: rgb565(240, 90, 70),
        protect: rgb565(255, 170, 70),
        grid: rgb565(50, 50, 80),
        big: &LCARS_BIG,
        med: &LCARS_MED,
        small: &LCARS_SMALL,
    },
];

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Tab {
    VI,
    Power,
    Log,
}

/// Trend history: one sample per tick, the last `N` kept.
pub const HIST_N: usize = 120;

pub struct History {
    v: [f32; HIST_N],
    i: [f32; HIST_N],
    len: usize,
    head: usize,
}

impl History {
    pub const fn new() -> Self {
        Self { v: [0.0; HIST_N], i: [0.0; HIST_N], len: 0, head: 0 }
    }

    pub fn push(&mut self, v: f32, i: f32) {
        self.v[self.head] = v;
        self.i[self.head] = i;
        self.head = (self.head + 1) % HIST_N;
        self.len = (self.len + 1).min(HIST_N);
    }

    /// Oldest to newest.
    fn get(&self, k: usize) -> (f32, f32) {
        let idx = (self.head + HIST_N - self.len + k) % HIST_N;
        (self.v[idx], self.i[idx])
    }
}

impl Default for History {
    fn default() -> Self {
        Self::new()
    }
}

/// Everything the dashboard shows.
pub struct DashState<'a> {
    pub v_out: Option<f32>,
    pub i_out: Option<f32>,
    pub sp: Setpoints,
    pub editor: Editor,
    /// values of the selected preset while the editor is in preset mode
    pub preset_view: Option<Setpoints>,
    pub output_on: bool,
    /// "CV", "CC" or "OFF"
    pub mode: &'a str,
    pub v_in: f32,
    pub pd_volts: u32,
    /// tripped protection ("OVP", ...) or a short notice
    pub fault: Option<&'a str>,
    pub temp_c: Option<f32>,
    /// shown top right: wall clock if known, else uptime
    pub clock: (u32, u32, u32),
    pub tab: Tab,
    pub energy_wh: f32,
    pub charge_ah: f32,
    pub on_time_s: u32,
}

// ---------------------------------------------------------------- layout

const TITLE_H: i32 = 21;
const BOX_X: i32 = 3;
const BOX_W: i32 = 154;
const VBOX_Y: i32 = 25;
const BOX_H: i32 = 68;
const IBOX_Y: i32 = VBOX_Y + BOX_H + 4;
const PBOX_Y: i32 = IBOX_Y + BOX_H + 4;
const PBOX_H: i32 = 20;
const GX: i32 = 162;
const GW: i32 = WIDTH - GX - 3;
const TAB_Y: i32 = 25;
const TAB_H: i32 = 17;
const PLOT_X: i32 = 193;
const PLOT_Y: i32 = 52;
const PLOT_W: i32 = HIST_N as i32;
const PLOT_H: i32 = 104;
const TILE_Y: i32 = 192;
const TILE_H: i32 = 46;
const TILES: [(i32, i32); 4] = [(3, 58), (64, 74), (141, 92), (236, 81)];

/// Cache of what is on screen, so `update` only redraws what changed.
pub struct Dash {
    last_v: StrBuf<12>,
    last_i: StrBuf<12>,
    last_p: StrBuf<12>,
    last_tiles: [StrBuf<24>; 4],
    last_clock: StrBuf<16>,
    last_sets: (Setpoints, Editor, Option<Setpoints>),
    /// tab whose header and panel are on screen
    tab: Option<Tab>,
    /// values shown in the log panel (empty: panel not drawn yet)
    last_log: [StrBuf<16>; 4],
    full: bool,
}

impl Default for Dash {
    fn default() -> Self {
        Self::new()
    }
}

impl Dash {
    pub const fn new() -> Self {
        Self {
            last_v: StrBuf::new(),
            last_i: StrBuf::new(),
            last_p: StrBuf::new(),
            last_tiles: [StrBuf::new(), StrBuf::new(), StrBuf::new(), StrBuf::new()],
            last_clock: StrBuf::new(),
            last_sets: (
                Setpoints { v_mv: u32::MAX, i_ma: 0 },
                Editor { field: Field::Voltage, digit: 9, preset_mode: false, preset: 0 },
                None,
            ),
            tab: None,
            last_log: [StrBuf::new(), StrBuf::new(), StrBuf::new(), StrBuf::new()],
            full: true,
        }
    }

    /// Forces a complete redraw at the next `update`.
    pub fn invalidate(&mut self) {
        self.full = true;
    }

    /// Redraws what changed; the trend plot only when `plot` is set (new sample).
    pub fn update<C: Canvas>(&mut self, c: &mut C, t: &Theme, s: &DashState, hist: &History, plot: bool) {
        let mut plot = plot || self.full;
        if self.full {
            self.draw_static(c, t, s.tab);
            *self = Self { full: false, tab: Some(s.tab), ..Self::new() };
        }
        if self.tab != Some(s.tab) {
            // another tab: only the tab headers and the graph panel change
            tabs(c, t, s.tab);
            // inside the panel frame (its chamfered corner reaches x = GX + GW - 4 at PLOT_Y - 2)
            c.fill(GX + 2, PLOT_Y - 2, GW - 6, PLOT_H + 16, t.bg);
            // the plot's bottom labels (one line taller in the LCARS font)
            c.fill(PLOT_X, PLOT_Y + PLOT_H + 2, PLOT_W, t.small.h as i32, t.bg);
            self.tab = Some(s.tab);
            self.last_log = Default::default();
            plot = true;
        }
        // big values
        let mut v = StrBuf::<12>::new();
        match s.v_out {
            Some(x) if x < 9.9995 => { let _ = write!(v, "{x:.3}"); }
            Some(x) => { let _ = write!(v, "{x:.2}"); }
            None => { let _ = write!(v, "-.---"); }
        }
        if v.as_str() != self.last_v.as_str() {
            big_value(c, t, VBOX_Y, v.as_str(), self.last_v.as_str(), "V", t.volt);
            self.last_v = v;
        }
        let mut i = StrBuf::<12>::new();
        match s.i_out {
            Some(x) => { let _ = write!(i, "{x:5.3}"); }
            None => { let _ = write!(i, "-.---"); }
        }
        if i.as_str() != self.last_i.as_str() {
            big_value(c, t, IBOX_Y, i.as_str(), self.last_i.as_str(), "A", t.amp);
            self.last_i = i;
        }
        let mut p = StrBuf::<12>::new();
        match (s.v_out, s.i_out) {
            (Some(a), Some(b)) => { let _ = write!(p, "{:6.2} W", a * b); }
            _ => { let _ = write!(p, "  --- W"); }
        }
        if p.as_str() != self.last_p.as_str() {
            let y = PBOX_Y + (PBOX_H - t.med.h as i32) / 2;
            draw_text_update(c, BOX_X + BOX_W - 8, y, t.med, p.as_str(), self.last_p.as_str(), t.power, t.bg);
            self.last_p = p;
        }
        // setpoints
        let sets = (s.sp, s.editor, s.preset_view);
        if sets != self.last_sets {
            set_line(c, t, VBOX_Y, s, Field::Voltage, t.volt);
            set_line(c, t, IBOX_Y, s, Field::Current, t.amp);
            self.last_sets = sets;
        }
        // clock
        let mut clk = StrBuf::<16>::new();
        let _ = write!(clk, "{:02}:{:02}:{:02}", s.clock.0, s.clock.1, s.clock.2);
        if clk.as_str() != self.last_clock.as_str() {
            draw_text_update(c, WIDTH - 26, 3, t.small, clk.as_str(), self.last_clock.as_str(), t.text, t.bg);
            self.last_clock = clk;
        }
        self.tiles(c, t, s);
        if plot {
            match s.tab {
                Tab::Log => log_panel(c, t, s, &mut self.last_log),
                _ => draw_plot(c, t, hist, s.tab),
            }
        }
    }

    fn draw_static<C: Canvas>(&self, c: &mut C, t: &Theme, tab: Tab) {
        c.fill(0, 0, WIDTH, HEIGHT, t.bg);
        title_bar(c, t);
        boxes(c, t);
        tabs(c, t, tab);
        for (k, title) in ["OUTPUT", "MODE", "INPUT", "PROTECT"].iter().enumerate() {
            tile_frame(c, t, k, title);
        }
    }

    fn tiles<C: Canvas>(&mut self, c: &mut C, t: &Theme, s: &DashState) {
        let mut vals: [StrBuf<24>; 4] = Default::default();
        let _ = write!(vals[0], "{}", if s.output_on { "ON" } else { "OFF" });
        let _ = write!(vals[1], "{}", s.mode);
        let _ = write!(vals[2], "{:.1} V|PD {}V", s.v_in, s.pd_volts);
        let _ = write!(vals[3], "{}", s.fault.unwrap_or("OK"));
        for k in 0..4 {
            if vals[k].as_str() == self.last_tiles[k].as_str() {
                continue;
            }
            let (x, w) = TILES[k];
            let (ix, iy, iw, ih) = (x + 3, TILE_Y + 4 + t.small.h as i32, w - 6, TILE_H - 7 - t.small.h as i32);
            if k == 2 {
                // input tile changes often (20.1 <-> 20.2): update in place, no blanking
                let (vin, pd) = vals[2].as_str().split_once('|').unwrap_or(("", ""));
                let (ovin, opd) = self.last_tiles[2].as_str().split_once('|').unwrap_or(("", ""));
                if pd != opd {
                    draw_text_update(c, x + w - 6, TILE_Y + 3, t.small, pd, opd, t.dim, t.bg);
                }
                let cy = iy + (ih - t.med.h as i32) / 2;
                draw_text_update(c, ix + iw - 6, cy, t.med, vin, ovin, t.text, t.bg);
                self.last_tiles[2] = core::mem::take(&mut vals[2]);
                continue;
            }
            c.fill(ix, iy, iw, ih, t.bg);
            let val = vals[k].as_str();
            let cy = iy + (ih - t.med.h as i32) / 2;
            match k {
                0 => {
                    let col = if s.output_on { t.ok } else { t.dim };
                    icon_power(c, ix + 12, iy + ih / 2, 9, col, t.bg);
                    draw_text(c, ix + 26, cy, t.med, val, col, t.bg);
                }
                1 => {
                    let tw = t.med.text_width(val);
                    draw_text(c, ix + (iw - 12 - tw) / 2, cy, t.med, val, t.text, t.bg);
                    icon_dropdown(c, ix + iw - 13, iy + ih / 2 - 3, 10, t.frame);
                }
                _ => {
                    let tripped = s.fault.is_some();
                    let col = if tripped { t.warn } else { t.protect };
                    icon_shield(c, ix + 4, iy + ih / 2 - 11, 18, col, !tripped);
                    let tw = t.med.text_width(val);
                    draw_text(c, ix + iw - 4 - tw, cy, t.med, val, col, t.bg);
                }
            }
            self.last_tiles[k] = core::mem::take(&mut vals[k]);
        }
    }
}

fn title_bar<C: Canvas>(c: &mut C, t: &Theme) {
    match t.style {
        Style::Neon => {
            for k in 0..3 {
                let x = 4 + k * 8;
                let col = if k == 0 && t.accent != t.accent2 { t.accent } else { t.accent2 };
                fill_convex(c, &[(x + 6, 3), (x + 10, 3), (x + 4, 14), (x, 14)], col);
            }
            draw_text(c, 34, 3, t.med, "LAB POWER SUPPLY", t.volt, t.bg);
            hline(c, 0, TITLE_H - 1, 210, t.accent);
            line(c, 210, TITLE_H - 1, 220, 2, t.accent);
            hline(c, 220, 2, 20, t.frame);
            icon_gear(c, WIDTH - 11, 10, 8, t.volt, t.bg);
        }
        Style::Lcars => {
            fill_round(c, 2, 1, 26, 15, 7, t.accent);
            fill_round(c, 32, 1, 180, 16, 8, t.frame);
            draw_text(c, 42, 1, t.small, "LAB POWER SUPPLY", t.bg, t.frame);
            fill_round(c, 216, 1, 20, 15, 7, t.accent);
            fill_round(c, 2, 18, 60, 4, 2, t.frame);
            fill_round(c, 66, 18, 50, 4, 2, t.frame);
            fill_round(c, 120, 18, 92, 4, 2, t.accent);
            icon_gear(c, WIDTH - 11, 10, 8, t.accent, t.bg);
        }
    }
}

fn boxes<C: Canvas>(c: &mut C, t: &Theme) {
    for (y, h, col, label) in [(VBOX_Y, BOX_H, t.volt, "VOLTAGE"), (IBOX_Y, BOX_H, t.amp, "CURRENT")] {
        match t.style {
            Style::Neon => {
                chamfer_frame(c, BOX_X, y, BOX_W, h, 8, col, Some(mix(col, t.bg, 70)));
                draw_text(c, BOX_X + 6, y + 3, t.small, label, col, t.bg);
            }
            Style::Lcars => {
                fill_round(c, BOX_X, y, 9, h, 4, col);
                round_outline(c, BOX_X + 11, y, BOX_W - 11, h, 8, mix(t.frame, t.bg, 140));
                let w = t.small.text_width(label) + 12;
                fill_round(c, BOX_X + 16, y + 2, w, t.small.h as i32 + 2, 6, col);
                draw_text(c, BOX_X + 22, y + 3, t.small, label, t.bg, col);
            }
        }
    }
    // power bar
    match t.style {
        Style::Neon => {
            chamfer_frame(c, BOX_X, PBOX_Y, BOX_W, PBOX_H, 5, t.power, Some(mix(t.power, t.bg, 70)));
        }
        Style::Lcars => {
            fill_round(c, BOX_X, PBOX_Y, 9, PBOX_H, 4, t.frame);
            round_outline(c, BOX_X + 11, PBOX_Y, BOX_W - 11, PBOX_H, 8, mix(t.frame, t.bg, 140));
        }
    }
    icon_bolt(c, BOX_X + 14, PBOX_Y + 3, 14, t.power);
    draw_text(c, BOX_X + 30, PBOX_Y + (PBOX_H - t.small.h as i32) / 2, t.small, "POWER", t.text, t.bg);
}

fn tabs<C: Canvas>(c: &mut C, t: &Theme, sel: Tab) {
    let w = (GW - 4) / 3;
    for (k, (tab, label)) in [(Tab::VI, "V / I"), (Tab::Power, "P"), (Tab::Log, "LOG")].iter().enumerate() {
        let x = GX + k as i32 * (w + 2);
        let active = *tab == sel;
        let col = if active { t.accent } else { t.frame };
        match t.style {
            Style::Neon => {
                let pts = [(x, TAB_Y), (x + w - 6, TAB_Y), (x + w, TAB_Y + TAB_H), (x + 6, TAB_Y + TAB_H)];
                if active {
                    fill_convex(c, &pts, mix(col, t.bg, 60));
                } else {
                    c.fill(x, TAB_Y, w + 1, TAB_H + 1, t.bg);
                }
                polyline(c, &pts, col);
                let tw = t.small.text_width(label);
                let bg = if active { mix(col, t.bg, 60) } else { t.bg };
                draw_text(c, x + (w - tw) / 2 + 2, TAB_Y + 1, t.small, label, if active { col } else { t.text }, bg);
            }
            Style::Lcars => {
                let bg = if active { t.accent } else { t.frame };
                fill_round(c, x, TAB_Y, w, TAB_H, 8, bg);
                let tw = t.small.text_width(label);
                draw_text(c, x + (w - tw) / 2, TAB_Y, t.small, label, t.bg, bg);
            }
        }
    }
    // graph frame
    match t.style {
        Style::Neon => chamfer_frame(c, GX, PLOT_Y - 6, GW, PLOT_H + 26, 6, t.frame, None),
        Style::Lcars => round_outline(c, GX, PLOT_Y - 6, GW, PLOT_H + 26, 8, t.frame),
    }
}

fn tile_frame<C: Canvas>(c: &mut C, t: &Theme, k: usize, title: &str) {
    let (x, w) = TILES[k];
    let col = if k == 3 { t.protect } else { t.frame };
    match t.style {
        Style::Neon => chamfer_frame(c, x, TILE_Y, w, TILE_H, 6, col, Some(mix(col, t.bg, 60))),
        Style::Lcars => round_outline(c, x, TILE_Y, w, TILE_H, 9, col),
    }
    draw_text(c, x + 6, TILE_Y + 3, t.small, title, col, t.bg);
}

/// Big value right-aligned in a box, unit in the medium font after it. Only changed
/// digits are redrawn (no blanking -> no flicker); the unit only on the first draw.
fn big_value<C: Canvas>(c: &mut C, t: &Theme, y: i32, val: &str, old: &str, unit: &str, col: u16) {
    let uw = t.med.text_width(unit);
    let right = BOX_X + BOX_W - 8;
    // centred between the label and the SET line
    let label_bottom = y + t.small.h as i32 + 3;
    let set_top = y + BOX_H - t.small.h as i32 - 3;
    let vy = label_bottom + (set_top - label_bottom - t.big.h as i32) / 2;
    draw_text_update(c, right - uw - 3, vy, t.big, val, old, col, t.bg);
    if old.is_empty() {
        let uy = vy + t.big.h as i32 - t.med.h as i32;
        draw_text(c, right - uw, uy, t.med, unit, col, t.bg);
    }
}

/// "SET: 03.56 V" with the editable digit highlighted when this field is selected; in
/// preset mode "P3: 12.00 V" (highlighted label) with the values of the selected preset.
fn set_line<C: Canvas>(c: &mut C, t: &Theme, y: i32, s: &DashState, field: Field, col: u16) {
    let ly = y + BOX_H - t.small.h as i32 - 3;
    let x0 = BOX_X + 14;
    let ed = &s.editor;
    let selected = ed.selected(field);
    let (sp, mut x) = match s.preset_view {
        Some(p) => {
            let mut label = StrBuf::<8>::new();
            let _ = write!(label, "P{}", ed.preset + 1);
            c.fill(x0 - 3, ly, 3, t.small.h as i32, col);
            let x = draw_text(c, x0, ly, t.small, label.as_str(), t.bg, col);
            c.fill(x, ly, 3, t.small.h as i32, col);
            (p, draw_text(c, x + 3, ly, t.small, ": ", t.dim, t.bg))
        }
        None => {
            c.fill(x0 - 3, ly, 3, t.small.h as i32, t.bg);
            (s.sp, draw_text(c, x0, ly, t.small, "SET: ", if selected { col } else { t.dim }, t.bg))
        }
    };
    let (text, pos) = field_text(&sp, field);
    for (k, ch) in text.iter().enumerate() {
        let hl = selected && pos[ed.digit] == k;
        let s = [*ch];
        let st = core::str::from_utf8(&s).unwrap_or("?");
        let (fg, bg) = if hl { (t.bg, col) } else { (t.text, t.bg) };
        if hl {
            c.fill(x, ly, t.small.text_width(st), t.small.h as i32, bg);
        }
        x = draw_text(c, x, ly, t.small, st, fg, bg);
    }
    let x = draw_text(c, x, ly, t.small, if field == Field::Voltage { " V" } else { " A" }, t.dim, t.bg);
    // clear what a longer previous line may have left (box inner edge)
    let end = BOX_X + BOX_W - 10;
    if x < end {
        c.fill(x, ly, end - x, t.small.h as i32, t.bg);
    }
}

/// Trend plot, drawn column by column (no flicker).
fn draw_plot<C: Canvas>(c: &mut C, t: &Theme, h: &History, tab: Tab) {
    // scales: next "nice" full scale above the maximum
    let nice = |m: f32| -> f32 {
        for s in [0.1f32, 0.2, 0.5, 1.0, 2.0, 5.0, 10.0, 15.0, 20.0, 30.0, 50.0, 100.0, 150.0] {
            if m <= s {
                return s;
            }
        }
        200.0
    };
    let (mut vmax, mut imax) = (0.0f32, 0.0f32);
    for k in 0..h.len {
        let (v, i) = h.get(k);
        let y = if tab == Tab::Power { v * i } else { v };
        vmax = vmax.max(y);
        imax = imax.max(i);
    }
    let vs = nice(vmax);
    let is = nice(imax);
    // axis labels (left: voltage or power scale)
    let mut top = StrBuf::<8>::new();
    let _ = write!(top, "{}{}", vs, if tab == Tab::Power { "W" } else { "V" });
    c.fill(GX + 2, PLOT_Y - 2, PLOT_X - GX - 3, PLOT_H + 4, t.bg);
    draw_text(c, GX + 3, PLOT_Y - 2, t.small, top.as_str(), t.dim, t.bg);
    draw_text(c, GX + 3, PLOT_Y + PLOT_H - t.small.h as i32, t.small, "0", t.dim, t.bg);
    let ly = PLOT_Y + PLOT_H + 2;
    c.fill(PLOT_X, ly, PLOT_W, t.small.h as i32, t.bg);
    draw_text(c, PLOT_X, ly, t.small, "-60s", t.dim, t.bg);
    let mut cur = StrBuf::<8>::new();
    if tab == Tab::VI {
        let _ = write!(cur, "{}A", is);
    }
    let cw = t.small.text_width(cur.as_str());
    draw_text(c, PLOT_X + PLOT_W - cw, ly, t.small, cur.as_str(), t.amp, t.bg);

    let ph = PLOT_H;
    let to_y = |x: f32, s: f32| -> i32 { ph - 1 - ((x / s).clamp(0.0, 1.0) * (ph - 1) as f32) as i32 };
    let mut prev: Option<(i32, i32)> = None;
    for col in 0..PLOT_W {
        let k = col as usize;
        let have = k + h.len >= HIST_N; // right-aligned: newest sample at the right edge
        let sample = if have { Some(h.get(k + h.len - HIST_N)) } else { None };
        let (ya, yb) = match sample {
            Some((v, i)) => {
                let a = if tab == Tab::Power { to_y(v * i, vs) } else { to_y(v, vs) };
                let b = if tab == Tab::VI { to_y(i, is) } else { -10 };
                (a, b)
            }
            None => (-10, -10),
        };
        // vertical joins only between real samples (the empty columns before the first
        // sample must not drag a line in from their off-plot placeholder)
        let (pa, pb) = prev.unwrap_or((ya, yb));
        let (a0, a1) = (pa.min(ya), pa.max(ya));
        let (b0, b1) = (pb.min(yb), pb.max(yb));
        prev = sample.map(|_| (ya, yb));
        let grid_col = col % 20 == 0;
        let line_a = if tab == Tab::Power { t.power } else { t.volt };
        let pixels = (0..ph).map(|y| {
            if sample.is_some() && y >= a0 && y <= a1 {
                line_a
            } else if sample.is_some() && tab == Tab::VI && y >= b0 && y <= b1 {
                t.amp
            } else if grid_col || y % 26 == 0 {
                t.grid
            } else {
                t.bg
            }
        });
        c.blit(PLOT_X + col, PLOT_Y, 1, ph, pixels);
    }
}

/// Charge, energy, on time and temperature. The panel area is cleared on the tab change;
/// here the labels are drawn once and the values updated in place (no blanking).
fn log_panel<C: Canvas>(c: &mut C, t: &Theme, s: &DashState, last: &mut [StrBuf<16>; 4]) {
    let lines: [(&str, StrBuf<16>); 4] = {
        // five significant digits, so the text never grows into the label
        let sig5 = |buf: &mut StrBuf<16>, x: f32, unit: &str| {
            let d = if x < 10.0 { 4 } else if x < 100.0 { 3 } else if x < 1000.0 { 2 } else if x < 10000.0 { 1 } else { 0 };
            let _ = write!(buf, "{x:.d$} {unit}");
        };
        let mut a = StrBuf::new();
        sig5(&mut a, s.charge_ah, "Ah");
        let mut b = StrBuf::new();
        sig5(&mut b, s.energy_wh, "Wh");
        let mut d = StrBuf::new();
        let _ = write!(d, "{:02}:{:02}:{:02}", s.on_time_s / 3600, s.on_time_s / 60 % 60, s.on_time_s % 60);
        let mut e = StrBuf::new();
        match s.temp_c {
            Some(x) => { let _ = write!(e, "{x:.1} C"); }
            None => { let _ = write!(e, "--"); }
        }
        [("CHARGE", a), ("ENERGY", b), ("ON TIME", d), ("TEMP", e)]
    };
    for (k, (label, val)) in lines.into_iter().enumerate() {
        let y = PLOT_Y + k as i32 * 26;
        let old = &mut last[k];
        if old.as_str().is_empty() {
            draw_text(c, GX + 8, y, t.small, label, t.dim, t.bg);
        }
        if val.as_str() != old.as_str() {
            draw_text_update(c, GX + GW - 8, y + 4, t.med, val.as_str(), old.as_str(), t.text, t.bg);
            *old = val;
        }
    }
}

//! Host-side screen simulator: renders the screens with sample data into PPM files.
//! `cargo sim <out-prefix>` writes `<prefix>_diag.ppm` and `<prefix>_meas.ppm`.

use std::io::Write;

use dps_core::meas::convert;
use dps_core::stock::StockSettings;
use dps_ui::Canvas;
use dps_ui::canvas::{HEIGHT, WIDTH};
use dps_ui::diag::Diag;
use dps_core::setpoint::{Editor, Setpoints};
use dps_ui::meas::{MeasScreen, OutputState};

struct Framebuffer(Vec<u16>);

/// Counts pixel writes.
struct Counter<'a> {
    fb: &'a mut Framebuffer,
    writes: usize,
}

impl Canvas for Counter<'_> {
    fn fill(&mut self, x: i32, y: i32, w: i32, h: i32, color: u16) {
        self.writes += (w.max(0) * h.max(0)) as usize;
        self.fb.fill(x, y, w, h, color);
    }
    fn blit<I: Iterator<Item = u16>>(&mut self, x: i32, y: i32, w: i32, h: i32, pixels: I) {
        self.writes += (w.max(0) * h.max(0)) as usize;
        self.fb.blit(x, y, w, h, pixels);
    }
}

/// Records which pixels a drawing call touches (to check partial redraws).
struct Tracker<'a> {
    fb: &'a mut Framebuffer,
    touched: Vec<bool>,
}

impl Canvas for Tracker<'_> {
    fn fill(&mut self, x: i32, y: i32, w: i32, h: i32, color: u16) {
        for yy in y.max(0)..(y + h).min(HEIGHT) {
            for xx in x.max(0)..(x + w).min(WIDTH) {
                self.touched[(yy * WIDTH + xx) as usize] = true;
            }
        }
        self.fb.fill(x, y, w, h, color);
    }
    fn blit<I: Iterator<Item = u16>>(&mut self, x: i32, y: i32, w: i32, h: i32, pixels: I) {
        for yy in y.max(0)..(y + h).min(HEIGHT) {
            for xx in x.max(0)..(x + w).min(WIDTH) {
                self.touched[(yy * WIDTH + xx) as usize] = true;
            }
        }
        self.fb.blit(x, y, w, h, pixels);
    }
}

impl Framebuffer {
    fn new() -> Self {
        Self(vec![0; (WIDTH * HEIGHT) as usize])
    }

    fn save(&self, path: &str) -> std::io::Result<()> {
        let mut f = std::fs::File::create(path)?;
        write!(f, "P6\n{WIDTH} {HEIGHT}\n255\n")?;
        for p in &self.0 {
            f.write_all(&[((p >> 11) << 3) as u8, (((p >> 5) & 63) << 2) as u8, ((p & 31) << 3) as u8])?;
        }
        println!("{path}");
        Ok(())
    }
}

/// The real LCD driver does not clip: report calls outside the screen or with an empty
/// or negative size (zero size fills are skipped by the driver, but not blits).
fn check_bounds(what: &str, x: i32, y: i32, w: i32, h: i32) {
    let bad = x < 0 || y < 0 || x + w > WIDTH || y + h > HEIGHT || (what == "blit" && (w <= 0 || h <= 0));
    if bad && (w > 0 && h > 0 || what == "blit") {
        println!("OUT OF BOUNDS {what}({x}, {y}, {w}, {h})\n{}", std::backtrace::Backtrace::force_capture().to_string().lines().filter(|l| l.contains("dps_ui::") && !l.contains("check_bounds")).take(3).collect::<Vec<_>>().join("\n"));
    }
}

impl Canvas for Framebuffer {
    fn fill(&mut self, x: i32, y: i32, w: i32, h: i32, color: u16) {
        check_bounds("fill", x, y, w, h);
        for j in y.max(0)..(y + h).min(HEIGHT) {
            for i in x.max(0)..(x + w).min(WIDTH) {
                self.0[(j * WIDTH + i) as usize] = color;
            }
        }
    }

    fn blit<I: Iterator<Item = u16>>(&mut self, x: i32, y: i32, w: i32, h: i32, mut pixels: I) {
        check_bounds("blit", x, y, w, h);
        for j in y..y + h {
            for i in x..x + w {
                let p = pixels.next().expect("blit: not enough pixels");
                if (0..WIDTH).contains(&i) && (0..HEIGHT).contains(&j) {
                    self.0[(j * WIDTH + i) as usize] = p;
                }
            }
        }
        assert!(pixels.next().is_none(), "blit: too many pixels");
    }
}

fn main() -> std::io::Result<()> {
    let prefix = std::env::args().nth(1).unwrap_or_else(|| "sim".into());
    let pins = [0.843, 0.0, 0.169, 1.606, 0.158];

    let mut fb = Framebuffer::new();
    let diag = Diag {
        key_labels: &["HOME", "M", "<", ">", "⇆", "RUN", "VBUS"],
        adc_labels: &["PA0", "PA2", "PA3", "PA4", "PB1"],
    };
    diag.draw_static(&mut fb);
    diag.draw_keys(&mut fb, 0b100010);
    diag.draw_encoder(&mut fb, -21, -42, 0b10);
    diag.draw_adc(&mut fb, &pins.map(|v| (v * 1000.0) as u32));
    diag.draw_uptime(&mut fb, 42);
    fb.save(&format!("{prefix}_diag.ppm"))?;

    let page = include_bytes!("../../dps-core/testdata/stock_settings_page.bin");
    let settings = StockSettings::parse(page).ok();
    let mut fb = Framebuffer::new();
    let screen = MeasScreen;
    screen.draw_static(&mut fb, settings.as_ref().map(|s| &s.limits));
    let sp = settings.as_ref().map_or(Setpoints { v_mv: 0, i_ma: 0 }, |s| Setpoints::from_float(s.v_set, s.i_set));
    let mut ed = Editor::default();
    ed.switch_field(); // show the current field selected
    screen.draw_setpoints(&mut fb, &sp, &ed, None);
    let pins_on = [1.408, 0.0917, 0.1708, 1.62, 3.299];
    let m = convert(&pins_on, settings.as_ref().map(|s| &s.calibration), 1.0);
    screen.draw_values(&mut fb, &m, m.v_out, m.i_out);
    screen.draw_output(&mut fb, OutputState::On(Some("CV")));
    screen.draw_status(&mut fb, Some(26.8), 200);
    fb.save(&format!("{prefix}_meas.ppm"))?;
    // classic screen in preset mode
    let mut ped = Editor::default();
    ped.rotate();
    ped.rotate();
    ped.preset = 2;
    screen.draw_setpoints(&mut fb, &sp, &ped, Some(Setpoints { v_mv: 12000, i_ma: 2500 }));
    screen.draw_output(&mut fb, OutputState::Notice("USB ground: CC unsafe"));
    fb.save(&format!("{prefix}_meas_preset.ppm"))?;

    // preset page, P2 selected, its current being edited
    let presets = [
        Setpoints { v_mv: 3300, i_ma: 500 },
        Setpoints { v_mv: 5000, i_ma: 1000 },
        Setpoints { v_mv: 12000, i_ma: 2500 },
        Setpoints { v_mv: 15000, i_ma: 1000 },
        Setpoints { v_mv: 24000, i_ma: 3000 },
        Setpoints { v_mv: 30000, i_ma: 5100 },
    ];
    let mut fb = Framebuffer::new();
    let mut ps = dps_ui::presets::PresetScreen::new();
    ps.draw_static(&mut fb);
    let mut ped = Editor::default();
    ped.switch_field();
    ped.digit = 1;
    ps.draw_rows(&mut fb, &presets, 1, Some(&ped));
    fb.save(&format!("{prefix}_presets.ppm"))?;

    {
        use dps_ui::settings::{Focus, Item, SettingsScreen, Widget};
        let tabs = ["Power", "Output", "Sound", "System", "About"];
        let pages: [(&[Item], &[(&str, &str)], Focus); 5] = [
            (
                &[
                    Item { label: "Over voltage", widget: Widget::Number("30.00", "V", None) },
                    Item { label: "Over current", widget: Widget::Number("5.100", "A", Some(2)) },
                    Item { label: "Over power", widget: Widget::Number("150.00", "W", None) },
                    Item { label: "Over temperature", widget: Widget::Number("80", "\u{b0}C", None) },
                    Item { label: "Under voltage", widget: Widget::Number("05.00", "V", None) },
                ],
                &[],
                Focus::Row(1),
            ),
            (
                &[
                    Item { label: "RUN key switches on", widget: Widget::YesNo(true) },
                    Item { label: "USB switches on", widget: Widget::YesNo(false) },
                    Item { label: "USB switches off", widget: Widget::YesNo(true) },
                    Item { label: "Presets", widget: Widget::Open },
                ],
                &[],
                Focus::Row(1),
            ),
            (
                &[
                    Item { label: "Volume", widget: Widget::Level(5, 9) },
                    Item { label: "Key click", widget: Widget::Level(2, 9) },
                    Item { label: "Alarm tone", widget: Widget::Value("Siren") },
                    Item { label: "Alarm volume", widget: Widget::Level(6, 9) },
                ],
                &[],
                Focus::Row(2),
            ),
            (
                &[
                    Item { label: "Display theme", widget: Widget::Value("Neon Cyan") },
                    Item { label: "Brightness", widget: Widget::Level(10, 14) },
                    Item { label: "Auto off", widget: Widget::Value("5 min") },
                    Item { label: "Diagnostics", widget: Widget::Open },
                ],
                &[],
                Focus::Tabs,
            ),
            (
                &[],
                &[
                    ("Firmware", "DPS-150 open fw 0.1.0"),
                    ("Serial", "0195210E7478000005103704"),
                    ("USB", "1209:0001  SCPI"),
                    ("Calibration", "user, 20 V input (own)"),
                    ("Input", "20.1 V  (USB-PD 20 V)"),
                ],
                Focus::Tabs,
            ),
        ];
        for (n, (items, info, focus)) in pages.iter().enumerate() {
            let mut fb = Framebuffer::new();
            let mut st = SettingsScreen::new();
            st.draw_static(&mut fb);
            st.draw(&mut fb, &tabs, n, items, info, *focus);
            fb.save(&format!("{prefix}_settings{n}.ppm"))?;
        }
    }

    // dashboard themes with data like the drafts
    let mut hist = dps_ui::dash::History::new();
    for k in 0..dps_ui::dash::HIST_N {
        let ramp = (k as f32 / 30.0).min(1.0);
        hist.push(11.6 + 0.4 * ramp, 0.42 + 0.12 * ramp);
    }
    let mut ed = Editor::default();
    ed.digit = 1;
    let state = dps_ui::dash::DashState {
        v_out: Some(12.0),
        i_out: Some(0.542),
        sp: Setpoints { v_mv: 12000, i_ma: 1000 },
        editor: ed,
        preset_view: None,
        output_on: true,
        mode: "CV",
        v_in: 20.12,
        pd_volts: 20,
        fault: None,
        temp_c: Some(27.4),
        clock: (14, 37, 25),
        tab: dps_ui::dash::Tab::VI,
        energy_wh: 0.0,
        charge_ah: 0.0,
        on_time_s: 0,
    };
    for (n, theme) in dps_ui::dash::THEMES.iter().enumerate() {
        let mut fb = Framebuffer::new();
        let mut dash = dps_ui::dash::Dash::new();
        dash.update(&mut fb, theme, &state, &hist, true);
        fb.save(&format!("{prefix}_theme{n}.ppm"))?;
    }
    // right after the start: only a few samples
    let mut few = dps_ui::dash::History::new();
    for _ in 0..5 {
        few.push(0.014, 0.0);
    }
    let mut fb = Framebuffer::new();
    let mut dash = dps_ui::dash::Dash::new();
    dash.update(&mut fb, &dps_ui::dash::THEMES[0], &state, &few, true);
    fb.save(&format!("{prefix}_theme0_start.ppm"))?;
    // tab change on the dashboard: which part of the screen is redrawn?
    {
        let mut fb = Framebuffer::new();
        let mut dash = dps_ui::dash::Dash::new();
        dash.update(&mut fb, &dps_ui::dash::THEMES[0], &state, &hist, true);
        dash.update(&mut fb, &dps_ui::dash::THEMES[0], &state, &hist, false);
        let st2 = dps_ui::dash::DashState { tab: dps_ui::dash::Tab::Log, ..state };
        let mut tr = Tracker { fb: &mut fb, touched: vec![false; (WIDTH * HEIGHT) as usize] };
        dash.update(&mut tr, &dps_ui::dash::THEMES[0], &st2, &hist, true);
        let (mut x0, mut y0, mut x1, mut y1, mut n) = (WIDTH, HEIGHT, 0, 0, 0);
        for (k, t) in tr.touched.iter().enumerate() {
            if *t {
                let (x, y) = (k as i32 % WIDTH, k as i32 / WIDTH);
                (x0, y0, x1, y1, n) = (x0.min(x), y0.min(y), x1.max(x), y1.max(y), n + 1);
            }
        }
        println!("tab change redraws {n} pixels in x {x0}..{x1}, y {y0}..{y1}");
        // next log update with new counter values: only changed glyphs
        let st3 = dps_ui::dash::DashState { energy_wh: 0.0123, charge_ah: 0.0021, on_time_s: 75, ..st2 };
        let mut tr = Tracker { fb: &mut fb, touched: vec![false; (WIDTH * HEIGHT) as usize] };
        dash.update(&mut tr, &dps_ui::dash::THEMES[0], &st3, &hist, true);
        let n = tr.touched.iter().filter(|t| **t).count();
        println!("log update redraws {n} pixels");
        fb.save(&format!("{prefix}_theme0_log.ppm"))?;
    }
    // pixel writes of a tab change per theme (each write is SPI traffic on the device)
    for (n, theme) in dps_ui::dash::THEMES.iter().enumerate() {
        let mut fb = Framebuffer::new();
        let mut dash = dps_ui::dash::Dash::new();
        dash.update(&mut fb, theme, &state, &hist, true);
        let st2 = dps_ui::dash::DashState { tab: dps_ui::dash::Tab::Log, ..state };
        let mut cnt = Counter { fb: &mut fb, writes: 0 };
        dash.update(&mut cnt, theme, &st2, &hist, false);
        println!("theme {n}: tab change writes {} pixels", cnt.writes);
    }
    // tab switching vs. a fresh full drawing of the same tab, for every theme
    {
        use dps_ui::dash::Tab;
        for (n, theme) in dps_ui::dash::THEMES.iter().enumerate() {
            let mut fb = Framebuffer::new();
            let mut dash = dps_ui::dash::Dash::new();
            dash.update(&mut fb, theme, &state, &hist, true);
            for tab in [Tab::Power, Tab::Log, Tab::VI, Tab::Log, Tab::Power, Tab::VI] {
                let st = dps_ui::dash::DashState { tab, ..state };
                dash.update(&mut fb, theme, &st, &hist, false);
                let mut fresh = Framebuffer::new();
                dps_ui::dash::Dash::new().update(&mut fresh, theme, &st, &hist, true);
                let diff: Vec<usize> = (0..fb.0.len()).filter(|&k| fb.0[k] != fresh.0[k]).collect();
                if !diff.is_empty() {
                    let xs = diff.iter().map(|k| *k as i32 % WIDTH);
                    let ys = diff.iter().map(|k| *k as i32 / WIDTH);
                    println!(
                        "theme {n} -> {tab:?}: {} pixels differ, x {}..{}, y {}..{}",
                        diff.len(),
                        xs.clone().min().unwrap(),
                        xs.max().unwrap(),
                        ys.clone().min().unwrap(),
                        ys.max().unwrap()
                    );
                    fb.save(&format!("{prefix}_artifact_{n}_{tab:?}.ppm"))?;
                }
            }
        }
    }
    // editor rotation V -> I -> preset -> V vs. fresh drawings
    {
        let presets_view = Setpoints { v_mv: 3300, i_ma: 500 };
        for (n, theme) in dps_ui::dash::THEMES.iter().enumerate() {
            let mut fb = Framebuffer::new();
            let mut dash = dps_ui::dash::Dash::new();
            let mut ed = Editor::default();
            dash.update(&mut fb, theme, &state, &hist, true);
            for step in 0..6 {
                ed.rotate();
                let st = dps_ui::dash::DashState { editor: ed, preset_view: ed.preset_mode.then_some(presets_view), ..state };
                dash.update(&mut fb, theme, &st, &hist, false);
                let mut fresh = Framebuffer::new();
                dps_ui::dash::Dash::new().update(&mut fresh, theme, &st, &hist, true);
                let diff: Vec<usize> = (0..fb.0.len()).filter(|&k| fb.0[k] != fresh.0[k]).collect();
                if !diff.is_empty() {
                    let xs = diff.iter().map(|k| *k as i32 % WIDTH);
                    let ys = diff.iter().map(|k| *k as i32 / WIDTH);
                    println!("theme {n} rotate {step}: {} pixels differ, x {}..{}, y {}..{}", diff.len(),
                        xs.clone().min().unwrap(), xs.max().unwrap(), ys.clone().min().unwrap(), ys.max().unwrap());
                    fb.save(&format!("{prefix}_rot_{n}_{step}.ppm"))?;
                }
            }
        }
        // classic screen
        let screen = MeasScreen;
        let mut fb = Framebuffer::new();
        screen.draw_static(&mut fb, None);
        let mut ed = Editor::default();
        let sp = Setpoints { v_mv: 12000, i_ma: 1000 };
        screen.draw_setpoints(&mut fb, &sp, &ed, None);
        for step in 0..6 {
            ed.rotate();
            let view = ed.preset_mode.then_some(presets_view);
            screen.draw_setpoints(&mut fb, &sp, &ed, view);
            let mut fresh = Framebuffer::new();
            screen.draw_static(&mut fresh, None);
            screen.draw_setpoints(&mut fresh, &sp, &ed, view);
            let diff = (0..fb.0.len()).filter(|&k| fb.0[k] != fresh.0[k]).count();
            if diff > 0 {
                println!("classic rotate {step}: {diff} pixels differ");
            }
        }
    }
    {
        let st = dps_ui::dash::DashState { fault: Some("USB"), ..state };
        let mut fb = Framebuffer::new();
        dps_ui::dash::Dash::new().update(&mut fb, &dps_ui::dash::THEMES[2], &st, &hist, true);
        fb.save(&format!("{prefix}_theme2_notice.ppm"))?;
    }
    // first theme in preset mode
    let mut ped = Editor::default();
    ped.rotate();
    ped.rotate();
    ped.preset = 2;
    let state = dps_ui::dash::DashState { editor: ped, preset_view: Some(presets[2]), ..state };
    let mut fb = Framebuffer::new();
    let mut dash = dps_ui::dash::Dash::new();
    dash.update(&mut fb, &dps_ui::dash::THEMES[0], &state, &hist, true);
    fb.save(&format!("{prefix}_theme0_preset.ppm"))?;
    Ok(())
}

//! Replacement firmware for the FNIRSI DPS-150 (AT32F415CCT7).
//!
//! Runs from 0x08007800 behind the stock MSC bootloader.
//!
//! Main screen: measured output, editable setpoints (like stock: `⇆` selects U/I,
//! `<`/`>` the digit, the encoder changes it), RUN switches the output (feature `power`).
//! "M" toggles the diagnostics screen (keys, encoder, pin voltages, `<`/`>` = PD request).
//! Calibration, initial setpoints and protection limits come from the stock settings
//! page, which is only read.
#![no_std]
#![no_main]

mod adc;
mod board;
mod bootloader;
mod buzzer;
mod clock;
mod flash;
mod lcd;
mod usb;
#[cfg(feature = "power")]
mod power;

use at32f4xx_pac::at32f415 as pac;
use cortex_m_rt::entry;
use defmt_rtt as _;
use panic_probe as _;

use board::{Key, PdVoltage};
use dps_core::calib::{VIN_LEVELS, VoltCal, vin_level};
use dps_core::input::Debouncer;
use dps_core::limits::LIMIT_ITEMS;
use dps_core::meas::{Smooth, convert};
use dps_core::protect::ntc_celsius;
use dps_core::config::{self, Config, OutputPolicy, Sound, VOLUME_STEPS, ui_from_flags, ui_to_flags, volume_index};
use dps_core::scpi::{self, CalItem, Command, Perm};
use dps_core::setpoint::{Editor, Field, N_PRESETS, Setpoints};
use dps_core::stock::{self, StockSettings};
use dps_ui::diag::Diag;
use dps_ui::meas::{MeasScreen, OutputState};
use dps_ui::presets::PresetScreen;
use dps_ui::settings::{Focus, Item, SettingsScreen, Widget};
use dps_ui::dash::{Dash, DashState, History, THEMES, Tab};

// Runs before RAM init: the bootloader may leave SysTick and NVIC interrupts armed while
// VTOR still points at its own table. Mask everything, then switch VTOR to ours.
core::arch::global_asm!(
    ".section .text.__pre_init,\"ax\"",
    ".global __pre_init",
    ".type __pre_init,%function",
    ".thumb_func",
    "__pre_init:",
    "cpsid i",
    "ldr r0, =0xE000E010", // SYST_CSR = 0
    "movs r1, #0",
    "str r1, [r0]",
    "ldr r0, =0xE000ED04", // ICSR: PENDSTCLR
    "ldr r1, =0x02000000",
    "str r1, [r0]",
    "ldr r1, =0xFFFFFFFF",
    "ldr r0, =0xE000E180", // NVIC_ICER0..2
    "str r1, [r0]",
    "str r1, [r0, #4]",
    "str r1, [r0, #8]",
    "ldr r0, =0xE000E280", // NVIC_ICPR0..2
    "str r1, [r0]",
    "str r1, [r0, #4]",
    "str r1, [r0, #8]",
    "ldr r0, =0xE000ED08", // VTOR
    "ldr r1, =__vector_table",
    "str r1, [r0]",
    "dsb",
    "isb",
    "bx lr",
);

/// PB1 with the output on: above this level the supply regulates voltage (CV), below it
/// current (CC). Confirmed: 3.30 V in CV without load, CC shown with a short (DMM in A range).
const PB1_CV_THRESHOLD: f32 = 2.8;
/// U/I are stored once they stayed unchanged this long (encoder turns come in bursts)
const SP_SAVE_DELAY_MS: u32 = 2000;
/// Selectable auto-off times in minutes (0 = never) and their labels.
const AUTO_OFF_STEPS: [(u16, &str); 8] =
    [(0, "Never"), (1, "1 min"), (2, "2 min"), (5, "5 min"), (10, "10 min"), (15, "15 min"), (30, "30 min"), (60, "60 min")];

/// Index of the `AUTO_OFF_STEPS` entry closest to `min`.
fn auto_off_index(min: u16) -> usize {
    (0..AUTO_OFF_STEPS.len()).min_by_key(|&k| (AUTO_OFF_STEPS[k].0 as i32 - min as i32).abs()).unwrap_or(0)
}

/// The stock settings/calibration page, read-only.
fn stock_settings() -> Option<StockSettings> {
    let page = unsafe { core::slice::from_raw_parts(stock::PAGE_ADDR as *const u8, stock::PAGE_LEN) };
    match StockSettings::parse(page) {
        Ok(s) => {
            defmt::info!("stock settings: Vset {} V, Iset {} A, boot flag {}", s.v_set, s.i_set, s.boot_flag);
            Some(s)
        }
        Err(e) => {
            defmt::warn!("stock settings page unusable: {}", defmt::Debug2Format(&e));
            None
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Screen {
    Main,
    Diag,
    Settings,
    Presets,
}

/// Built-in sounds.
mod sounds {
    use dps_core::melody::Note;
    const fn n(hz: u16, ms: u16) -> Note {
        Note { hz, ms }
    }
    pub const STARTUP: [Note; 3] = [n(1319, 70), n(1568, 70), n(2093, 110)]; // E6 G6 C7
    pub const CLICK: [Note; 1] = [n(2000, 20)];
    /// Alarm tones for protection trips (name, melody), selectable in the settings.
    pub const ALARMS: [(&str, &[Note]); 5] = [
        ("Triple", &[n(2637, 140), n(0, 60), n(2637, 140), n(0, 60), n(2637, 140), n(1976, 400)]), // E7 E7 E7 B6
        ("Siren", &[n(1400, 200), n(1900, 200), n(1400, 200), n(1900, 200), n(1400, 200), n(1900, 300)]),
        ("Chime", &[n(2093, 160), n(1568, 160), n(1319, 160), n(1047, 450)]), // C7 G6 E6 C6
        ("Beeps", &[n(3000, 70), n(0, 60), n(3000, 70), n(0, 60), n(3000, 70), n(0, 60), n(3000, 70), n(0, 60), n(3000, 70)]),
        ("Long", &[n(2500, 1000)]),
    ];
    /// short attention tone for notices
    #[cfg_attr(not(feature = "power"), allow(dead_code))]
    pub const NOTICE: [Note; 2] = [n(1760, 70), n(1760, 70)];
    /// preset loaded
    pub const LOADED: [Note; 2] = [n(1568, 50), n(2093, 80)]; // G6 C7
    #[cfg_attr(not(feature = "power"), allow(dead_code))]
    pub const REFUSED: [Note; 2] = [n(880, 150), n(587, 300)];
}

/// Next/previous entry of `VOLUME_STEPS` from `v`. `dir` > 0 steps up (with `wrap`: from
/// the top back to 0), < 0 steps down (stops at 0).
fn step_volume(v: u8, dir: i32, wrap: bool) -> u8 {
    if dir > 0 {
        VOLUME_STEPS.iter().copied().find(|&s| s > v).unwrap_or(if wrap { 0 } else { v })
    } else {
        VOLUME_STEPS.iter().copied().rev().find(|&s| s < v).unwrap_or(0)
    }
}

/// Settings pages and their number of rows.
const SETTING_TABS: [&str; 5] = ["Power", "Output", "Sound", "System", "About"];
const SETTING_ROWS: [usize; 5] = [5, 5, 4, 4, 0];
/// Backlight levels (like the stock menu: 14).
const BRIGHTNESS_MAX: u8 = 14;

/// `ui` value of the plain (pre-dashboard) screen; the dashboard themes come first.
const CLASSIC: u8 = THEMES.len() as u8;

fn key(mask: u32, k: Key) -> bool {
    mask & (1 << k as u32) != 0
}

#[entry]
fn main() -> ! {
    let dp = pac::Peripherals::take().unwrap();
    let cp = cortex_m::Peripherals::take().unwrap();

    board::power_stage_off(&dp.CRM); // before anything else
    clock::init(&dp.CRM, &dp.FLASH);
    clock::start_tick(cp.SYST);
    unsafe { cortex_m::interrupt::enable() };
    defmt::info!("DPS-150 open fw: clocks up, power stage off");

    board::init(board::BoardPeripherals { crm: &dp.CRM, iomux: &dp.IOMUX, exint: &dp.EXINT, tmr4: &dp.TMR4 });
    adc::start(adc::AdcPeripherals {
        crm: &dp.CRM,
        adc: &dp.ADC1,
        dma: &dp.DMA1,
        tmr1: &dp.TMR1,
        gpioa: &dp.GPIOA,
        gpiob: &dp.GPIOB,
    });

    let settings = stock_settings();
    let stock_cal = settings.as_ref().map(|s| s.calibration);
    let mut limits = settings.as_ref().map(|s| s.limits);
    let mut brightness: u8 = 10;
    let mut sp = settings.as_ref().map_or(Setpoints { v_mv: 0, i_ma: 0 }, |s| Setpoints::from_float(s.v_set, s.i_set));
    // base calibration (stock page or our record) and voltage calibrations per input level;
    // `calibration` is the effective one for the present input level `cal_level`
    let mut cal_base = stock_cal;
    let mut vin_cal: [Option<VoltCal>; 4] = [None; 4];
    let mut cal_level: Option<usize> = None;
    let mut level_cand: (Option<usize>, u8) = (None, 0);
    let mut calibration = stock_cal;
    // our own record (calibration + settings) overrides the stock page
    let mut cal_user = false;
    let mut policy = OutputPolicy::default();
    // 0..THEMES.len()-1 = dashboard themes, CLASSIC = the plain screen (0 in older records
    // therefore means the first dashboard theme)
    let mut ui: u8 = 0;
    let mut pd_saved: Option<u32> = None;
    let mut alarm_tone = 0usize;
    let mut usb_gnd_notice = true;
    let mut auto_off_min = config::AUTO_OFF_DEFAULT_MIN;
    // presets: our record, else the stock ones, else a few common values
    let mut presets: [Setpoints; N_PRESETS] = match settings.as_ref() {
        Some(st) => st.presets.map(|p| Setpoints::from_float(p.v, p.i)),
        None => [3300, 5000, 9000, 12000, 15000, 24000].map(|v_mv| Setpoints { v_mv, i_ma: 1000 }),
    };
    match Config::from_bytes(flash::read(config::RECORD_LEN)) {
        Ok(cfg) => {
            cal_base = Some(cfg.calibration);
            calibration = cal_base;
            vin_cal = cfg.vin_cal;
            sp = cfg.setpoint;
            pd_saved = Some(cfg.pd_volts);
            if cfg.limits.is_some() {
                limits = cfg.limits;
            }
            if cfg.brightness > 0 {
                brightness = cfg.brightness.min(BRIGHTNESS_MAX);
            }
            if let Some(p) = cfg.presets {
                presets = p;
            }
            cal_user = true;
            auto_off_min = cfg.auto_off_min;
            policy = OutputPolicy::from_flags(cfg.flags);
            usb_gnd_notice = cfg.flags & config::NO_USB_GROUND_NOTICE == 0;
            ui = ui_from_flags(cfg.flags).min(CLASSIC);
            let snd = Sound::from_flags(cfg.flags);
            buzzer::set_volume(snd.volume);
            buzzer::set_click_volume(snd.click);
            buzzer::set_alarm_volume(snd.alarm);
            alarm_tone = (snd.alarm_tone as usize).min(sounds::ALARMS.len() - 1);
            defmt::info!("config loaded: user calibration, {} mV / {} mA, PD {} V", sp.v_mv, sp.i_ma, cfg.pd_volts);
        }
        Err(e) => defmt::info!("no config record ({}): stock calibration", defmt::Debug2Format(&e)),
    }
    // the setpoint journal behind the record holds the latest U/I
    let (journal_sp, _) = config::journal_scan(flash::read_at(config::JOURNAL_OFFSET, config::JOURNAL_END - config::JOURNAL_OFFSET));
    if let Some(j) = journal_sp {
        sp = j;
        defmt::info!("setpoint from journal: {} mV / {} mA", sp.v_mv, sp.i_ma);
    }
    let mut editor = Editor::default();
    #[cfg(feature = "power")]
    let mut fault_prev = false;

    #[cfg(feature = "power")]
    let power_ready = match (calibration, limits) {
        (Some(c), Some(l)) => {
            power::init(&dp.CRM, &dp.IOMUX, c, l);
            power::set_setpoint(sp.volts(), sp.amps());
            defmt::info!("power stage ready (off)");
            true
        }
        _ => {
            defmt::warn!("no calibration: power stage stays disabled");
            false
        }
    };

    let mut lcd = lcd::Lcd::new(dp.SPI1, &dp.GPIOA, dp.GPIOB, &dp.CRM);
    usb::init();
    let diag = Diag { key_labels: &board::KEY_LABELS, adc_labels: &["PA0", "PA2", "PA3", "PA4", "PB1"] };
    let main_screen = MeasScreen;
    let mut settings_screen = SettingsScreen::new();
    let mut preset_screen = PresetScreen::new();

    board::backlight(brightness as u32);
    buzzer::play(&sounds::STARTUP);
    defmt::info!("display up");

    let mut screen = Screen::Main;
    let mut redraw = true;
    let mut sp_dirty = true;
    // setpoint persistence: stored value, last seen value and when it last changed
    let mut sp_stored = sp;
    let mut sp_seen = sp;
    let mut sp_changed_at = 0u32;
    let mut debounce = Debouncer::new();
    let mut keys_prev = 0u32;
    let mut detent_prev = board::encoder_raw().div_euclid(board::ENCODER_STEPS_PER_DETENT);
    let mut enc_prev = (i32::MAX, u8::MAX);
    let mut pd_idx = 3usize; // PdVoltage::ALL[3] = 20 V, the stock request
    if let Some(i) = pd_saved.and_then(|v| PdVoltage::ALL.iter().position(|p| p.volts() == v)) {
        pd_idx = i;
        board::pd_request(PdVoltage::ALL[i]);
    }
    let mut scpi_error: Option<scpi::Error> = None;
    let mut settings_tab = 0usize;
    let mut settings_focus = Focus::Row(0);
    // protection limit being edited on the Power page: working copy and digit
    let mut limit_edit: Option<(dps_core::stock::Limits, usize)> = None;
    // preset page: selected preset, its digit editor, editing active
    let mut preset_sel = 0usize;
    let mut preset_ed = Editor::default();
    let mut preset_editing = false;
    let mut preset_redraw = false;
    let mut settings_dirty = false;
    let mut settings_redraw = false;
    let mut save_pending = false;
    // short notice instead of the output state: (until, dashboard tile text, classic text)
    #[allow(unused_mut)] // only set by the power build
    let mut notice: Option<(u32, &'static str, &'static str)> = None;
    #[cfg(feature = "power")]
    let mut output_prev = false;
    let mut next_draw = 0u32;
    let mut sec_prev = u32::MAX;
    let mut updates_prev = adc::update_count();
    let (mut v_smooth, mut i_smooth) = (Smooth::default(), Smooth::default());
    let mut dash = Dash::new();
    let mut hist = History::new();
    let mut tab = Tab::VI;
    let mut next_hist = 0u32;
    let mut plot_dirty = true;
    // f64: in f32 the 100 ms steps fall below the resolution after ~19 days of on time
    let (mut energy_wh, mut charge_ah, mut on_ms) = (0.0f64, 0.0f64, 0u32);
    // auto-off: display asleep, and the time of the last activity (key, encoder, SCPI,
    // output on)
    let mut asleep = false;
    let mut active_at = 0u32;

    loop {
        if asleep {
            // nothing to draw: wait for the next interrupt (SysTick, ADC, USB, encoder)
            cortex_m::asm::wfi();
        }
        let now = clock::millis();

        // ---------------- input
        let ev = debounce.update(board::keys_pressed(), now);
        let mut pressed = ev.pressed & ((1 << board::KEY_COUNT) - 1) & !(1 << Key::UsbVbus as u32);
        let detent = board::encoder_raw().div_euclid(board::ENCODER_STEPS_PER_DETENT);
        let mut turned = detent - detent_prev;
        detent_prev = detent;

        if pressed != 0 || turned != 0 || output_on() {
            active_at = now;
            if asleep {
                // the key or turn that wakes the display does nothing else
                pressed = 0;
                turned = 0;
                asleep = false;
                lcd.wake();
                board::backlight(brightness as u32);
                redraw = true;
                plot_dirty = true;
                defmt::info!("display awake");
            }
        } else if !asleep && auto_off_min > 0 && now.wrapping_sub(active_at) >= auto_off_min as u32 * 60_000 {
            asleep = true;
            board::backlight(0);
            lcd.sleep();
            defmt::info!("auto-off: display asleep");
        }

        if pressed != 0 && !buzzer::is_playing() {
            buzzer::click(&sounds::CLICK);
        }
        if key(pressed, Key::Mode) && !matches!(screen, Screen::Settings | Screen::Presets) {
            if screen == Screen::Main && ui != CLASSIC {
                tab = match tab {
                    Tab::VI => Tab::Power,
                    Tab::Power => Tab::Log,
                    Tab::Log => Tab::VI,
                };
                // the dashboard redraws only the tab headers and the graph panel
                plot_dirty = true;
            } else {
                screen = if screen == Screen::Main { Screen::Diag } else { Screen::Main };
                redraw = true;
            }
        }
        if key(pressed, Key::Home) {
            if screen == Screen::Settings {
                // a limit being edited counts as confirmed
                if let Some((l, _)) = limit_edit.take() {
                    limits = Some(l);
                    #[cfg(feature = "power")]
                    power::set_limits(l);
                    settings_dirty = true;
                }
                // leaving the settings page stores them (now, or once the output is off)
                if settings_dirty {
                    save_pending = true;
                    settings_dirty = false;
                }
                screen = Screen::Main;
            } else {
                if screen == Screen::Main {
                    settings_tab = 0;
                    settings_focus = Focus::Row(0);
                }
                screen = Screen::Settings;
            }
            redraw = true;
        }
        if key(pressed, Key::Run) {
            #[cfg(feature = "power")]
            if power_ready {
                if power::is_on() {
                    power::output_off(); // always allowed: local emergency off
                    defmt::info!("output OFF (key)");
                } else if policy.key_on {
                    power::output_on(sp.volts(), sp.amps());
                } else {
                    defmt::info!("output ON by key not permitted");
                    notice = Some((now.wrapping_add(2000), "LOCK", "Key locked"));
                    buzzer::play(&sounds::REFUSED);
                }
            }
        }
        match screen {
            Screen::Main if editor.preset_mode => {
                // preset mode: the encoder picks a preset (preview only), ">" loads it
                if key(pressed, Key::Switch) {
                    editor.rotate();
                    sp_dirty = true;
                }
                if turned != 0 && editor.step_preset(turned) {
                    sp_dirty = true;
                }
                if key(pressed, Key::Right) {
                    sp = presets[editor.preset as usize];
                    editor.rotate(); // back to V, showing the loaded values
                    sp_dirty = true;
                    buzzer::play(&sounds::LOADED);
                    defmt::info!("preset P{} loaded: {} mV / {} mA", editor.preset + 1, sp.v_mv, sp.i_ma);
                    #[cfg(feature = "power")]
                    power::set_setpoint(sp.volts(), sp.amps());
                }
            }
            Screen::Main => {
                if key(pressed, Key::Switch) {
                    editor.rotate();
                    sp_dirty = true;
                }
                if key(pressed, Key::Left) {
                    editor.left();
                    sp_dirty = true;
                }
                if key(pressed, Key::Right) {
                    editor.right();
                    sp_dirty = true;
                }
                if turned != 0 && editor.step(&mut sp, turned) {
                    sp_dirty = true;
                    #[cfg(feature = "power")]
                    power::set_setpoint(sp.volts(), sp.amps());
                }
            }
            Screen::Settings if limit_edit.is_some() => {
                // editing a protection limit: encoder = digit value, < > = digit,
                // swap key = confirm, M = cancel
                let Focus::Row(k) = settings_focus else { unreachable!() };
                let item = LIMIT_ITEMS[k];
                if let Some((l, digit)) = limit_edit.as_mut() {
                    if turned != 0 {
                        item.step(l, *digit, turned);
                    }
                    if key(pressed, Key::Left) {
                        *digit = digit.saturating_sub(1);
                    }
                    if key(pressed, Key::Right) {
                        *digit = (*digit + 1).min(item.digits() - 1);
                    }
                }
                if key(pressed, Key::Switch) {
                    if let Some((l, _)) = limit_edit.take() {
                        limits = Some(l);
                        #[cfg(feature = "power")]
                        power::set_limits(l);
                        settings_dirty = true;
                        defmt::info!("limit {} set", item.label());
                    }
                } else if key(pressed, Key::Mode) {
                    limit_edit = None;
                }
                if pressed != 0 || turned != 0 {
                    settings_redraw = true;
                }
            }
            Screen::Settings => {
                let rows = SETTING_ROWS[settings_tab];
                if turned != 0 {
                    // the tab bar sits above the first row
                    let pos = match settings_focus {
                        Focus::Tabs => -1,
                        Focus::Row(k) => k as i32,
                    } + turned;
                    settings_focus = if pos < 0 || rows == 0 { Focus::Tabs } else { Focus::Row((pos as usize).min(rows - 1)) };
                    settings_redraw = true;
                }
                if key(pressed, Key::Mode) {
                    settings_tab = (settings_tab + 1) % SETTING_TABS.len();
                    settings_focus = Focus::Tabs;
                    settings_redraw = true;
                }
                // swap key and ">": next value (swap wraps around), "<": previous value
                let dir = if key(pressed, Key::Switch) || key(pressed, Key::Right) {
                    1
                } else if key(pressed, Key::Left) {
                    -1
                } else {
                    0
                };
                let wrap = key(pressed, Key::Switch);
                if dir != 0 {
                    settings_redraw = true;
                    match settings_focus {
                        Focus::Tabs => {
                            settings_tab = (settings_tab as i32 + dir).rem_euclid(SETTING_TABS.len() as i32) as usize;
                        }
                        Focus::Row(k) if settings_tab == 0 => {
                            // start editing a protection limit at its units digit
                            if let Some(l) = limits {
                                let f = LIMIT_ITEMS[k].format();
                                limit_edit = Some((l, f.int as usize - 1));
                            }
                        }
                        Focus::Row(k) => {
                            settings_dirty = true;
                            match (settings_tab, k) {
                                (1, 0) => policy.key_on = !policy.key_on,
                                (1, 1) => policy.usb_on = !policy.usb_on,
                                (1, 2) => policy.usb_off = !policy.usb_off,
                                (1, 3) => usb_gnd_notice = !usb_gnd_notice,
                                (1, _) => {
                                    screen = Screen::Presets;
                                    preset_editing = false;
                                    redraw = true;
                                }
                                (2, 0) => {
                                    buzzer::set_volume(step_volume(buzzer::volume(), dir, wrap));
                                    buzzer::play(&sounds::STARTUP);
                                }
                                (2, 1) => {
                                    buzzer::set_click_volume(step_volume(buzzer::click_volume(), dir, wrap));
                                    buzzer::click(&sounds::CLICK);
                                }
                                (2, 2) => {
                                    alarm_tone = (alarm_tone as i32 + dir).rem_euclid(sounds::ALARMS.len() as i32) as usize;
                                    buzzer::alarm(sounds::ALARMS[alarm_tone].1);
                                }
                                (2, _) => {
                                    buzzer::set_alarm_volume(step_volume(buzzer::alarm_volume(), dir, wrap));
                                    buzzer::alarm(sounds::ALARMS[alarm_tone].1);
                                }
                                (3, 0) => ui = (ui as i32 + dir).rem_euclid(CLASSIC as i32 + 1) as u8,
                                (3, 2) => {
                                    let n = AUTO_OFF_STEPS.len() as i32;
                                    let k = auto_off_index(auto_off_min) as i32 + dir;
                                    let k = if wrap { k.rem_euclid(n) } else { k.clamp(0, n - 1) };
                                    auto_off_min = AUTO_OFF_STEPS[k as usize].0;
                                }
                                (3, 1) => {
                                    brightness = if wrap {
                                        brightness % BRIGHTNESS_MAX + 1
                                    } else {
                                        (brightness as i32 + dir).clamp(1, BRIGHTNESS_MAX as i32) as u8
                                    };
                                    board::backlight(brightness as u32);
                                }
                                _ => {
                                    screen = Screen::Diag;
                                    redraw = true;
                                }
                            }
                        }
                    }
                }
            }
            Screen::Presets => {
                if key(pressed, Key::Switch) {
                    // select -> edit V -> edit I -> select
                    if !preset_editing {
                        preset_editing = true;
                        preset_ed.field = Field::Voltage;
                    } else if preset_ed.field == Field::Voltage {
                        preset_ed.field = Field::Current;
                    } else {
                        preset_editing = false;
                    }
                    preset_redraw = true;
                }
                if preset_editing {
                    if key(pressed, Key::Left) {
                        preset_ed.left();
                        preset_redraw = true;
                    }
                    if key(pressed, Key::Right) {
                        preset_ed.right();
                        preset_redraw = true;
                    }
                    if turned != 0 && preset_ed.step(&mut presets[preset_sel], turned) {
                        settings_dirty = true;
                        preset_redraw = true;
                    }
                } else if turned != 0 {
                    preset_sel = (preset_sel as i32 + turned).clamp(0, N_PRESETS as i32 - 1) as usize;
                    preset_redraw = true;
                }
                if key(pressed, Key::Mode) {
                    presets[preset_sel] = sp;
                    settings_dirty = true;
                    preset_redraw = true;
                }
            }
            Screen::Diag => {
                let step = if key(pressed, Key::Right) {
                    1
                } else if key(pressed, Key::Left) {
                    PdVoltage::ALL.len() - 1
                } else {
                    0
                };
                if step != 0 {
                    pd_idx = (pd_idx + step) % PdVoltage::ALL.len();
                    board::pd_request(PdVoltage::ALL[pd_idx]);
                    defmt::info!("PD request: {} V", PdVoltage::ALL[pd_idx].volts());
                }
            }
        }

        // ---------------- SCPI over USB
        let mut enter_bootloader = false;
        while let Some(line) = usb::take_line() {
            active_at = now;
            let Ok(text) = core::str::from_utf8(&line) else { continue };
            let mut out: heapless::String<256> = heapless::String::new();
            for part in scpi::split(text) {
                let cmd = match scpi::parse(part) {
                    Ok(c) => c,
                    Err(e) => {
                        scpi_error = Some(e);
                        continue;
                    }
                };
                let pins = adc::pin_volts_slow();
                let m = convert(&pins, calibration.as_ref(), sp.volts());
                let mut reply: heapless::String<160> = heapless::String::new();
                use core::fmt::Write as _;
                let _ = match cmd {
                    Command::Idn => {
                        let uid = unsafe { core::slice::from_raw_parts(0x1FFF_F7E8 as *const u32, 3) };
                        write!(reply, "opendps150,DPS-150,{:08X}{:08X}{:08X},{}", uid[0], uid[1], uid[2], env!("CARGO_PKG_VERSION"))
                    }
                    Command::Reset => {
                        if !policy.usb_off {
                            scpi_error = Some(scpi::Error::Protected);
                        } else {
                            #[cfg(feature = "power")]
                            power::output_off();
                        }
                        Ok(())
                    }
                    Command::SetVoltage(v) | Command::SetCurrent(v) => {
                        let (nv, ni) = match cmd {
                            Command::SetVoltage(_) => (v, sp.amps()),
                            _ => (sp.volts(), v),
                        };
                        if !(0.0..=30.0).contains(&nv) || !(0.0..=5.1).contains(&ni) {
                            scpi_error = Some(scpi::Error::OutOfRange);
                        } else {
                            sp = Setpoints::from_float(nv, ni);
                            sp_dirty = true;
                            #[cfg(feature = "power")]
                            power::set_setpoint(sp.volts(), sp.amps());
                        }
                        Ok(())
                    }
                    Command::SetLimit(item, v) => {
                        match limits.as_mut() {
                            Some(l) => {
                                item.set(l, v);
                                #[cfg(feature = "power")]
                                power::set_limits(*l);
                                settings_redraw = true;
                            }
                            None => scpi_error = Some(scpi::Error::SettingsConflict),
                        }
                        Ok(())
                    }
                    Command::GetLimit(item) => match limits.as_ref() {
                        Some(l) => write!(reply, "{:.3}", item.get(l)),
                        None => Ok(()),
                    },
                    Command::SetPreset(n, v, i) => {
                        let p = &mut presets[n as usize];
                        let (v, i) = (v.unwrap_or(p.volts()), i.unwrap_or(p.amps()));
                        *p = Setpoints::from_float(v, i);
                        preset_redraw = true;
                        sp_dirty = true; // the main screen may show it in preset mode
                        Ok(())
                    }
                    Command::GetPreset(n, part) => {
                        let p = presets[n as usize];
                        match part {
                            scpi::PresetPart::Both => write!(reply, "{:.3},{:.3}", p.volts(), p.amps()),
                            scpi::PresetPart::Voltage => write!(reply, "{:.3}", p.volts()),
                            scpi::PresetPart::Current => write!(reply, "{:.3}", p.amps()),
                        }
                    }
                    Command::LoadPreset(n) => {
                        sp = presets[n as usize];
                        sp_dirty = true;
                        defmt::info!("preset P{} loaded (SCPI): {} mV / {} mA", n + 1, sp.v_mv, sp.i_ma);
                        #[cfg(feature = "power")]
                        power::set_setpoint(sp.volts(), sp.amps());
                        Ok(())
                    }
                    Command::GetVoltage => write!(reply, "{:.3}", sp.volts()),
                    Command::GetCurrent => write!(reply, "{:.3}", sp.amps()),
                    Command::SetOutput(on) if (on && !policy.usb_on) || (!on && !policy.usb_off) => {
                        scpi_error = Some(scpi::Error::Protected);
                        Ok(())
                    }
                    Command::SetOutput(on) => {
                        #[cfg(feature = "power")]
                        if power_ready {
                            if on && !power::is_on() {
                                power::output_on(sp.volts(), sp.amps());
                            } else if !on && power::is_on() {
                                power::output_off();
                            }
                        }
                        #[cfg(not(feature = "power"))]
                        let _ = on;
                        Ok(())
                    }
                    Command::GetOutput => write!(reply, "{}", output_on() as u8),
                    Command::GetMode => write!(
                        reply,
                        "{}",
                        if !output_on() { "OFF" } else if pins[4] > PB1_CV_THRESHOLD { "CV" } else { "CC" }
                    ),
                    Command::MeasVoltage => write!(reply, "{:.3}", m.v_out.unwrap_or(f32::NAN)),
                    Command::MeasCurrent => write!(reply, "{:.4}", m.i_out.unwrap_or(f32::NAN)),
                    Command::MeasPower => write!(reply, "{:.3}", m.power().unwrap_or(f32::NAN)),
                    Command::MeasInputVoltage => write!(reply, "{:.2}", m.v_in),
                    Command::MeasTemperature => write!(reply, "{:.1}", ntc_celsius(pins[3]).unwrap_or(f32::NAN)),
                    Command::MeasAll => write!(
                        reply,
                        "{:.3},{:.4},{:.2},{:.1}",
                        m.v_out.unwrap_or(f32::NAN),
                        m.i_out.unwrap_or(f32::NAN),
                        m.v_in,
                        ntc_celsius(pins[3]).unwrap_or(f32::NAN)
                    ),
                    Command::SetPd(v) => {
                        if let Some(i) = PdVoltage::ALL.iter().position(|p| p.volts() == v) {
                            pd_idx = i;
                            board::pd_request(PdVoltage::ALL[i]);
                        }
                        Ok(())
                    }
                    Command::GetPd => write!(reply, "{}", PdVoltage::ALL[pd_idx].volts()),
                    Command::SetStream(on) => {
                        adc::set_stream(on);
                        defmt::info!("stream {}", on);
                        Ok(())
                    }
                    Command::GetStream => write!(reply, "{}", adc::stream_on() as u8),
                    Command::SetCal(item, seg, k, d) => {
                        if let Some(base) = cal_base.as_mut() {
                            // voltage items: the calibration of the present input level, if any
                            let s = seg as usize;
                            let l = match (item, cal_level) {
                                (CalItem::VSet, Some(lv)) => &mut vin_cal[lv].get_or_insert(base.volt()).v_set[s],
                                (CalItem::VMeas, Some(lv)) => &mut vin_cal[lv].get_or_insert(base.volt()).v_meas[s],
                                _ => &mut cal_segment(base, item).seg[s],
                            };
                            l.k = k;
                            l.d = d;
                            cal_user = true;
                            calibration = cal_base.map(|b| b.for_level(&vin_cal, cal_level));
                            #[cfg(feature = "power")]
                            if let Some(c) = calibration {
                                power::set_calibration(c);
                            }
                        } else {
                            scpi_error = Some(scpi::Error::SettingsConflict);
                        }
                        Ok(())
                    }
                    Command::GetCal(item, seg) => match calibration.as_mut() {
                        Some(c) => {
                            let l = cal_segment(c, item).seg[seg as usize];
                            write!(reply, "{:.6},{:.6}", l.k, l.d)
                        }
                        None => Ok(()),
                    },
                    Command::CalSave | Command::Save => {
                        if output_on() {
                            scpi_error = Some(scpi::Error::SettingsConflict);
                        } else if save_config(cal_base, &vin_cal, sp, PdVoltage::ALL[pd_idx].volts(), policy, ui, alarm_tone, &presets, limits, brightness, usb_gnd_notice, auto_off_min).is_err() {
                            scpi_error = Some(scpi::Error::Execution);
                        } else {
                            cal_user = true;
                            sp_stored = sp;
                        }
                        Ok(())
                    }
                    Command::Beep(hz, ms) => {
                        if hz == 0 { buzzer::stop() } else { buzzer::beep(hz, ms) }
                        Ok(())
                    }
                    Command::SetBeepVolume(v) => {
                        buzzer::set_volume(v);
                        Ok(())
                    }
                    Command::GetBeepVolume => write!(reply, "{}", buzzer::volume()),
                    Command::Play(m) => {
                        buzzer::play(m.as_slice());
                        Ok(())
                    }
                    Command::SetPerm(p, v) => {
                        match p {
                            Perm::KeyOn => policy.key_on = v,
                            Perm::UsbOn => policy.usb_on = v,
                            Perm::UsbOff => policy.usb_off = v,
                        }
                        settings_redraw = true;
                        Ok(())
                    }
                    Command::GetPerm(p) => write!(
                        reply,
                        "{}",
                        match p {
                            Perm::KeyOn => policy.key_on,
                            Perm::UsbOn => policy.usb_on,
                            Perm::UsbOff => policy.usb_off,
                        } as u8
                    ),
                    Command::CalReset => {
                        if output_on() {
                            scpi_error = Some(scpi::Error::SettingsConflict);
                        } else {
                            cal_base = stock_cal;
                            vin_cal = [None; 4];
                            calibration = cal_base;
                            cal_user = false;
                            #[cfg(feature = "power")]
                            if let Some(c) = calibration {
                                power::set_calibration(c);
                            }
                            if flash::erase_sector().is_err() {
                                scpi_error = Some(scpi::Error::Execution);
                            }
                        }
                        Ok(())
                    }
                    Command::GetCalSource => write!(reply, "{}", if cal_user { "USER" } else { "STOCK" }),
                    Command::GetCalVin => write!(reply, "{}", cal_level.map_or(0, |l| VIN_LEVELS[l])),
                    Command::GetCalVinStored => {
                        let mut first = true;
                        let mut r = Ok(());
                        for (l, vc) in vin_cal.iter().enumerate() {
                            if vc.is_some() {
                                r = r.and(write!(reply, "{}{}", if first { "" } else { "," }, VIN_LEVELS[l]));
                                first = false;
                            }
                        }
                        if first { write!(reply, "NONE") } else { r }
                    }
                    Command::ClearCalVin => {
                        vin_cal = [None; 4];
                        calibration = cal_base;
                        #[cfg(feature = "power")]
                        if let Some(c) = calibration {
                            power::set_calibration(c);
                        }
                        Ok(())
                    }
                    Command::SetRamp(r) => {
                        #[cfg(feature = "power")]
                        power::set_ramp(r);
                        let _ = r;
                        Ok(())
                    }
                    Command::SetDither(on) => {
                        #[cfg(feature = "power")]
                        power::set_dither(on);
                        #[cfg(not(feature = "power"))]
                        let _ = on;
                        Ok(())
                    }
                    Command::SetOnSequence(n) => {
                        #[cfg(feature = "power")]
                        power::set_on_sequence(n);
                        #[cfg(not(feature = "power"))]
                        let _ = n;
                        Ok(())
                    }
                    Command::EnterBootloader => {
                        if output_on() {
                            scpi_error = Some(scpi::Error::SettingsConflict);
                        } else if !bootloader::is_known() {
                            defmt::warn!("unknown bootloader: not entering it");
                            scpi_error = Some(scpi::Error::Execution);
                        } else {
                            enter_bootloader = true;
                        }
                        Ok(())
                    }
                    Command::ReadFlash(addr) => {
                        // range checked by the parser: inside the internal flash
                        let b = unsafe { core::slice::from_raw_parts(addr as *const u8, scpi::READ_LEN as usize) };
                        b.iter().try_for_each(|x| write!(reply, "{:02X}", x))
                    }
                    Command::GetError => {
                        let r = match scpi_error.take() {
                            Some(e) => write!(reply, "{},\"{}\"", e.code(), e.message()),
                            None => write!(reply, "0,\"No error\""),
                        };
                        r
                    }
                };
                if !reply.is_empty() {
                    if !out.is_empty() {
                        let _ = out.push(';');
                    }
                    let _ = out.push_str(&reply);
                }
            }
            if !out.is_empty() {
                let _ = out.push('\n');
                usb::write(out.as_bytes());
            }
        }

        if enter_bootloader && !output_on() {
            // store what is still pending: after the update the bootloader starts us again
            if save_pending || sp != sp_stored {
                let _ = save_config(cal_base, &vin_cal, sp, PdVoltage::ALL[pd_idx].volts(), policy, ui, alarm_tone, &presets, limits, brightness, usb_gnd_notice, auto_off_min);
            }
            defmt::info!("entering the stock bootloader");
            clock::delay_ms(100); // let USB send what is queued
            bootloader::enter();
        }

        // ---------------- screen
        if redraw && !asleep {
            match screen {
                Screen::Main if ui == CLASSIC => main_screen.draw_static(&mut lcd, limits.as_ref()),
                Screen::Main => dash.invalidate(),
                Screen::Diag => diag.draw_static(&mut lcd),
                Screen::Settings => settings_screen.draw_static(&mut lcd),
                Screen::Presets => preset_screen.draw_static(&mut lcd),
            }
            redraw = false;
            settings_redraw = true;
            preset_redraw = true;
            sp_dirty = true;
            enc_prev = (i32::MAX, u8::MAX);
            keys_prev = !ev.held;
            next_draw = now;
            sec_prev = u32::MAX;
        }
        match screen {
            _ if asleep => {} // display off: draw nothing
            Screen::Main if ui == CLASSIC => {
                if sp_dirty {
                    let view = editor.preset_mode.then(|| presets[editor.preset as usize]);
                    main_screen.draw_setpoints(&mut lcd, &sp, &editor, view);
                    sp_dirty = false;
                }
            }
            Screen::Main => {}
            Screen::Settings => {
                if settings_redraw {
                    use core::fmt::Write as _;
                    let lvl = |v: u8| Widget::Level(volume_index(v), VOLUME_STEPS.len() - 1);
                    let ui_name = if ui == CLASSIC { "Classic" } else { THEMES[ui as usize].name };
                    // Power page: limit texts (the working copy while editing)
                    let shown = limit_edit.map(|e| e.0).or(limits);
                    let mut texts = [([0u8; 8], 0usize, [0usize; 6]); 5];
                    if let Some(l) = shown.as_ref() {
                        for (t, item) in texts.iter_mut().zip(LIMIT_ITEMS) {
                            *t = item.text(l);
                        }
                    }
                    let num = |k: usize| {
                        let (b, n, pos) = &texts[k];
                        let t = if shown.is_some() { core::str::from_utf8(&b[..*n]).unwrap_or("?") } else { "--" };
                        let cursor = match (limit_edit, settings_focus) {
                            (Some((_, d)), Focus::Row(r)) if r == k => Some(pos[d]),
                            _ => None,
                        };
                        Widget::Number(t, LIMIT_ITEMS[k].unit(), cursor)
                    };
                    let power_items = [
                        Item { label: LIMIT_ITEMS[0].label(), widget: num(0) },
                        Item { label: LIMIT_ITEMS[1].label(), widget: num(1) },
                        Item { label: LIMIT_ITEMS[2].label(), widget: num(2) },
                        Item { label: LIMIT_ITEMS[3].label(), widget: num(3) },
                        Item { label: LIMIT_ITEMS[4].label(), widget: num(4) },
                    ];
                    let items: &[Item] = match settings_tab {
                        0 => &power_items,
                        1 => &[
                            Item { label: "RUN key switches on", widget: Widget::YesNo(policy.key_on) },
                            Item { label: "USB switches on", widget: Widget::YesNo(policy.usb_on) },
                            Item { label: "USB switches off", widget: Widget::YesNo(policy.usb_off) },
                            Item { label: "USB ground notice", widget: Widget::YesNo(usb_gnd_notice) },
                            Item { label: "Presets", widget: Widget::Open },
                        ],
                        2 => &[
                            Item { label: "Volume", widget: lvl(buzzer::volume()) },
                            Item { label: "Key click", widget: lvl(buzzer::click_volume()) },
                            Item { label: "Alarm tone", widget: Widget::Value(sounds::ALARMS[alarm_tone].0) },
                            Item { label: "Alarm volume", widget: lvl(buzzer::alarm_volume()) },
                        ],
                        3 => &[
                            Item { label: "Display theme", widget: Widget::Value(ui_name) },
                            Item { label: "Brightness", widget: Widget::Level(brightness as usize, BRIGHTNESS_MAX as usize) },
                            Item { label: "Auto off", widget: Widget::Value(AUTO_OFF_STEPS[auto_off_index(auto_off_min)].1) },
                            Item { label: "Diagnostics", widget: Widget::Open },
                        ],
                        _ => &[],
                    };
                    // About page
                    let pins = adc::pin_volts_slow();
                    let vin = dps_core::calib::input_voltage(pins[0]);
                    let mut serial: heapless::String<24> = heapless::String::new();
                    let uid = unsafe { core::slice::from_raw_parts(0x1FFF_F7E8 as *const u32, 3) };
                    let _ = write!(serial, "{:08X}{:08X}{:08X}", uid[0], uid[1], uid[2]);
                    let mut ser: heapless::String<24> = heapless::String::new();
                    let _ = write!(ser, "...{}", &serial[serial.len() - 16..]);
                    let mut cal: heapless::String<40> = heapless::String::new();
                    let _ = match cal_level {
                        Some(l) => write!(
                            cal,
                            "{}, {} V input ({})",
                            if cal_user { "user" } else { "stock" },
                            VIN_LEVELS[l],
                            if vin_cal[l].is_some() { "own" } else { "base" }
                        ),
                        None => write!(cal, "{}, base", if cal_user { "user" } else { "stock" }),
                    };
                    let mut input: heapless::String<32> = heapless::String::new();
                    let _ = write!(input, "{:.1} V  (USB-PD {} V)", vin, PdVoltage::ALL[pd_idx].volts());
                    let info = [
                        ("Firmware", concat!("open fw ", env!("CARGO_PKG_VERSION"))),
                        ("Serial", ser.as_str()),
                        ("USB", "1209:0001  SCPI"),
                        ("Calibration", cal.as_str()),
                        ("Input", input.as_str()),
                    ];
                    settings_screen.draw(&mut lcd, &SETTING_TABS, settings_tab, items, &info, settings_focus);
                    settings_redraw = false;
                }
            }
            Screen::Presets => {
                if preset_redraw {
                    preset_screen.draw_rows(&mut lcd, &presets, preset_sel, preset_editing.then_some(&preset_ed));
                    preset_redraw = false;
                }
            }
            Screen::Diag => {
                if ev.held != keys_prev {
                    diag.draw_keys(&mut lcd, ev.held);
                }
                let enc = (board::encoder_raw(), board::encoder_ab());
                if enc != enc_prev {
                    diag.draw_encoder(&mut lcd, enc.0 / board::ENCODER_STEPS_PER_DETENT, enc.0, enc.1);
                    enc_prev = enc;
                }
            }
        }
        keys_prev = ev.held;

        // measurements: 10 screen updates per second
        if now.wrapping_sub(next_draw) as i32 >= 0 {
            next_draw = now.wrapping_add(100);
            if let Some(c) = calibration.as_ref() {
                // keep the stream header in step with the Vout segment chosen by the setpoint
                let v = c.v_meas.select(sp.volts());
                let (i0, i1) = (c.i_meas.seg[0], c.i_meas.seg[1]);
                adc::set_stream_scale(
                    (v.k, v.d),
                    (i0.k, i0.d),
                    (i1.k, i1.d),
                    dps_core::calib::I_MEAS_PIN_THRESHOLD,
                );
            }
            let pins = adc::pin_volts_slow();
            // input level for the voltage calibration: switch after 0.5 s at a new level
            let cand = vin_level(dps_core::calib::input_voltage(pins[0]));
            level_cand = if cand == level_cand.0 { (cand, level_cand.1.saturating_add(1)) } else { (cand, 0) };
            if level_cand.1 >= 5 && cand != cal_level {
                cal_level = cand;
                calibration = cal_base.map(|b| b.for_level(&vin_cal, cal_level));
                #[cfg(feature = "power")]
                if let Some(c) = calibration {
                    power::set_calibration(c);
                }
                defmt::info!(
                    "input level {} V: {} voltage calibration",
                    cal_level.map_or(0, |l| VIN_LEVELS[l]),
                    if cal_level.is_some_and(|l| vin_cal[l].is_some()) { "own" } else { "base" }
                );
            }
            // alarm when a protection switches the output off
            #[cfg(feature = "power")]
            {
                let tripped = power::last_fault().is_some();
                if tripped && !fault_prev {
                    buzzer::alarm(sounds::ALARMS[alarm_tone].1);
                }
                fault_prev = tripped;
            }
            let m = convert(&pins, calibration.as_ref(), sp.volts());
            // energy counters while the output is on (100 ms steps)
            if output_on()
                && let (Some(v), Some(i)) = (m.v_out, m.i_out)
            {
                energy_wh += (v * i) as f64 * 0.1 / 3600.0;
                charge_ah += i as f64 * 0.1 / 3600.0;
                on_ms += 100;
            }
            if now.wrapping_sub(next_hist) as i32 >= 0 {
                next_hist = now.wrapping_add(500); // 120 samples = 60 s
                hist.push(m.v_out.unwrap_or(0.0), m.i_out.unwrap_or(0.0));
                plot_dirty = true;
            }
            // 100 ms averages + exponential smoothing (tau ~0.5 s); big jumps pass at once
            let v = m.v_out.map(|v| v_smooth.update(v, 0.2, 0.05));
            let i = m.i_out.map(|i| i_smooth.update(i, 0.2, 0.01));
            // output switched on (by key, SCPI or host tool) while a PC is connected: its
            // ground can bypass the current shunts (see README "Ground")
            #[cfg(feature = "power")]
            {
                let on = output_on();
                if on && !output_prev && usb_gnd_notice && usb::host_connected() {
                    notice = Some((now.wrapping_add(4000), "USB", "USB ground: CC unsafe"));
                    defmt::warn!("output on with a PC connected: its ground can bypass the current shunts");
                    buzzer::play(&sounds::NOTICE);
                }
                output_prev = on;
            }
            // drop an expired notice for good: kept, it would come back after 2^31 ms
            if notice.is_some_and(|n| now.wrapping_sub(n.0) as i32 > 0) {
                notice = None;
            }
            match screen {
                _ if asleep => {} // display off: draw nothing
                Screen::Main if ui != CLASSIC => {
                    let st = output_state(&pins);
                    let fault = match (notice, st) {
                        (Some(n), _) => Some(n.1),
                        (None, OutputState::Tripped(f)) => Some(f),
                        _ => None,
                    };
                    let mode = match st {
                        OutputState::On(Some(m)) => m,
                        _ => "OFF",
                    };
                    let up = now / 1000;
                    let state = DashState {
                        v_out: v,
                        i_out: i,
                        sp,
                        editor,
                        preset_view: editor.preset_mode.then(|| presets[editor.preset as usize]),
                        output_on: output_on(),
                        mode,
                        v_in: m.v_in,
                        pd_volts: PdVoltage::ALL[pd_idx].volts(),
                        fault,
                        temp_c: ntc_celsius(pins[3]),
                        clock: (up / 3600 % 100, up / 60 % 60, up % 60),
                        tab,
                        energy_wh: energy_wh as f32,
                        charge_ah: charge_ah as f32,
                        on_time_s: on_ms / 1000,
                    };
                    dash.update(&mut lcd, &THEMES[ui as usize], &state, &hist, plot_dirty);
                    plot_dirty = false;
                }
                Screen::Main => {
                    main_screen.draw_values(&mut lcd, &m, v, i);
                    match notice {
                        Some(n) => main_screen.draw_output(&mut lcd, OutputState::Notice(n.2)),
                        None => main_screen.draw_output(&mut lcd, output_state(&pins)),
                    }
                }
                Screen::Settings | Screen::Presets => {}
                Screen::Diag => {
                    diag.draw_adc(&mut lcd, &pins.map(|v| (v * 1000.0) as u32));
                    diag.draw_pd(&mut lcd, PdVoltage::ALL[pd_idx].volts(), m.v_in);
                }
            }
        }

        if sp != sp_seen {
            sp_seen = sp;
            sp_changed_at = now;
        }

        // once per second: rates, title bar, log
        let sec = now / 1000;
        if sec != sec_prev {
            // resend the display configuration now and then (recovers a glitched controller)
            if !asleep && sec % 5 == 0 {
                lcd.refresh();
            }
            let updates = adc::update_count();
            let updates_per_s = updates.wrapping_sub(updates_prev);
            updates_prev = updates;
            sec_prev = sec;
            let pins = adc::pin_volts_slow();
            match screen {
                _ if asleep => {} // display off: draw nothing
                Screen::Main if ui == CLASSIC => main_screen.draw_status(&mut lcd, ntc_celsius(pins[3]), updates_per_s),
                Screen::Main => {}
                Screen::Diag => diag.draw_uptime(&mut lcd, sec),
                // the About page shows the input voltage
                Screen::Settings if settings_tab == 4 => settings_redraw = true,
                Screen::Settings | Screen::Presets => {}
            }
            // deferred settings save: flash erase stalls the CPU, so only with the output off
            if save_pending && !output_on() {
                save_pending = false;
                if save_config(cal_base, &vin_cal, sp, PdVoltage::ALL[pd_idx].volts(), policy, ui, alarm_tone, &presets, limits, brightness, usb_gnd_notice, auto_off_min).is_ok() {
                    sp_stored = sp;
                }
            }
            // U/I settled for a while: append to the journal (no erase, also with the output
            // on); a full journal is folded into the record once the output is off
            if sp != sp_stored && now.wrapping_sub(sp_changed_at) >= SP_SAVE_DELAY_MS {
                let area = flash::read_at(config::JOURNAL_OFFSET, config::JOURNAL_END - config::JOURNAL_OFFSET);
                match config::journal_scan(area).1 {
                    Some(off) => match flash::program(off, &config::journal_entry(sp)) {
                        Ok(()) => {
                            sp_stored = sp;
                            defmt::info!("setpoint stored: {} mV / {} mA", sp.v_mv, sp.i_ma);
                        }
                        Err(e) => {
                            defmt::error!("setpoint journal write failed: {}", e);
                            // retry with a full record save (erases the sector)
                            save_pending = true;
                            sp_stored = sp;
                        }
                    },
                    None => save_pending = true,
                }
            }
            #[cfg(feature = "power")]
            if power::is_on() {
                let m = convert(&pins, calibration.as_ref(), sp.volts());
                defmt::info!(
                    "ON {}V/{}A: Vout {} V, Iout {} A, Vin {} V, PB1 {} V, T {} C",
                    sp.volts(),
                    sp.amps(),
                    m.v_out.unwrap_or(-1.0),
                    m.i_out.unwrap_or(-1.0),
                    m.v_in,
                    pins[4],
                    ntc_celsius(pins[3]).unwrap_or(-273.0)
                );
            }
        }
    }
}

/// Stores calibration, setpoint, PD request and output policy (only with the output off).
#[allow(clippy::too_many_arguments)]
fn save_config(
    calibration: Option<dps_core::calib::Calibration>,
    vin_cal: &[Option<VoltCal>; 4],
    sp: Setpoints,
    pd_volts: u32,
    policy: OutputPolicy,
    ui: u8,
    alarm_tone: usize,
    presets: &[Setpoints; N_PRESETS],
    limits: Option<dps_core::stock::Limits>,
    brightness: u8,
    usb_gnd_notice: bool,
    auto_off_min: u16,
) -> Result<(), flash::Error> {
    let Some(c) = calibration else { return Ok(()) };
    let cfg = Config { calibration: c, setpoint: sp, pd_volts, flags: sound_flags(ui_to_flags(policy.to_flags(0), ui), alarm_tone)
            | if usb_gnd_notice { 0 } else { config::NO_USB_GROUND_NOTICE },
        presets: Some(*presets),
        vin_cal: *vin_cal,
        limits,
        brightness,
        auto_off_min,
    };
    let r = flash::write_sector(&cfg.to_bytes());
    match r {
        Ok(()) => defmt::info!("config saved"),
        Err(e) => defmt::error!("config save failed: {}", e),
    }
    r
}

fn sound_flags(flags: u32, alarm_tone: usize) -> u32 {
    Sound { volume: buzzer::volume(), click: buzzer::click_volume(), alarm: buzzer::alarm_volume(), alarm_tone: alarm_tone as u8 }
        .to_flags(flags)
}

fn cal_segment(c: &mut dps_core::calib::Calibration, item: CalItem) -> &mut dps_core::calib::Segmented {
    match item {
        CalItem::VSet => &mut c.v_set,
        CalItem::VMeas => &mut c.v_meas,
        CalItem::ISet => &mut c.i_set,
        CalItem::IMeas => &mut c.i_meas,
    }
}

fn output_on() -> bool {
    #[cfg(feature = "power")]
    return power::is_on();
    #[cfg(not(feature = "power"))]
    false
}

/// Footer state; `pins` for the CV/CC hint (PB1).
fn output_state(pins: &dps_core::meas::PinVolts) -> OutputState<'static> {
    #[cfg(feature = "power")]
    {
        if power::is_on() {
            let mode = if pins[4] > PB1_CV_THRESHOLD { "CV" } else { "CC" };
            return OutputState::On(Some(mode));
        }
        if let Some(f) = power::last_fault() {
            return OutputState::Tripped(f.label());
        }
        OutputState::Off
    }
    #[cfg(not(feature = "power"))]
    {
        let _ = (pins, PB1_CV_THRESHOLD);
        OutputState::Locked
    }
}

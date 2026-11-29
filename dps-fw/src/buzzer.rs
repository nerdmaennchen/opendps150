//! Buzzer on PB9, driven by TMR11 CH1 (IOMUX default for TMR11; the stock firmware used
//! TMR4 CH4 at a fixed 2 kHz, shared with the backlight). Its own timer allows any
//! frequency in hardware; the volume is the duty cycle (50 % = loudest fundamental).
//!
//! Notes are sequenced from the 1 ms SysTick, so melodies keep their timing while the
//! main loop is busy (display, flash).

use core::cell::RefCell;
use core::sync::atomic::{AtomicU8, Ordering};

use at32f4xx_pac::at32f415 as pac;
use critical_section::Mutex;
use dps_core::melody::{MAX_NOTES, Note};

/// 1 MHz timer tick (TMR11 runs at 144 MHz).
const TICK_HZ: u32 = 1_000_000;

/// 0..=100; 100 = 50 % duty. `VOLUME` for melodies and warnings, `CLICK` for key clicks.
static VOLUME: AtomicU8 = AtomicU8::new(20);
static CLICK: AtomicU8 = AtomicU8::new(5);
static ALARM: AtomicU8 = AtomicU8::new(30);

struct Seq {
    notes: [Note; MAX_NOTES],
    len: usize,
    idx: usize,
    /// ms left of the current note
    left: u16,
    /// articulation gap at the end of the current note (silent)
    gap: u16,
    vol: u8,
}

static SEQ: Mutex<RefCell<Seq>> =
    Mutex::new(RefCell::new(Seq { notes: [Note { hz: 0, ms: 0 }; MAX_NOTES], len: 0, idx: 0, left: 0, gap: 0, vol: 0 }));

fn tmr() -> &'static pac::tmr10::RegisterBlock {
    unsafe { &*pac::TMR11::ptr() }
}

pub fn init(crm: &pac::CRM, iomux: &pac::IOMUX) {
    crm.apb2en().modify(|_, w| w.tmr11().set_bit());
    // TMR11_CH1 on PB9 (mux 0)
    iomux.remap3().modify(|r, w| unsafe { w.bits(r.bits() & !(0xF << 8)) });
    let t = tmr();
    t.ctrl1().write(|w| unsafe { w.bits(0) });
    t.div().write(|w| unsafe { w.bits((144_000_000 / TICK_HZ - 1) as u16) });
    t.pr().write(|w| unsafe { w.bits(499) });
    t.c1dt().write(|w| unsafe { w.bits(0) });
    t.cm1_output().write(|w| unsafe { w.bits(0x68) }); // CH1: PWM A, preload
    t.cctrl().write(|w| unsafe { w.bits(1) }); // CH1 on, active high
    t.swevt().write(|w| unsafe { w.bits(1) }); // load PR/DIV
    t.ctrl1().write(|w| unsafe { w.bits(0x81) }); // PRBEN, TMREN
}

/// Sets the output tone right now (0 = silent). Not sequenced.
fn set_tone(hz: u16, vol: u8) {
    let t = tmr();
    if hz == 0 || vol == 0 {
        t.c1dt().write(|w| unsafe { w.bits(0) });
        return;
    }
    let period = (TICK_HZ / hz.max(20) as u32).clamp(2, 65535);
    let duty = (period * vol.min(100) as u32 / 200).max(1);
    t.pr().write(|w| unsafe { w.bits((period - 1) as u16) });
    t.c1dt().write(|w| unsafe { w.bits(duty as u16) });
    // a long previous period would delay the change until its update event
    if t.cval().read().bits() as u32 >= period {
        t.cval().write(|w| unsafe { w.bits(0) });
    }
}

pub fn set_volume(v: u8) {
    VOLUME.store(v.min(100), Ordering::Relaxed);
}

pub fn volume() -> u8 {
    VOLUME.load(Ordering::Relaxed)
}

pub fn set_click_volume(v: u8) {
    CLICK.store(v.min(100), Ordering::Relaxed);
}

pub fn click_volume() -> u8 {
    CLICK.load(Ordering::Relaxed)
}

/// Replaces whatever is playing with `notes` (cut to `MAX_NOTES`) at the main volume.
pub fn play(notes: &[Note]) {
    play_at(notes, volume());
}

pub fn set_alarm_volume(v: u8) {
    ALARM.store(v.min(100), Ordering::Relaxed);
}

pub fn alarm_volume() -> u8 {
    ALARM.load(Ordering::Relaxed)
}

/// Protection alarm at the alarm volume.
pub fn alarm(notes: &[Note]) {
    play_at(notes, alarm_volume());
}

/// Key click at the click volume.
pub fn click(notes: &[Note]) {
    play_at(notes, click_volume());
}

fn play_at(notes: &[Note], vol: u8) {
    critical_section::with(|cs| {
        let mut s = SEQ.borrow_ref_mut(cs);
        let n = notes.len().min(MAX_NOTES);
        s.notes[..n].copy_from_slice(&notes[..n]);
        s.len = n;
        s.idx = 0;
        s.left = 0;
        s.vol = vol;
    });
}

/// One tone of `hz` for `ms`.
pub fn beep(hz: u16, ms: u16) {
    play(&[Note { hz, ms }]);
}

pub fn stop() {
    play(&[]);
    set_tone(0, 0);
}

pub fn is_playing() -> bool {
    critical_section::with(|cs| {
        let s = SEQ.borrow_ref(cs);
        s.idx < s.len || s.left > 0
    })
}

/// Called every millisecond from SysTick.
pub fn tick() {
    critical_section::with(|cs| {
        let mut s = SEQ.borrow_ref_mut(cs);
        if s.left > 0 {
            s.left -= 1;
            if s.left == s.gap && s.gap > 0 {
                set_tone(0, 0);
            }
            if s.left > 0 {
                return;
            }
        }
        if s.idx < s.len {
            let n = s.notes[s.idx];
            s.idx += 1;
            s.left = n.ms.max(1);
            // short silent gap so repeated notes stay distinct (none for single beeps)
            s.gap = if s.len > 1 { (n.ms / 8).min(15) } else { 0 };
            set_tone(n.hz, s.vol);
        } else {
            set_tone(0, 0);
        }
    });
}

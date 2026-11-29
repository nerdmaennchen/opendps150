//! Clock tree and millisecond tick.
//!
//! Same tree as the stock firmware (CRM_CFG = 0x484C640A there): HICK 8 MHz / 2 -> PLL x36
//! = 144 MHz SCLK, AHB /1, APB1 /2, APB2 /2 (72 MHz, timers 144 MHz), ADC /4 = 18 MHz,
//! USB /3 = 48 MHz. The bootloader already runs on this PLL, but we rebuild it from HICK
//! so the firmware never depends on what ran before.

use core::sync::atomic::{AtomicU32, Ordering};

use at32f4xx_pac::at32f415 as pac;
use cortex_m::peripheral::{SYST, syst::SystClkSource};
use cortex_m_rt::exception;

pub const SYSCLK_HZ: u32 = 144_000_000;

/// CRM_CFG bits we own: AHB/APB1/APB2/ADC dividers, PLL source/multiplier, USB divider.
const CFG_MASK: u32 = (0xF << 4) | (7 << 8) | (7 << 11) | (3 << 14) | (1 << 16) | (1 << 17)
    | (0xF << 18) | (3 << 22) | (1 << 27) | (1 << 28) | (3 << 29);
const CFG_VALUE: u32 = (4 << 8)      // APB1 /2
    | (4 << 11)                      // APB2 /2
    | (1 << 14)                      // ADC /4 (ADCDIV2 = 0)
    | (3 << 18) | (2 << 29)          // PLLMULT 0x23 -> x36, source HICK/2
    | (1 << 22) | (1 << 27);         // USB /3

pub fn init(crm: &pac::CRM, flash: &pac::FLASH) {
    // 4 wait states for 128..150 MHz, prefetch on
    flash.psr().modify(|r, w| unsafe { w.bits((r.bits() & !7) | 4 | (1 << 4)) });

    crm.ctrl().modify(|_, w| w.hicken().set_bit());
    while crm.ctrl().read().hickstbl().bit_is_clear() {}
    crm.misc2().modify(|_, w| w.hick_to_sclk().clear_bit()); // HICK as SCLK = 8 MHz
    crm.cfg().modify(|_, w| w.sclksel().hick());
    while !crm.cfg().read().sclksts().is_hick() {}

    crm.ctrl().modify(|_, w| w.pllen().clear_bit());
    while crm.ctrl().read().pllstbl().bit_is_set() {}
    crm.cfg().modify(|r, w| unsafe { w.bits((r.bits() & !CFG_MASK) | CFG_VALUE) });
    crm.ctrl().modify(|_, w| w.pllen().set_bit());
    while crm.ctrl().read().pllstbl().bit_is_clear() {}

    // auto step mode for the big frequency jump
    crm.misc2().modify(|r, w| unsafe { w.bits(r.bits() | (3 << 4)) });
    crm.cfg().modify(|_, w| w.sclksel().pll());
    while !crm.cfg().read().sclksts().is_pll() {}
    crm.misc2().modify(|r, w| unsafe { w.bits(r.bits() & !(3 << 4)) });
}

static MILLIS: AtomicU32 = AtomicU32::new(0);

pub fn start_tick(mut syst: SYST) {
    syst.set_clock_source(SystClkSource::Core);
    syst.set_reload(SYSCLK_HZ / 1000 - 1);
    syst.clear_current();
    syst.enable_interrupt();
    syst.enable_counter();
}

#[exception]
fn SysTick() {
    MILLIS.fetch_add(1, Ordering::Relaxed);
    crate::buzzer::tick();
}

pub fn millis() -> u32 {
    MILLIS.load(Ordering::Relaxed)
}

pub fn delay_ms(ms: u32) {
    let t0 = millis();
    while millis().wrapping_sub(t0) < ms {}
}

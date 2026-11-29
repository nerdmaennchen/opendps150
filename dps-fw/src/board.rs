//! Board support: power stage safety, keys, rotary encoder, backlight and buzzer. Pin assignment reverse engineered from the stock firmware.

use core::sync::atomic::{AtomicI32, AtomicU8, Ordering};

use at32f4xx_pac::at32f415::{self as pac, interrupt};


type Gpio = pac::gpioa::RegisterBlock;

/// 4-bit pin configurations (CF[1:0] << 2 | MODE[1:0]).
#[derive(Clone, Copy)]
#[repr(u8)]
pub enum PinMode {
    Analog = 0x0,
    /// Pull direction comes from the ODT bit: 1 = up, 0 = down.
    InputPull = 0x8,
    /// Push-pull output, 2 MHz.
    OutputSlow = 0x2,
    /// Push-pull output, 50 MHz.
    Output = 0x3,
    /// Alternate function push-pull, 50 MHz.
    AltFn = 0xB,
}

pub fn pin_mode(port: &Gpio, pin: u8, mode: PinMode) {
    let shift = (pin as u32 & 7) * 4;
    let set = |bits: u32| (bits & !(0xF << shift)) | ((mode as u32) << shift);
    if pin < 8 {
        port.cfglr().modify(|r, w| unsafe { w.bits(set(r.bits())) });
    } else {
        port.cfghr().modify(|r, w| unsafe { w.bits(set(r.bits())) });
    }
}

pub fn pin_high(port: &Gpio, pin: u8) {
    port.scr().write(|w| unsafe { w.bits(1 << pin) });
}

pub fn pin_low(port: &Gpio, pin: u8) {
    port.clr().write(|w| unsafe { w.bits(1 << pin) });
}

fn gpioa() -> &'static Gpio { unsafe { &*pac::GPIOA::ptr() } }
fn gpiob() -> &'static Gpio { unsafe { &*pac::GPIOB::ptr() } }
fn gpioc() -> &'static Gpio { unsafe { &*pac::GPIOC::ptr() } }
fn gpiof() -> &'static Gpio { unsafe { &*pac::GPIOF::ptr() } }

/// Drives every power stage control line to the level the stock firmware uses for
/// "output off" (FUN_08018ec8): VSET/ISET PWM PB14/PB15 low, output enable PB11 low,
/// PB12 low, gate-drive clock PA1 (TMR2_CH2) low. Must run first after reset.
/// PB8 (TMR10_CH1, function unknown) is left alone, exactly like the bootloader does.
pub fn power_stage_off(crm: &pac::CRM) {
    crm.apb2en().modify(|_, w| {
        w.iomux().set_bit().gpioa().set_bit().gpiob().set_bit().gpioc().set_bit().gpiof().set_bit()
    });
    pin_low(gpioa(), 1);
    for pin in [11, 12, 14, 15] {
        pin_low(gpiob(), pin);
    }
    pin_mode(gpioa(), 1, PinMode::OutputSlow);
    for pin in [11, 12, 14, 15] {
        pin_mode(gpiob(), pin, PinMode::OutputSlow);
    }
}

// ---------------------------------------------------------------- USB PD request (CH224K)

/// Voltage requested from the USB-PD source via the CH224K in level mode
/// (PA15 = CFG2, PF7 = CFG3, CFG1 tied low; verified by measurement).
/// The CH224K renegotiates immediately when the levels change.
#[derive(Clone, Copy, PartialEq, Eq, defmt::Format)]
pub enum PdVoltage {
    V9,
    V12,
    V15,
    V20,
}

impl PdVoltage {
    /// The stock firmware always requests 20 V.
    pub const STOCK: Self = Self::V20;
    pub const ALL: [Self; 4] = [Self::V9, Self::V12, Self::V15, Self::V20];

    pub fn volts(self) -> u32 {
        match self {
            Self::V9 => 9,
            Self::V12 => 12,
            Self::V15 => 15,
            Self::V20 => 20,
        }
    }

    /// (CFG2 = PA15, CFG3 = PF7)
    fn levels(self) -> (bool, bool) {
        match self {
            Self::V9 => (false, false),
            Self::V12 => (false, true),
            Self::V15 => (true, true),
            Self::V20 => (true, false),
        }
    }
}

pub fn pd_request(v: PdVoltage) {
    let (cfg2, cfg3) = v.levels();
    let (a, f) = (gpioa(), gpiof());
    if cfg2 { pin_high(a, 15) } else { pin_low(a, 15) }
    if cfg3 { pin_high(f, 7) } else { pin_low(f, 7) }
    pin_mode(a, 15, PinMode::OutputSlow);
    pin_mode(f, 7, PinMode::OutputSlow);
}

// ---------------------------------------------------------------- keys

/// Front panel keys (+ PF6). Active low with pull-up. Index = bit in `keys_pressed()`.
#[derive(Clone, Copy, PartialEq, Eq, defmt::Format)]
#[repr(u8)]
#[allow(dead_code)] // documents the mapping; not every key has a function yet
pub enum Key {
    Home = 0, // PB3, also checked by the bootloader at power-on
    Mode,     // PB4 "M"
    Left,     // PB5 "<"
    Right,    // PB13 ">"
    Switch,   // PB7 "⇆" (swap)
    Run,      // PC15, Run/Pause on the side
    UsbVbus,  // PF6, not a key: presumably VBUS detect of the micro-USB data port
}

pub const KEY_COUNT: usize = 7;
pub const KEY_LABELS: [&str; KEY_COUNT] = ["HOME", "M", "<", ">", "⇆", "RUN", "VBUS"];

const KEY_PINS: [(fn() -> &'static Gpio, u8); KEY_COUNT] =
    [(gpiob, 3), (gpiob, 4), (gpiob, 5), (gpiob, 13), (gpiob, 7), (gpioc, 15), (gpiof, 6)];

fn keys_init(iomux: &pac::IOMUX) {
    // SWD only, JTAG off: frees PB3/PB4/PA15 (stock: SWJTAG_MUX = SWJTAG_GMUX = 0b010)
    iomux.remap().modify(|r, w| unsafe { w.bits((r.bits() & !(7 << 24)) | (2 << 24)) });
    iomux.remap7().modify(|r, w| unsafe { w.bits((r.bits() & !(7 << 16)) | (2 << 16)) });
    for (port, pin) in KEY_PINS {
        pin_high(port(), pin); // ODT = 1 -> pull-up
        pin_mode(port(), pin, PinMode::InputPull);
    }
}

/// Bit n set = key n pressed.
pub fn keys_pressed() -> u32 {
    KEY_PINS
        .iter()
        .enumerate()
        .filter(|(_, (port, pin))| port().idt().read().bits() & (1 << pin) == 0)
        .fold(0, |m, (i, _)| m | 1 << i)
}

// ---------------------------------------------------------------- encoder (PC13 = A, PC14 = B)

/// Quarter steps per mechanical detent.
pub const ENCODER_STEPS_PER_DETENT: i32 = 2;

static ENC_COUNT: AtomicI32 = AtomicI32::new(0);
static ENC_STATE: AtomicU8 = AtomicU8::new(0);

pub fn encoder_ab() -> u8 {
    let c = gpioc().idt().read().bits();
    (((c >> 13) & 1) << 1 | ((c >> 14) & 1)) as u8
}

/// Position in quarter steps since start.
pub fn encoder_raw() -> i32 {
    ENC_COUNT.load(Ordering::Relaxed)
}

#[interrupt]
fn EXTINT15_10() {
    let exint = unsafe { &*pac::EXINT::ptr() };
    exint.intsts().write(|w| unsafe { w.bits((1 << 13) | (1 << 14)) });
    // Gray-code transition table: +-1 per valid quarter step, 0 for bounce
    const TBL: [i8; 16] = [0, -1, 1, 0, 1, 0, 0, -1, -1, 0, 0, 1, 0, 1, -1, 0];
    let s = encoder_ab();
    let prev = ENC_STATE.swap(s, Ordering::Relaxed);
    ENC_COUNT.fetch_add(TBL[(prev << 2 | s) as usize] as i32, Ordering::Relaxed);
}

fn encoder_init(iomux: &pac::IOMUX, exint: &pac::EXINT) {
    // stock: inputs with pull-down, EXINT13/14 on both edges
    for pin in [13, 14] {
        pin_low(gpioc(), pin);
        pin_mode(gpioc(), pin, PinMode::InputPull);
    }
    // EXINT lines 13 and 14 -> port C
    iomux.exintc4().modify(|r, w| unsafe { w.bits((r.bits() & !(0xFF << 4)) | (2 << 4) | (2 << 8)) });
    ENC_STATE.store(encoder_ab(), Ordering::Relaxed);
    let lines = (1 << 13) | (1 << 14);
    exint.polcfg1().modify(|r, w| unsafe { w.bits(r.bits() | lines) });
    exint.polcfg2().modify(|r, w| unsafe { w.bits(r.bits() | lines) });
    exint.intsts().write(|w| unsafe { w.bits(lines) });
    exint.inten().modify(|r, w| unsafe { w.bits(r.bits() | lines) });
    unsafe { cortex_m::peripheral::NVIC::unmask(pac::Interrupt::EXTINT15_10) };
}

// ---------------------------------------------------------------- backlight PB6 (TMR4_CH1); buzzer PB9: see buzzer.rs

fn tmr4_init(crm: &pac::CRM, tmr: &pac::TMR4) {
    // identical to stock: 1 MHz tick, 500 counts = 2 kHz, PWM mode B, inverted outputs
    crm.apb1en().modify(|_, w| w.tmr4().set_bit());
    tmr.ctrl1().write(|w| unsafe { w.bits(0) });
    tmr.div().write(|w| unsafe { w.bits(143) });
    tmr.pr().write(|w| unsafe { w.bits(500) });
    tmr.cm1_output().write(|w| unsafe { w.bits(0x78) }); // CH1: PWM B, preload
    tmr.c1dt().write(|w| unsafe { w.bits(0) });
    tmr.cctrl().write(|w| unsafe { w.bits(0x0003) }); // CH1 on, inverted polarity (CH4 = PB9 now TMR11)
    tmr.ctrl1().write(|w| unsafe { w.bits(0x81) }); // PRBEN, TMREN
    pin_mode(gpiob(), 6, PinMode::AltFn);
    pin_mode(gpiob(), 9, PinMode::AltFn);
}

/// Backlight level 0..=15 (stock scale).
pub fn backlight(level: u32) {
    let tmr = unsafe { &*pac::TMR4::ptr() };
    tmr.c1dt().write(|w| unsafe { w.bits((level.min(15) * 30) as u16) });
}


pub struct BoardPeripherals<'a> {
    pub crm: &'a pac::CRM,
    pub iomux: &'a pac::IOMUX,
    pub exint: &'a pac::EXINT,
    pub tmr4: &'a pac::TMR4,
}

/// Keys, encoder, backlight/buzzer. Call after `power_stage_off` and the clock setup.
pub fn init(p: BoardPeripherals) {
    keys_init(p.iomux);
    pd_request(PdVoltage::STOCK); // PA15 usable only after JTAG is off (keys_init)
    encoder_init(p.iomux, p.exint);
    tmr4_init(p.crm, p.tmr4);
    crate::buzzer::init(p.crm, p.iomux);
}

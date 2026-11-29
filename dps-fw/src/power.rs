//! Power stage control, replicating the stock firmware step by step.
//!
//! | signal | pin  | timer        | off (FUN_08018ec8)   | on (FUN_0801a8b0)        |
//! |--------|------|--------------|----------------------|--------------------------|
//! | VSET   | PB14 | TMR9 CH1     | pwm(0 V) = 0         | calibrated pwm(Vset)     |
//! | ISET   | PB15 | TMR9 CH2     | pwm(0 A) = offset    | calibrated pwm(Iset)     |
//! | gate   | PA1  | TMR2 CH2     | 0 %                  | 180/361 = 50 % @ 400 kHz |
//! | PB8    | PB8  | TMR10 CH1    | 1800/3600 = 50 %     | 2491/3600 = 69 % @ 20 kHz|
//! | enable | PB11 | GPIO         | low                  | high                     |
//! | PB12   | PB12 | GPIO         | low                  | high                     |
//!
//! Stock order on: PB11, gate clock, 1 ms, VSET/ISET, PB8 duty, PB12.
//! Stock order off: VSET/ISET, gate clock, PB11, PB8 duty, PB12.
//!
//! Software protections run in the ADC interrupt (every 5 ms) via [`protect_tick`].

use core::cell::RefCell;
use core::sync::atomic::{AtomicBool, AtomicU32, AtomicU8, Ordering};

use at32f4xx_pac::at32f415::{self as pac, interrupt};
use critical_section::Mutex;
use dps_core::calib::Calibration;
use dps_core::meas::{PinVolts, convert};
use dps_core::protect::{self, Fault};
use dps_core::stock::Limits;

use crate::board::{PinMode, pin_high, pin_low, pin_mode};
use crate::clock::{delay_ms, millis};

const GATE_ON: u32 = 180; // TMR2 CH2, period 361
const PB8_OFF: u32 = 1800; // TMR10 CH1, period 3601
const PB8_ON: u32 = 2491;
/// OCP/OPP are ignored for this long after switching on (stock blanks 800 ms).
const BLANKING_MS: u32 = 800;

static ON: AtomicBool = AtomicBool::new(false);
static FAULT: AtomicU8 = AtomicU8::new(0);
/// Step-response trace: millis() of the last setpoint change (0 = no trace running).
#[cfg(feature = "trace")]
static TRACE_START: core::sync::atomic::AtomicU32 = core::sync::atomic::AtomicU32::new(0);
#[cfg(feature = "trace")]
const TRACE_MS: u32 = 1000;

struct Ctx {
    cal: Calibration,
    limits: Limits,
    v_set: f32,
    i_set: f32,
    on_since: u32,
}

static CTX: Mutex<RefCell<Option<Ctx>>> = Mutex::new(RefCell::new(None));

fn gpioa() -> &'static pac::gpioa::RegisterBlock { unsafe { &*pac::GPIOA::ptr() } }
fn gpiob() -> &'static pac::gpioa::RegisterBlock { unsafe { &*pac::GPIOB::ptr() } }
fn tmr9() -> &'static pac::tmr9::RegisterBlock { unsafe { &*pac::TMR9::ptr() } }
fn tmr2() -> &'static pac::tmr2::RegisterBlock { unsafe { &*pac::TMR2::ptr() } }
fn tmr10() -> &'static pac::tmr10::RegisterBlock { unsafe { &*pac::TMR10::ptr() } }

/// VSET/ISET compare values in 1/256 PWM steps. The TMR9 overflow interrupt turns the
/// fraction into a first-order sigma-delta sequence of N / N+1 per PWM period; behind the
/// RC filter (tau ~7 ms = 50 periods) one extra step is a ~0.04 mV ripple, while the mean
/// resolves 1/256 of a step (~7 uV on VSET instead of 1.8 mV).
static VSET_Q8: AtomicU32 = AtomicU32::new(0);
static ISET_Q8: AtomicU32 = AtomicU32::new(0);
static DITHER: AtomicBool = AtomicBool::new(true);
/// VSET actually applied (1/256 steps); falls towards `VSET_Q8` by at most
/// `VSET_RAMP_Q8` per PWM period (0 = no limit). Without a load, a fast downward step lets
/// the synchronous converter pump the output capacitor's charge back into the input: at
/// 12 V USB-PD input a 10.6 V -> 0.3 V step made the source shut down (input ~3 V for 1.3 s,
/// LVP trip).
static VSET_CUR_Q8: AtomicU32 = AtomicU32::new(0);
static VSET_RAMP_Q8: AtomicU32 = AtomicU32::new(0);
/// Default downward slew: 10.6 V -> 0.3 V tripped the 12 V and 9 V PD sources without a
/// limit and at 200 V/s, 100 V/s was fine at 9/12/20 V input; 50 V/s leaves a margin
/// (10 V in 0.2 s).
pub const DEFAULT_RAMP_V_PER_S: f32 = 50.0;
/// TMR9 periods per second (7.2 kHz PWM).
const PWM_HZ: f32 = 7200.0;

/// Debug: switch the sigma-delta dithering off (plain rounding) for comparisons.
pub fn set_dither(on: bool) {
    DITHER.store(on, Ordering::Relaxed);
}

/// Sets VSET/ISET at once (switching on/off, init).
fn set_vi_pwm(v_q8: u32, i_q8: u32) {
    critical_section::with(|_| {
        VSET_Q8.store(v_q8, Ordering::Relaxed);
        VSET_CUR_Q8.store(v_q8, Ordering::Relaxed);
        ISET_Q8.store(i_q8, Ordering::Relaxed);
    });
    // apply the integer part right away; the interrupt adds the dither from the next period
    tmr9().c1dt().write(|w| unsafe { w.bits((v_q8 >> 8) as _) });
    tmr9().c2dt().write(|w| unsafe { w.bits((i_q8 >> 8) as _) });
}

/// Setpoint change while on: upwards and ISET at once, VSET downwards along the ramp.
fn set_vi_pwm_ramped(v_q8: u32, i_q8: u32) {
    let ramp = VSET_RAMP_Q8.load(Ordering::Relaxed);
    if ramp == 0 || v_q8 >= VSET_CUR_Q8.load(Ordering::Relaxed) {
        set_vi_pwm(v_q8, i_q8);
        return;
    }
    VSET_Q8.store(v_q8, Ordering::Relaxed); // the interrupt walks VSET_CUR_Q8 down to it
    ISET_Q8.store(i_q8, Ordering::Relaxed);
    tmr9().c2dt().write(|w| unsafe { w.bits((i_q8 >> 8) as _) });
}

/// Maximum downward slew of the voltage setpoint in V/s (0 = unlimited).
pub fn set_ramp(volts_per_s: f32) {
    let k = critical_section::with(|cs| CTX.borrow(cs).borrow().as_ref().map(|c| c.cal.v_set.seg[1].k)).unwrap_or(555.0);
    let q = (volts_per_s.max(0.0) * k * 256.0 / PWM_HZ) as u32;
    VSET_RAMP_Q8.store(if volts_per_s > 0.0 { q.max(1) } else { 0 }, Ordering::Relaxed);
    defmt::info!("VSET down ramp {} V/s ({} q8 per period)", volts_per_s, q);
}

#[interrupt]
fn TMR1_BRK_TMR9() {
    static mut ACC_V: u32 = 0;
    static mut ACC_I: u32 = 0;
    let t = tmr9();
    t.ists().write(|w| unsafe { w.bits(0) }); // clear OVFIF (rc_w0)
    let dither = DITHER.load(Ordering::Relaxed);
    let step = |q: u32, acc: &mut u32| {
        if !dither {
            return ((q + 128) >> 8).min(dps_core::calib::SET_PWM_MAX as u32);
        }
        *acc += q & 0xFF;
        let carry = (*acc >> 8) & 1;
        *acc &= 0xFF;
        ((q >> 8) + carry).min(dps_core::calib::SET_PWM_MAX as u32)
    };
    // downward ramp of VSET
    let target = VSET_Q8.load(Ordering::Relaxed);
    let cur = VSET_CUR_Q8.load(Ordering::Relaxed);
    let ramp = VSET_RAMP_Q8.load(Ordering::Relaxed);
    let cur = if ramp != 0 && target < cur { cur.saturating_sub(ramp).max(target) } else { target };
    VSET_CUR_Q8.store(cur, Ordering::Relaxed);
    let v = step(cur, ACC_V);
    let i = step(ISET_Q8.load(Ordering::Relaxed), ACC_I);
    t.c1dt().write(|w| unsafe { w.bits(v as _) }); // preloaded: takes effect next period
    t.c2dt().write(|w| unsafe { w.bits(i as _) });
}

fn set_gate(on: bool) {
    tmr2().c2dt().write(|w| unsafe { w.bits(if on { GATE_ON } else { 0 } as _) });
}

fn set_pb8(duty: u32) {
    tmr10().c1dt().write(|w| unsafe { w.bits(duty as _) });
}

/// Configures the timers with the stock "off" values, then hands the pins to them.
/// `board::power_stage_off` must have run before (pins driven low as GPIO).
pub fn init(crm: &pac::CRM, iomux: &pac::IOMUX, cal: Calibration, limits: Limits) {
    crm.apb2en().modify(|_, w| w.tmr9().set_bit().tmr10().set_bit());
    crm.apb1en().modify(|_, w| w.tmr2().set_bit());
    // TMR9 on PB14/PB15 (TMR9_GMUX = 0b0010, as stock)
    iomux.remap3().modify(|r, w| unsafe { w.bits((r.bits() & !0xF) | 2) });

    // TMR9: 144 MHz, period 20000 -> 7.2 kHz; CH1/CH2 PWM mode B, inverted (stock 0x7878 / 0x33)
    let t = tmr9();
    t.ctrl1().write(|w| unsafe { w.bits(0) });
    t.div().write(|w| unsafe { w.bits(0) });
    t.pr().write(|w| unsafe { w.bits(20000) });
    t.cm1_output().write(|w| unsafe { w.bits(0x7878) });
    t.cctrl().write(|w| unsafe { w.bits(0x33) });
    t.ctrl1().write(|w| unsafe { w.bits(0x81) });

    // TMR2: 144 MHz, period 361 -> 400 kHz; CH2 PWM mode B, inverted (stock 0x7800 / 0x30)
    let t = tmr2();
    t.ctrl1().write(|w| unsafe { w.bits(0) });
    t.div().write(|w| unsafe { w.bits(0) });
    t.pr().write(|w| unsafe { w.bits(360) });
    t.cm1_output().write(|w| unsafe { w.bits(0x7800) });
    t.cctrl().write(|w| unsafe { w.bits(0x30) });
    t.ctrl1().write(|w| unsafe { w.bits(0x81) });

    // TMR10: 144 MHz / 2, period 3600 -> 20 kHz; CH1 PWM mode B, inverted (stock 0x78 / 0x03)
    let t = tmr10();
    t.ctrl1().write(|w| unsafe { w.bits(0) });
    t.div().write(|w| unsafe { w.bits(1) });
    t.pr().write(|w| unsafe { w.bits(3600) });
    t.cm1_output().write(|w| unsafe { w.bits(0x78) });
    t.cctrl().write(|w| unsafe { w.bits(0x03) });
    t.ctrl1().write(|w| unsafe { w.bits(0x81) });

    set_vi_pwm(cal.vset_pwm_q8(0.0), cal.iset_pwm_q8(0.0));
    // dithering interrupt on every TMR9 overflow (7.2 kHz), highest priority so the
    // longer USB/ADC handlers never delay a period's update
    tmr9().iden().write(|w| unsafe { w.bits(1) }); // OVFIEN
    unsafe {
        let mut nvic = cortex_m::Peripherals::steal().NVIC;
        nvic.set_priority(pac::Interrupt::TMR1_BRK_TMR9, 0x00);
        nvic.set_priority(pac::Interrupt::DMA1_CHANNEL1, 0x40);
        nvic.set_priority(pac::Interrupt::OTGFS, 0x80);
        nvic.set_priority(pac::Interrupt::EXTINT15_10, 0x80);
        cortex_m::peripheral::NVIC::unmask(pac::Interrupt::TMR1_BRK_TMR9);
    }
    set_gate(false);
    set_pb8(PB8_OFF);
    pin_low(gpiob(), 11);
    pin_low(gpiob(), 12);
    // hand PB14, PB15, PA1, PB8 to the timers
    pin_mode(gpiob(), 14, PinMode::AltFn);
    pin_mode(gpiob(), 15, PinMode::AltFn);
    pin_mode(gpioa(), 1, PinMode::AltFn);
    pin_mode(gpiob(), 8, PinMode::AltFn);

    critical_section::with(|cs| {
        CTX.borrow(cs).replace(Some(Ctx { cal, limits, v_set: 0.0, i_set: 0.0, on_since: 0 }));
    });
    set_ramp(DEFAULT_RAMP_V_PER_S);
}

pub fn is_on() -> bool {
    ON.load(Ordering::Relaxed)
}

/// Last fault that switched the output off (cleared by `output_on`).
pub fn last_fault() -> Option<Fault> {
    match FAULT.load(Ordering::Relaxed) {
        1 => Some(Fault::Ovp),
        2 => Some(Fault::Ocp),
        3 => Some(Fault::Opp),
        4 => Some(Fault::Otp),
        5 => Some(Fault::Lvp),
        _ => None,
    }
}

fn fault_code(f: Fault) -> u8 {
    match f {
        Fault::Ovp => 1,
        Fault::Ocp => 2,
        Fault::Opp => 3,
        Fault::Otp => 4,
        Fault::Lvp => 5,
    }
}

/// Stock "output on" sequence (FUN_0801a8b0).
pub fn output_on(v_set: f32, i_set: f32) {
    let ok = critical_section::with(|cs| {
        let mut ctx = CTX.borrow(cs).borrow_mut();
        let Some(c) = ctx.as_mut() else { return None };
        c.v_set = v_set;
        c.i_set = i_set;
        c.on_since = millis();
        Some((c.cal.vset_pwm_q8(v_set), c.cal.iset_pwm_q8(i_set)))
    });
    let Some((vp, ip)) = ok else { return };
    FAULT.store(0, Ordering::Relaxed);
    ON.store(true, Ordering::Relaxed); // protections active from the first step
    let seq = ON_SEQUENCE.load(Ordering::Relaxed);
    let (v0, _) = critical_section::with(|cs| {
        CTX.borrow(cs).borrow().as_ref().map_or((0, 0), |c| (c.cal.vset_pwm_q8(0.0), c.cal.iset_pwm_q8(0.0)))
    });
    match seq {
        // gate clock first, then the enable line
        1 => {
            set_gate(true);
            delay_ms(1);
            pin_high(gpiob(), 11);
            set_vi_pwm(vp, ip);
            set_pb8(PB8_ON);
            pin_high(gpiob(), 12);
        }
        // setpoints and PB8 first, then gate clock, then enable
        2 => {
            set_vi_pwm(vp, ip);
            set_pb8(PB8_ON);
            set_gate(true);
            delay_ms(1);
            pin_high(gpiob(), 11);
            pin_high(gpiob(), 12);
        }
        // stock order, but VSET ramps up over 20 ms
        3 => {
            pin_high(gpiob(), 11);
            set_gate(true);
            delay_ms(1);
            set_vi_pwm(v0, ip);
            set_pb8(PB8_ON);
            pin_high(gpiob(), 12);
            for k in 1..=20u32 {
                delay_ms(1);
                let v = v0 + vp.saturating_sub(v0) * k / 20;
                set_vi_pwm(v, ip);
            }
        }
        // 0: stock FUN_0801a8b0
        _ => {
            pin_high(gpiob(), 11);
            set_gate(true);
            delay_ms(1);
            set_vi_pwm(vp, ip);
            set_pb8(PB8_ON);
            pin_high(gpiob(), 12);
        }
    }
    defmt::info!("output ON (seq {}): {} V / {} A (pwm {} / {})", seq, v_set, i_set, vp, ip);
}

/// Switch-on sequence variant for experiments (0 = stock), see `output_on`.
static ON_SEQUENCE: AtomicU8 = AtomicU8::new(0);

pub fn set_on_sequence(n: u8) {
    ON_SEQUENCE.store(n.min(3), Ordering::Relaxed);
}

/// Replaces the calibration; the current setpoints are re-applied with it.
/// New protection limits (active immediately).
pub fn set_limits(limits: Limits) {
    critical_section::with(|cs| {
        if let Some(c) = CTX.borrow(cs).borrow_mut().as_mut() {
            c.limits = limits;
        }
    });
    defmt::info!(
        "limits: OVP {} V, OCP {} A, OPP {} W, OTP {} C, LVP {} V",
        limits.ovp_v,
        limits.ocp_a,
        limits.opp_w,
        limits.otp_c,
        limits.lvp_v
    );
}

pub fn set_calibration(cal: Calibration) {
    let pwm = critical_section::with(|cs| {
        let mut ctx = CTX.borrow(cs).borrow_mut();
        let c = ctx.as_mut()?;
        c.cal = cal;
        Some((c.cal.vset_pwm_q8(c.v_set), c.cal.iset_pwm_q8(c.i_set)))
    });
    if let Some((vp, ip)) = pwm
        && is_on()
    {
        set_vi_pwm_ramped(vp, ip);
    }
}

/// New setpoints; applied to the PWM immediately while the output is on.
/// (The stock firmware additionally pulses the gate clock when Vset drops by > 3 V,
/// FUN_0800ad10 - not replicated yet.)
pub fn set_setpoint(v_set: f32, i_set: f32) {
    let pwm = critical_section::with(|cs| {
        let mut ctx = CTX.borrow(cs).borrow_mut();
        let c = ctx.as_mut()?;
        c.v_set = v_set;
        c.i_set = i_set;
        Some((c.cal.vset_pwm_q8(v_set), c.cal.iset_pwm_q8(i_set)))
    });
    if let Some((vp, ip)) = pwm
        && is_on()
    {
        set_vi_pwm_ramped(vp, ip);
        #[cfg(feature = "trace")]
        TRACE_START.store(millis().max(1), Ordering::Relaxed);
        defmt::info!("setpoint -> {} V / {} A (pwm {} / {})", v_set, i_set, vp, ip);
    }
}

#[cfg(feature = "trace")]
/// Logs the output voltage pin every 5 ms for `TRACE_MS` after a setpoint change
/// (called from the ADC interrupt), to see how fast the output follows.
pub fn trace_tick(pins: &PinVolts) {
    let t0 = TRACE_START.load(Ordering::Relaxed);
    if t0 == 0 {
        return;
    }
    let dt = millis().wrapping_sub(t0);
    if dt > TRACE_MS {
        TRACE_START.store(0, Ordering::Relaxed);
        return;
    }
    defmt::info!("trace {=u32} ms: Vout pin {} V, PB1 {} V", dt, pins[1], pins[4]);
}

/// Stock "output off" sequence (FUN_08018ec8). Safe to call from interrupts.
pub fn output_off() {
    let vi = critical_section::with(|cs| {
        CTX.borrow(cs).borrow().as_ref().map(|c| (c.cal.vset_pwm_q8(0.0), c.cal.iset_pwm_q8(0.0)))
    });
    let (vp, ip) = vi.unwrap_or((0, 0));
    set_vi_pwm(vp, ip);
    set_gate(false);
    pin_low(gpiob(), 11);
    set_pb8(PB8_OFF);
    pin_low(gpiob(), 12);
    ON.store(false, Ordering::Relaxed);
}

/// Called from the ADC interrupt with fresh averages (every 5 ms).
pub fn protect_tick(pins: &PinVolts) {
    if !is_on() {
        return;
    }
    let fault = critical_section::with(|cs| {
        let ctx = CTX.borrow(cs).borrow();
        let c = ctx.as_ref()?;
        let m = convert(pins, Some(&c.cal), c.v_set);
        let t = protect::ntc_celsius(pins[3]);
        let fault = protect::check(&m, t, &c.limits)?;
        let blanked = millis().wrapping_sub(c.on_since) < BLANKING_MS;
        if blanked && matches!(fault, Fault::Ocp | Fault::Opp) { None } else { Some(fault) }
    });
    if let Some(f) = fault {
        output_off();
        FAULT.store(fault_code(f), Ordering::Relaxed);
        defmt::warn!("protection {}: output OFF", f.label());
    }
}

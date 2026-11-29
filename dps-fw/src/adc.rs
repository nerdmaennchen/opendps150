//! Continuous measurement: TMR1 CH1 triggers an ADC1 scan of all five channels at
//! `SCAN_HZ`, DMA1 channel 1 writes them into a circular buffer, and the half/full
//! transfer interrupt publishes the average of each completed half.
//!
//! Same chain as the stock firmware (TMR1_CH1 -> ADC1 scan -> DMA1_CH1), but 10 kHz
//! instead of 5 kHz scans and averaging in integer math inside the interrupt.

use core::cell::UnsafeCell;
use core::sync::atomic::{AtomicBool, AtomicU32, Ordering};

use at32f4xx_pac::at32f415::{self as pac, interrupt};

use crate::board::{PinMode, pin_mode};

/// Channel order in the scan (stock order): CH0 PA0, CH2 PA2, CH3 PA3, CH4 PA4, CH9 PB1.
pub const CHANNELS: usize = 5;
const ADC_CH: [u32; CHANNELS] = [0, 2, 3, 4, 9];

// Scan order = `dps_core::meas::PinVolts`: Vin, Vout, Iout, temp (NTC?), status.

pub const SCAN_HZ: u32 = 10_000;
const SCANS_PER_HALF: usize = 50; // -> 200 averaged updates per second
const BUF_LEN: usize = 2 * SCANS_PER_HALF * CHANNELS;

/// ADC reference (VDDA); the stock firmware also assumes 3.3 V.
pub const VREF: f32 = 3.3;

struct DmaBuffer(UnsafeCell<[u16; BUF_LEN]>);
// Written by DMA, read only by the DMA interrupt for the half DMA is not writing.
unsafe impl Sync for DmaBuffer {}
static BUF: DmaBuffer = DmaBuffer(UnsafeCell::new([0; BUF_LEN]));

/// Latest per-channel average in 1/16 LSB (0..=65520).
static AVG_X16: [AtomicU32; CHANNELS] = [const { AtomicU32::new(0) }; CHANNELS];
/// Number of completed half buffers (for "fresh data" checks and rate display).
static UPDATES: AtomicU32 = AtomicU32::new(0);

/// 100 ms averages (20 half buffers = 1000 scans) in 1/16 LSB, for display and SCPI.
static SLOW_X16: [AtomicU32; CHANNELS] = [const { AtomicU32::new(0) }; CHANNELS];
const SLOW_HALVES: u32 = 20;

/// 100 ms averages as pin voltages (about 4.5x less noise than `pin_volts`).
pub fn pin_volts_slow() -> [f32; CHANNELS] {
    core::array::from_fn(|i| SLOW_X16[i].load(Ordering::Relaxed) as f32 * (VREF / (4096.0 * 16.0)))
}

/// Latest 5 ms averages as pin voltages (protections).
#[cfg_attr(not(feature = "power"), allow(dead_code))]
pub fn pin_volts() -> [f32; CHANNELS] {
    core::array::from_fn(|i| AVG_X16[i].load(Ordering::Relaxed) as f32 * (VREF / (4096.0 * 16.0)))
}

// ---------------------------------------------------------------- binary stream
//
// `MEAS:STREam ON`: every completed half buffer (5 ms) goes out as one IEEE 488.2 definite
// length block `#3244<payload>\n`. Payload, little endian:
//   0  "DPSS"            magic
//   4  u32 seq           block counter (gaps = blocks dropped because the host was slow)
//   8  u32 scan_hz       samples per second per channel
//  12  u16 n             samples in this block
//  14  u16 flags         bit 0: blocks were dropped before this one
//  16  f32 v_k, v_d      Vout[V] = raw * v_k + v_d
//  24  f32 i0_k, i0_d    Iout[A] = raw * i0_k + i0_d   (raw <  i_thr)
//  32  f32 i1_k, i1_d    Iout[A] = raw * i1_k + i1_d   (raw >= i_thr)
//  40  u16 i_thr, u16 0
//  44  n x (u16 vout_raw, u16 iout_raw)

const STREAM_N: usize = SCANS_PER_HALF;
const STREAM_PAYLOAD: usize = 44 + 4 * STREAM_N;
const _: () = assert!(STREAM_PAYLOAD == 244, "update the block header digits");
const STREAM_HEADER: &[u8] = b"#3244";

static STREAM_ON: AtomicBool = AtomicBool::new(false);
static STREAM_SEQ: AtomicU32 = AtomicU32::new(0);
static STREAM_DROPPED: AtomicBool = AtomicBool::new(false);
/// v_k, v_d, i0_k, i0_d, i1_k, i1_d as f32 bits, then i_thr (raw counts)
static STREAM_SCALE: [AtomicU32; 7] = [const { AtomicU32::new(0) }; 7];

pub fn set_stream(on: bool) {
    STREAM_DROPPED.store(false, Ordering::Relaxed);
    STREAM_ON.store(on, Ordering::Relaxed);
}

pub fn stream_on() -> bool {
    STREAM_ON.load(Ordering::Relaxed)
}

/// Conversion for the stream header, in pin volts: value = pin_v * k + d.
pub fn set_stream_scale(v: (f32, f32), i0: (f32, f32), i1: (f32, f32), i_thr_pin_v: f32) {
    let lsb = VREF / 4096.0;
    let vals = [v.0 * lsb, v.1, i0.0 * lsb, i0.1, i1.0 * lsb, i1.1];
    for (a, x) in STREAM_SCALE.iter().zip(vals) {
        a.store(x.to_bits(), Ordering::Relaxed);
    }
    STREAM_SCALE[6].store((i_thr_pin_v / lsb) as u32, Ordering::Relaxed);
}

fn stream_block(part: &[u16]) {
    let mut p = [0u8; STREAM_PAYLOAD];
    p[0..4].copy_from_slice(b"DPSS");
    p[4..8].copy_from_slice(&STREAM_SEQ.fetch_add(1, Ordering::Relaxed).to_le_bytes());
    p[8..12].copy_from_slice(&SCAN_HZ.to_le_bytes());
    p[12..14].copy_from_slice(&(STREAM_N as u16).to_le_bytes());
    p[14..16].copy_from_slice(&(STREAM_DROPPED.load(Ordering::Relaxed) as u16).to_le_bytes());
    for (i, a) in STREAM_SCALE[..6].iter().enumerate() {
        p[16 + 4 * i..20 + 4 * i].copy_from_slice(&a.load(Ordering::Relaxed).to_le_bytes());
    }
    p[40..42].copy_from_slice(&(STREAM_SCALE[6].load(Ordering::Relaxed) as u16).to_le_bytes());
    for (k, scan) in part.chunks_exact(CHANNELS).enumerate() {
        let o = 44 + 4 * k;
        p[o..o + 2].copy_from_slice(&(scan[1] & 0xFFF).to_le_bytes()); // Vout (PA2)
        p[o + 2..o + 4].copy_from_slice(&(scan[2] & 0xFFF).to_le_bytes()); // Iout (PA3)
    }
    let ok = crate::usb::try_write_all(&[STREAM_HEADER, &p, b"\n"]);
    STREAM_DROPPED.store(!ok, Ordering::Relaxed);
}

pub fn update_count() -> u32 {
    UPDATES.load(Ordering::Relaxed)
}

#[interrupt]
fn DMA1_CHANNEL1() {
    static mut SLOW_SUM: [u32; CHANNELS] = [0; CHANNELS];
    static mut SLOW_N: u32 = 0;
    let dma = unsafe { &*pac::DMA1::ptr() };
    let sts = dma.sts().read().bits();
    // channel 1 flags: GF bit0, FDTF bit1, HDTF bit2, DTERRF bit3
    dma.clr().write(|w| unsafe { w.bits(0xF) });
    let half = if sts & (1 << 1) != 0 {
        1
    } else if sts & (1 << 2) != 0 {
        0
    } else {
        return;
    };
    let buf = unsafe { &*BUF.0.get() };
    let part = &buf[half * SCANS_PER_HALF * CHANNELS..][..SCANS_PER_HALF * CHANNELS];
    let mut sum = [0u32; CHANNELS];
    for scan in part.chunks_exact(CHANNELS) {
        for (s, v) in sum.iter_mut().zip(scan) {
            *s += (*v & 0xFFF) as u32;
        }
    }
    for (a, s) in AVG_X16.iter().zip(sum) {
        a.store(s * 16 / SCANS_PER_HALF as u32, Ordering::Relaxed);
    }
    for (acc, s) in SLOW_SUM.iter_mut().zip(sum) {
        *acc += s;
    }
    *SLOW_N += 1;
    if *SLOW_N == SLOW_HALVES {
        for (out, acc) in SLOW_X16.iter().zip(SLOW_SUM.iter_mut()) {
            out.store(*acc * 16 / (SCANS_PER_HALF as u32 * SLOW_HALVES), Ordering::Relaxed);
            *acc = 0;
        }
        *SLOW_N = 0;
    }
    UPDATES.fetch_add(1, Ordering::Relaxed);
    if STREAM_ON.load(Ordering::Relaxed) && crate::usb::is_open() {
        stream_block(part);
    }
    #[cfg(feature = "power")]
    {
        let pins = pin_volts();
        crate::power::protect_tick(&pins);
        #[cfg(feature = "trace")]
        crate::power::trace_tick(&pins);
    }
}

pub struct AdcPeripherals<'a> {
    pub crm: &'a pac::CRM,
    pub adc: &'a pac::ADC1,
    pub dma: &'a pac::DMA1,
    pub tmr1: &'a pac::TMR1,
    pub gpioa: &'a pac::GPIOA,
    pub gpiob: &'a pac::GPIOB,
}

pub fn start(p: AdcPeripherals) {
    p.crm.apb2en().modify(|_, w| w.adc1().set_bit().tmr1().set_bit());
    p.crm.ahben().modify(|_, w| w.dma1().set_bit());
    for pin in [0, 2, 3, 4] {
        pin_mode(p.gpioa, pin, PinMode::Analog);
    }
    pin_mode(p.gpiob, 1, PinMode::Analog);

    // ---- ADC1: scan of 5 channels, 239.5 cycles each (as stock), DMA, TMR1_CH1 trigger
    let adc = p.adc;
    adc.ctrl2().write(|w| unsafe { w.bits(0) });
    adc.ctrl1().write(|w| unsafe { w.bits(1 << 8) }); // SQEN
    adc.spt2().write(|w| unsafe { w.bits(0x3FFF_FFFF) });
    adc.osq1().write(|w| unsafe { w.bits(((CHANNELS as u32) - 1) << 20) });
    let seq = ADC_CH.iter().enumerate().fold(0, |acc, (i, ch)| acc | ch << (5 * i));
    adc.osq3().write(|w| unsafe { w.bits(seq) });
    adc.ctrl2().write(|w| w.adcen().set_bit());
    crate::clock::delay_ms(2);
    adc.ctrl2().modify(|_, w| w.adcalinit().set_bit());
    while adc.ctrl2().read().adcalinit().bit_is_set() {}
    adc.ctrl2().modify(|_, w| w.adcal().set_bit());
    while adc.ctrl2().read().adcal().bit_is_set() {}

    // ---- DMA1 channel 1: ADC1_ODT -> BUF, 16 bit, circular, half + full interrupts
    let ch = p.dma.channel1();
    ch.ctrl().write(|w| unsafe { w.bits(0) });
    ch.paddr().write(|w| unsafe { w.bits(adc.odt().as_ptr() as u32) });
    ch.maddr().write(|w| unsafe { w.bits(BUF.0.get() as u32) });
    ch.dtcnt().write(|w| unsafe { w.bits(BUF_LEN as u16) });
    p.dma.clr().write(|w| unsafe { w.bits(0xF) });
    // CHPL high (2<<12), MWIDTH 16 (1<<10), PWIDTH 16 (1<<8), MINCM, LM (circular), HDTIEN, FDTIEN, CHEN
    ch.ctrl().write(|w| unsafe {
        w.bits((2 << 12) | (1 << 10) | (1 << 8) | (1 << 7) | (1 << 5) | (1 << 2) | (1 << 1) | 1)
    });
    unsafe { cortex_m::peripheral::NVIC::unmask(pac::Interrupt::DMA1_CHANNEL1) };

    // ADCEN + OCDMAEN + OCTEN, OCTESEL = 000 (TMR1_CH1 event)
    adc.ctrl2().write(|w| unsafe { w.bits(1 | (1 << 8) | (1 << 20)) });

    // ---- TMR1: 1 MHz tick, CH1 PWM as trigger source (no pin: PA8 stays an input)
    let tmr = p.tmr1;
    tmr.ctrl1().write(|w| unsafe { w.bits(0) });
    tmr.div().write(|w| unsafe { w.bits(143) });
    tmr.pr().write(|w| unsafe { w.bits((1_000_000 / SCAN_HZ - 1) as u16) });
    tmr.c1dt().write(|w| unsafe { w.bits((1_000_000 / SCAN_HZ / 2) as u16) });
    tmr.cm1_output().write(|w| unsafe { w.bits(0x60) }); // PWM mode A
    tmr.cctrl().write(|w| unsafe { w.bits(0x1) }); // C1EN
    tmr.brk().write(|w| unsafe { w.bits(1 << 15) }); // OEN (advanced timer outputs on)
    tmr.ctrl1().write(|w| unsafe { w.bits(1) }); // TMREN
}

//! USB CDC-ACM (virtual serial port) on the AT32F415 OTGFS1 core (Synopsys DWC2, same
//! register layout as the STM32 OTG_FS, driven by `synopsys-usb-otg`).
//!
//! The OTGFS interrupt polls the stack, collects received bytes into lines and drains
//! the transmit queue; the main loop takes complete lines and queues responses.

use core::cell::RefCell;
use core::fmt::Write;
use core::sync::atomic::{AtomicBool, AtomicU32, Ordering};

use at32f4xx_pac::at32f415::{self as pac, interrupt};
use critical_section::Mutex;
use heapless::{Deque, String, Vec};
use synopsys_usb_otg::{UsbBus, UsbPeripheral};
use usb_device::bus::UsbBusAllocator;
use usb_device::prelude::*;
use usbd_serial::SerialPort;

/// pid.codes test VID/PID for open-source hardware during development.
const VID: u16 = 0x1209;
const PID: u16 = 0x0001;

/// Value written to the core ID register (GUID on the AT32, CID on STM32) before the driver
/// reads it: `synopsys-usb-otg` picks VBUS handling and some quirks from it. 0x1000 selects
/// the F105/F107-style path, which sets GCCFG bit 21 (= VBUSIG on the AT32: ignore VBUS).
const CORE_ID: u32 = 0x0000_1000;

pub const LINE_MAX: usize = 320; // room for RTTTL melodies
const TX_CAP: usize = 4096;

/// The OTGFS1 core of the AT32F415.
pub struct Otg;
unsafe impl Send for Otg {}
unsafe impl Sync for Otg {}

static ORIGINAL_CORE_ID: AtomicU32 = AtomicU32::new(0);
/// Host has the port open (DTR set).
static OPEN: AtomicBool = AtomicBool::new(false);

unsafe impl UsbPeripheral for Otg {
    const REGISTERS: *const () = 0x5000_0000 as *const ();
    const HIGH_SPEED: bool = false;
    const FIFO_DEPTH_WORDS: usize = 320; // 1.25 KB
    const ENDPOINT_COUNT: usize = 4; // EP0..EP3 (DIEPTXF1..3)

    fn enable() {
        let crm = unsafe { &*pac::CRM::ptr() };
        crm.ahben().modify(|_, w| w.otgfs1().set_bit());
        crm.ahbrst().modify(|r, w| unsafe { w.bits(r.bits() | (1 << 12)) });
        crm.ahbrst().modify(|r, w| unsafe { w.bits(r.bits() & !(1 << 12)) });
        let guid = (0x5000_003C) as *mut u32;
        unsafe {
            ORIGINAL_CORE_ID.store(guid.read_volatile(), Ordering::Relaxed);
            guid.write_volatile(CORE_ID);
        }
    }

    fn ahb_frequency_hz(&self) -> u32 {
        crate::clock::SYSCLK_HZ
    }
}

type Bus = UsbBus<Otg>;

struct Usb {
    dev: UsbDevice<'static, Bus>,
    serial: SerialPort<'static, Bus>,
}

static USB: Mutex<RefCell<Option<Usb>>> = Mutex::new(RefCell::new(None));
/// Bytes of the line currently being received.
static RX_LINE: Mutex<RefCell<Vec<u8, LINE_MAX>>> = Mutex::new(RefCell::new(Vec::new()));
/// Complete received lines.
static RX_LINES: Mutex<RefCell<Deque<Vec<u8, LINE_MAX>, 4>>> = Mutex::new(RefCell::new(Deque::new()));
static TX: Mutex<RefCell<Deque<u8, TX_CAP>>> = Mutex::new(RefCell::new(Deque::new()));

pub fn init() {
    static mut EP_MEMORY: [u32; 320] = [0; 320];
    static mut ALLOC: Option<UsbBusAllocator<Bus>> = None;
    static mut SERIAL_NO: String<24> = String::new();

    // UID (96 bit) as serial number
    let uid = unsafe { core::slice::from_raw_parts(0x1FFF_F7E8 as *const u32, 3) };
    // SAFETY: init() runs once, before the OTGFS interrupt is unmasked.
    let (alloc, serial_no) = unsafe {
        let s = &mut *core::ptr::addr_of_mut!(SERIAL_NO);
        let _ = write!(s, "{:08X}{:08X}{:08X}", uid[0], uid[1], uid[2]);
        let ep = &mut *core::ptr::addr_of_mut!(EP_MEMORY);
        let a = &mut *core::ptr::addr_of_mut!(ALLOC);
        *a = Some(UsbBus::new(Otg, ep));
        (a.as_ref().unwrap(), s.as_str())
    };

    let serial = SerialPort::new(alloc);
    let dev = UsbDeviceBuilder::new(alloc, UsbVidPid(VID, PID))
        .strings(&[StringDescriptors::default()
            .manufacturer("opendps150")
            .product("DPS-150 open firmware")
            .serial_number(serial_no)])
        .unwrap()
        .device_class(usbd_serial::USB_CLASS_CDC)
        .max_packet_size_0(64)
        .unwrap()
        .build();

    // The AT32 needs both VBUSIG (bit 21, ignore VBUS: PA9, the STM32 VBUS sense pin, is
    // USART1 TX here) and BVALIDSESEN (bit 19) to connect the D+ pull-up - found by
    // experiment: VBUSIG alone never connects, BVALIDSESEN without VBUSIG disconnects.
    // PWRDOWN (bit 16) = transceiver on. The 0x1000 driver path already sets all three.
    let gccfg = (0x5000_0038) as *mut u32;
    unsafe { gccfg.write_volatile(gccfg.read_volatile() | (1 << 21) | (1 << 19) | (1 << 16)) };

    critical_section::with(|cs| USB.borrow(cs).replace(Some(Usb { dev, serial })));
    defmt::info!(
        "USB: core id reg was {=u32:#x}, now {=u32:#x}; serial {=str}",
        ORIGINAL_CORE_ID.load(Ordering::Relaxed),
        CORE_ID,
        serial_no
    );
    unsafe { cortex_m::peripheral::NVIC::unmask(pac::Interrupt::OTGFS) };
}

#[interrupt]
fn OTGFS() {
    critical_section::with(|cs| {
        let mut usb = USB.borrow(cs).borrow_mut();
        let Some(u) = usb.as_mut() else { return };
        if u.dev.poll(&mut [&mut u.serial]) {
            let mut buf = [0u8; 64];
            if let Ok(n) = u.serial.read(&mut buf) {
                let mut line = RX_LINE.borrow(cs).borrow_mut();
                let mut lines = RX_LINES.borrow(cs).borrow_mut();
                for &b in &buf[..n] {
                    if b == b'\n' || b == b'\r' {
                        if !line.is_empty() {
                            let _ = lines.push_back(line.clone());
                            line.clear();
                        }
                    } else if line.push(b).is_err() {
                        line.clear(); // overlong line: drop it
                    }
                }
            }
        }
        HOST.store(u.dev.state() == UsbDeviceState::Configured, Ordering::Relaxed);
        let open = u.serial.dtr();
        if !open && OPEN.load(Ordering::Relaxed) {
            TX.borrow(cs).borrow_mut().clear(); // nobody listens: drop stale data
        }
        OPEN.store(open, Ordering::Relaxed);
        flush(&mut u.serial, &mut TX.borrow(cs).borrow_mut());
    });
}

static HOST: AtomicBool = AtomicBool::new(false);

/// True while a host (PC) has configured the device, i.e. the micro-USB data port is
/// connected to a computer and its ground.
#[cfg_attr(not(feature = "power"), allow(dead_code))]
pub fn host_connected() -> bool {
    HOST.load(Ordering::Relaxed)
}

/// True while a host program has the serial port open (DTR asserted).
pub fn is_open() -> bool {
    OPEN.load(Ordering::Relaxed)
}

/// Queues all of `parts` (concatenated) or nothing; for binary blocks that must not be cut.
pub fn try_write_all(parts: &[&[u8]]) -> bool {
    critical_section::with(|cs| {
        let mut tx = TX.borrow(cs).borrow_mut();
        let len: usize = parts.iter().map(|p| p.len()).sum();
        if tx.capacity() - tx.len() < len {
            return false;
        }
        for p in parts {
            for &b in *p {
                let _ = tx.push_back(b);
            }
        }
        if let Some(u) = USB.borrow(cs).borrow_mut().as_mut() {
            flush(&mut u.serial, &mut tx);
        }
        true
    })
}

fn flush(serial: &mut SerialPort<'static, Bus>, tx: &mut Deque<u8, TX_CAP>) {
    while !tx.is_empty() {
        let (a, _) = tx.as_slices();
        let chunk = &a[..a.len().min(64)];
        match serial.write(chunk) {
            Ok(n) if n > 0 => {
                for _ in 0..n {
                    tx.pop_front();
                }
            }
            _ => break, // endpoint busy; the next interrupt continues
        }
    }
}

/// Next complete received line, if any.
pub fn take_line() -> Option<Vec<u8, LINE_MAX>> {
    critical_section::with(|cs| RX_LINES.borrow(cs).borrow_mut().pop_front())
}

/// Queues bytes for sending; returns how many fit. Data is sent from the interrupt.
pub fn write(data: &[u8]) -> usize {
    let n = critical_section::with(|cs| {
        let mut tx = TX.borrow(cs).borrow_mut();
        let mut n = 0;
        for &b in data {
            if tx.push_back(b).is_err() {
                break;
            }
            n += 1;
        }
        // try right away (the interrupt only fires on bus events)
        if let Some(u) = USB.borrow(cs).borrow_mut().as_mut() {
            flush(&mut u.serial, &mut tx);
        }
        n
    });
    n
}

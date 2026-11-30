//! Writing our own config sector (0x0803F000..0x0803F7FF) of the internal flash.
//!
//! Hard rule: nothing outside that sector is ever erased or programmed. The last sector
//! (0x0803F800) holds the stock settings page and the bootloader's start flag.
//!
//! The flash has one bank, so the CPU stalls (interrupts too) while a sector is erased
//! (some ms) - callers only save with the output switched off.

use at32f4xx_pac::at32f415 as pac;

pub const SECTOR: u32 = 0x0803_F000;
pub const SECTOR_LEN: u32 = 0x800;

const KEY1: u32 = 0x4567_0123;
const KEY2: u32 = 0xCDEF_89AB;
// FLASH_STS
const OBF: u32 = 1 << 0;
const PRGMERR: u32 = 1 << 2;
const EPPERR: u32 = 1 << 4;
const ODF: u32 = 1 << 5;
// FLASH_CTRL
const FPRGM: u32 = 1 << 0;
const SECERS: u32 = 1 << 1;
const ERSTR: u32 = 1 << 6;
const OPLK: u32 = 1 << 7;

#[derive(Clone, Copy, Debug, PartialEq, Eq, defmt::Format)]
pub enum Error {
    /// address outside our sector - refused before touching anything
    OutOfSector,
    /// programming error (location not erased) or write protection
    Program,
    Verify,
}

fn regs() -> &'static pac::flash::RegisterBlock {
    unsafe { &*pac::FLASH::ptr() }
}

fn wait_idle() -> Result<(), Error> {
    let f = regs();
    while f.sts().read().bits() & OBF != 0 {}
    let s = f.sts().read().bits();
    f.sts().write(|w| unsafe { w.bits(PRGMERR | EPPERR | ODF) });
    if s & (PRGMERR | EPPERR) != 0 { Err(Error::Program) } else { Ok(()) }
}

fn unlock() {
    let f = regs();
    if f.ctrl().read().bits() & OPLK != 0 {
        f.unlock().write(|w| unsafe { w.bits(KEY1) });
        f.unlock().write(|w| unsafe { w.bits(KEY2) });
    }
}

fn lock() {
    regs().ctrl().modify(|r, w| unsafe { w.bits(r.bits() | OPLK) });
}

/// Erases our sector and writes `data` (length rounded up to halfwords) at its start.
pub fn write_sector(data: &[u8]) -> Result<(), Error> {
    if data.len() as u32 > SECTOR_LEN {
        return Err(Error::OutOfSector);
    }
    let f = regs();
    unlock();
    let result = (|| {
        wait_idle()?;
        // sector erase
        f.ctrl().write(|w| unsafe { w.bits(SECERS) });
        f.addr().write(|w| unsafe { w.bits(SECTOR) });
        f.ctrl().write(|w| unsafe { w.bits(SECERS | ERSTR) });
        wait_idle()?;
        f.ctrl().write(|w| unsafe { w.bits(0) });
        // program halfwords
        for (i, chunk) in data.chunks(2).enumerate() {
            let hw = u16::from_le_bytes([chunk[0], *chunk.get(1).unwrap_or(&0xFF)]);
            let addr = SECTOR + 2 * i as u32;
            debug_assert!(addr < SECTOR + SECTOR_LEN);
            f.ctrl().write(|w| unsafe { w.bits(FPRGM) });
            unsafe { core::ptr::write_volatile(addr as *mut u16, hw) };
            wait_idle()?;
        }
        f.ctrl().write(|w| unsafe { w.bits(0) });
        Ok(())
    })();
    lock();
    result?;
    if read(data.len()) != data { Err(Error::Verify) } else { Ok(()) }
}

/// Programs `data` at `offset` inside our sector without erasing (only into erased flash:
/// each halfword stalls the CPU for some 10 us, so this is fine with the output on).
pub fn program(offset: usize, data: &[u8]) -> Result<(), Error> {
    if offset % 2 != 0 || offset + data.len() > SECTOR_LEN as usize {
        return Err(Error::OutOfSector);
    }
    let target = unsafe { core::slice::from_raw_parts((SECTOR as usize + offset) as *const u8, data.len()) };
    if target.iter().any(|&b| b != 0xFF) {
        return Err(Error::Program);
    }
    let f = regs();
    unlock();
    let result = (|| {
        wait_idle()?;
        for (i, chunk) in data.chunks(2).enumerate() {
            let hw = u16::from_le_bytes([chunk[0], *chunk.get(1).unwrap_or(&0xFF)]);
            let addr = SECTOR + (offset + 2 * i) as u32;
            debug_assert!(addr < SECTOR + SECTOR_LEN);
            f.ctrl().write(|w| unsafe { w.bits(FPRGM) });
            unsafe { core::ptr::write_volatile(addr as *mut u16, hw) };
            wait_idle()?;
        }
        f.ctrl().write(|w| unsafe { w.bits(0) });
        Ok(())
    })();
    lock();
    result?;
    if target != data { Err(Error::Verify) } else { Ok(()) }
}

/// `len` bytes of our sector from `offset`.
pub fn read_at(offset: usize, len: usize) -> &'static [u8] {
    let offset = offset.min(SECTOR_LEN as usize);
    unsafe { core::slice::from_raw_parts((SECTOR as usize + offset) as *const u8, len.min(SECTOR_LEN as usize - offset)) }
}

/// Erases our sector (no data left = "no record").
pub fn erase_sector() -> Result<(), Error> {
    write_sector(&[])
}

/// The first `len` bytes of our sector.
pub fn read(len: usize) -> &'static [u8] {
    unsafe { core::slice::from_raw_parts(SECTOR as *const u8, len.min(SECTOR_LEN as usize)) }
}

//! Enters the stock USB bootloader (USB drive mode) from the running firmware, without the
//! HOME key and without touching the flag in the stock settings sector.
//!
//! The bootloader (Keil build, 0x08000000..0x080077FF) decides in `main` (0x080035A0): five
//! times, 10 ms apart, it reads the flag at 0x0803FC00 and the HOME key (PB3, configured
//! by itself just before); flag 0 and HOME released = start the app. Everything after that
//! loop (0x080035EC) is the USB drive mode. So we replay its start-up up to the loop and
//! continue behind it:
//!
//! 1. peripherals back to their reset state, interrupts off, VTOR = 0x08000000
//! 2. MSP = its initial stack pointer, `SystemInit` (0x080014A9; switches to HICK first,
//!    so a running PLL is fine)
//! 3. its `__scatterload` table (0x08006168): `.data` unpacked by 0x080001AD, `.bss`
//!    cleared by 0x08000209
//! 4. `__rt_entry`'s library setup (0x08000575), `main`'s 16-byte frame and its four
//!    init calls (0x080037C5 with 3, 0x08003931, 0x08002AC1, 0x0800154D)
//! 5. jump to 0x080035ED
//!
//! All of these addresses belong to one bootloader build: `enter` is only allowed when the
//! bootloader area has exactly that content (`is_known`). After a file was copied, the
//! bootloader resets the chip and starts the app as usual.

use at32f4xx_pac::at32f415 as pac;

const START: usize = 0x0800_0000;
const LEN: usize = 0x7800;
/// CRC-32 (zlib) of 0x08000000..0x080077FF of the bootloader the addresses above are from.
const KNOWN_CRC: u32 = 0x2169_5B05;

/// The bootloader is the build `enter` was written for.
pub fn is_known() -> bool {
    let area = unsafe { core::slice::from_raw_parts(START as *const u8, LEN) };
    dps_core::config::crc32(area) == KNOWN_CRC
}

/// Resets the peripherals and runs the bootloader's USB drive mode. Only with the output
/// off and `is_known()`.
pub fn enter() -> ! {
    cortex_m::interrupt::disable();
    unsafe {
        // SysTick off, its pending flag cleared
        core::ptr::write_volatile(0xE000_E010 as *mut u32, 0);
        core::ptr::write_volatile(0xE000_ED04 as *mut u32, 1 << 25);
        // all NVIC interrupts disabled and their pending flags cleared
        for k in 0..3u32 {
            core::ptr::write_volatile((0xE000_E180 + 4 * k) as *mut u32, !0);
            core::ptr::write_volatile((0xE000_E280 + 4 * k) as *mut u32, !0);
        }
    }
    // every peripheral back to its reset state, like after power-on (USB detaches, the
    // GPIOs, power stage lines included, become inputs again)
    let crm = unsafe { &*pac::CRM::ptr() };
    crm.ahbrst().write(|w| unsafe { w.bits(!0) });
    crm.apb2rst().write(|w| unsafe { w.bits(!0) });
    crm.apb1rst().write(|w| unsafe { w.bits(!0) });
    crm.ahbrst().write(|w| unsafe { w.bits(0) });
    crm.apb2rst().write(|w| unsafe { w.bits(0) });
    crm.apb1rst().write(|w| unsafe { w.bits(0) });
    crm.apb1en().write(|w| unsafe { w.bits(0) });
    crm.apb2en().write(|w| unsafe { w.bits(0) });
    crm.ahben().write(|w| unsafe { w.bits(0x14) }); // reset value: SRAM + flash clocks
    unsafe {
        core::ptr::write_volatile(0xE000_ED08 as *mut u32, START as u32); // VTOR
        let sp = core::ptr::read_volatile(START as *const u32);
        core::arch::asm!(
            "dsb",
            "isb",
            "msr msp, {sp}",
            "cpsie i", // as after reset; nothing is enabled in the NVIC
            // SystemInit
            "movw r3, #0x14A9", "movt r3, #0x0800", "blx r3",
            // __scatterload: .data (unpack), .bss (zero)
            "movw r0, #0x6188", "movt r0, #0x0800",
            "movw r1, #0x0000", "movt r1, #0x2000",
            "movw r2, #0x01F4",
            "movw r3, #0x01AD", "movt r3, #0x0800", "blx r3",
            "movw r0, #0", "movw r1, #0x01F4", "movt r1, #0x2000",
            "movw r2, #0x21BC",
            "movw r3, #0x0209", "movt r3, #0x0800", "blx r3",
            // __rt_entry: library setup (leaves sp at the stack top)
            "movw r3, #0x0575", "movt r3, #0x0800", "blx r3",
            // main: its frame (push {{r2, r3, r4, lr}}; [sp, #4] = 0) and init calls
            "sub sp, #16",
            "movs r0, #0", "str r0, [sp, #4]",
            "movs r0, #3",
            "movw r3, #0x37C5", "movt r3, #0x0800", "blx r3",
            "movw r3, #0x3931", "movt r3, #0x0800", "blx r3",
            "movw r3, #0x2AC1", "movt r3, #0x0800", "blx r3",
            "movw r3, #0x154D", "movt r3, #0x0800", "blx r3",
            // behind the flag / HOME check: USB drive mode
            "movw r3, #0x35ED", "movt r3, #0x0800", "bx r3",
            sp = in(reg) sp,
            options(noreturn),
        );
    }
}

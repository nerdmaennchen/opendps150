//! ST7789 320x240 over SPI1 (PA5 SCK, PA7 MOSI, TX-only), PB0 RST, PB2 CS, PB10 DC.
//! Init sequence and SPI setup copied from the stock firmware (FUN_0800e2d8).

use at32f4xx_pac::at32f415 as pac;
use dps_ui::Canvas;

use crate::board::{PinMode, pin_high, pin_low, pin_mode};
use crate::clock::delay_ms;

const PIN_RST: u8 = 0; // PB0
const PIN_CS: u8 = 2; // PB2, pulsed high before every command (see `command`)
const PIN_DC: u8 = 10; // PB10: low = command, high = data

// SPI1_CTRL1 bits
const SLBEN: u32 = 1 << 15;
const SLBTD: u32 = 1 << 14;
const FBN: u32 = 1 << 11;
const SWCSEN: u32 = 1 << 9;
const SWCSIL: u32 = 1 << 8;
const SPIEN: u32 = 1 << 6;
const MSTEN: u32 = 1 << 2;
const CLKPOL: u32 = 1 << 1;
const CLKPHA: u32 = 1 << 0;

/// Init sequence (command, parameters), delays handled separately.
const INIT: &[(u8, &[u8])] = &[
    (0x36, &[0x60]), // MADCTL: landscape, as stock
    (0x3A, &[0x05]), // 16 bit/pixel
    (0xB2, &[0x0C, 0x0C, 0x00, 0x33, 0x33]),
    (0xB7, &[0x35]),
    (0xBB, &[0x28]),
    (0xC0, &[0x2C]),
    (0xC2, &[0x01]),
    (0xC3, &[0x0B]),
    (0xC4, &[0x20]),
    (0xC6, &[0x0F]),
    (0xD0, &[0xA4, 0xA1]),
    (0xE0, &[0xD0, 0x01, 0x08, 0x0F, 0x11, 0x2A, 0x36, 0x55, 0x44, 0x3A, 0x0B, 0x06, 0x11, 0x20]),
    (0xE1, &[0xD0, 0x02, 0x07, 0x0A, 0x0B, 0x18, 0x34, 0x43, 0x4A, 0x2B, 0x1B, 0x1C, 0x22, 0x1F]),
];

pub struct Lcd {
    spi: pac::SPI1,
    gpiob: pac::GPIOB,
}

impl Lcd {
    pub fn new(spi: pac::SPI1, gpioa: &pac::GPIOA, gpiob: pac::GPIOB, crm: &pac::CRM) -> Self {
        crm.apb2en().modify(|_, w| w.spi1().set_bit().gpioa().set_bit().gpiob().set_bit());
        pin_low(&gpiob, PIN_CS);
        pin_high(&gpiob, PIN_DC);
        pin_high(&gpiob, PIN_RST);
        for pin in [PIN_RST, PIN_CS, PIN_DC] {
            pin_mode(&gpiob, pin, PinMode::Output);
        }
        pin_mode(gpioa, 5, PinMode::AltFn); // SCK
        pin_mode(gpioa, 7, PinMode::AltFn); // MOSI

        // stock SPI1_CTRL1 = 0xC347: master, TX-only bidirectional, mode 3, soft CS, APB2/2 = 36 MHz
        let base = SLBEN | SLBTD | SWCSEN | SWCSIL | MSTEN | CLKPOL | CLKPHA;
        spi.ctrl1().write(|w| unsafe { w.bits(base) });
        spi.ctrl1().write(|w| unsafe { w.bits(base | SPIEN) });

        let mut lcd = Self { spi, gpiob };
        lcd.reset_and_init();
        lcd
    }

    fn reset_and_init(&mut self) {
        pin_high(&self.gpiob, PIN_RST);
        delay_ms(120);
        pin_low(&self.gpiob, PIN_RST);
        delay_ms(50);
        pin_high(&self.gpiob, PIN_RST);
        delay_ms(50);

        self.command(0x11); // sleep out
        delay_ms(120);
        for (cmd, params) in INIT {
            self.command(*cmd);
            for p in *params {
                self.put(*p as u16);
            }
        }
        self.command(0x29); // display on
        self.fill(0, 0, dps_ui::canvas::WIDTH, dps_ui::canvas::HEIGHT, 0);
    }

    /// Display off and controller in sleep mode (frame memory is kept). Waits the 120 ms the
    /// ST7789 needs before a following sleep out.
    pub fn sleep(&mut self) {
        self.command(0x28); // display off
        self.command(0x10); // sleep in
        delay_ms(120);
    }

    /// Back from `sleep`: sleep out, display on. The caller redraws the screen.
    pub fn wake(&mut self) {
        self.command(0x11); // sleep out
        delay_ms(5);
        self.command(0x29); // display on
    }

    /// Sends the configuration again (no reset, frame memory is kept), so a controller that
    /// lost its settings through a glitch recovers. Call regularly while the display is awake.
    pub fn refresh(&mut self) {
        self.command(0x11); // sleep out (no effect when already awake)
        delay_ms(5);
        for (cmd, params) in INIT {
            self.command(*cmd);
            for p in *params {
                self.put(*p as u16);
            }
        }
        self.command(0x13); // normal display mode
        self.command(0x20); // inversion off (stock never sets it)
        self.command(0x38); // idle mode off
        self.command(0x29); // display on
    }

    fn wait_idle(&self) {
        while self.spi.sts().read().tdbe().bit_is_clear() {}
        while self.spi.sts().read().bf().bit_is_set() {}
    }

    #[inline(always)]
    fn put(&self, v: u16) {
        while self.spi.sts().read().tdbe().bit_is_clear() {}
        self.spi.dt().write(|w| unsafe { w.bits(v) });
    }

    /// Switches between 8-bit (commands) and 16-bit (pixel) frames; SPI must be idle.
    fn frame_16bit(&self, on: bool) {
        self.wait_idle();
        self.spi.ctrl1().modify(|r, w| unsafe { w.bits(r.bits() & !SPIEN) });
        self.spi.ctrl1().modify(|r, w| unsafe { w.bits(if on { r.bits() | FBN } else { r.bits() & !FBN }) });
        self.spi.ctrl1().modify(|r, w| unsafe { w.bits(r.bits() | SPIEN) });
    }

    fn command(&self, cmd: u8) {
        self.wait_idle();
        // The ST7789 resets its bit counter only on a rising CS edge. Held low all the time
        // (like stock), one glitch on SCK would shift every later byte and the panel keeps
        // its last picture for good (a frozen display was seen after ~24 h with the output
        // on). A CS pulse per command resynchronises it. The pauses are needed: a bare
        // 30 ns pulse right after `wait_idle` left the panel white (BF probably clears
        // before the last bit is out in this TX-only mode).
        cortex_m::asm::delay(288); // 2 us: last bit surely out
        pin_high(&self.gpiob, PIN_CS);
        cortex_m::asm::delay(144); // 1 us high
        pin_low(&self.gpiob, PIN_CS);
        cortex_m::asm::delay(144); // 1 us setup
        pin_low(&self.gpiob, PIN_DC);
        self.put(cmd as u16);
        self.wait_idle();
        pin_high(&self.gpiob, PIN_DC);
    }

    fn window(&self, x: i32, y: i32, w: i32, h: i32) {
        let (x1, y1) = (x + w - 1, y + h - 1);
        self.command(0x2A);
        for b in [x >> 8, x, x1 >> 8, x1] {
            self.put((b & 0xFF) as u16);
        }
        self.command(0x2B);
        for b in [y >> 8, y, y1 >> 8, y1] {
            self.put((b & 0xFF) as u16);
        }
        self.command(0x2C);
    }
}

/// Panel size (landscape).
const SCREEN_W: i32 = dps_ui::canvas::WIDTH;
const SCREEN_H: i32 = dps_ui::canvas::HEIGHT;

impl Canvas for Lcd {
    fn fill(&mut self, x: i32, y: i32, w: i32, h: i32, color: u16) {
        // clip to the screen: the controller does not, an address window past the edge
        // puts the pixels somewhere else
        let (x0, y0) = (x.max(0), y.max(0));
        let (x1, y1) = ((x + w).min(SCREEN_W), (y + h).min(SCREEN_H));
        let (x, y, w, h) = (x0, y0, x1 - x0, y1 - y0);
        if w <= 0 || h <= 0 {
            return;
        }
        self.window(x, y, w, h);
        self.frame_16bit(true);
        for _ in 0..w * h {
            self.put(color);
        }
        self.frame_16bit(false);
    }

    fn blit<I: Iterator<Item = u16>>(&mut self, x: i32, y: i32, w: i32, h: i32, pixels: I) {
        if w <= 0 || h <= 0 {
            return;
        }
        let inside = x >= 0 && y >= 0 && x + w <= SCREEN_W && y + h <= SCREEN_H;
        if inside {
            self.window(x, y, w, h);
            self.frame_16bit(true);
            for p in pixels.take((w * h) as usize) {
                self.put(p);
            }
            self.frame_16bit(false);
            return;
        }
        // partly outside: send only the visible pixels (row-major order is kept)
        let (x0, y0) = (x.max(0), y.max(0));
        let (x1, y1) = ((x + w).min(SCREEN_W), (y + h).min(SCREEN_H));
        if x1 <= x0 || y1 <= y0 {
            return;
        }
        self.window(x0, y0, x1 - x0, y1 - y0);
        self.frame_16bit(true);
        for (k, p) in pixels.take((w * h) as usize).enumerate() {
            let (px, py) = (x + k as i32 % w, y + k as i32 / w);
            if px >= x0 && px < x1 && py >= y0 && py < y1 {
                self.put(p);
            }
        }
        self.frame_16bit(false);
    }
}

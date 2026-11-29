/// Display width in pixels (landscape).
pub const WIDTH: i32 = 320;
/// Display height in pixels (landscape).
pub const HEIGHT: i32 = 240;

/// Packs 8-bit RGB into RGB565.
pub const fn rgb565(r: u8, g: u8, b: u8) -> u16 {
    ((r as u16 & 0xF8) << 8) | ((g as u16 & 0xFC) << 3) | (b as u16 >> 3)
}

/// Minimal drawing surface. The ST7789 driver streams into a window,
/// the simulator writes into a framebuffer.
pub trait Canvas {
    /// Fills a rectangle with one colour.
    fn fill(&mut self, x: i32, y: i32, w: i32, h: i32, color: u16);

    /// Writes `w * h` pixels row by row into the rectangle at (x, y).
    fn blit<I: Iterator<Item = u16>>(&mut self, x: i32, y: i32, w: i32, h: i32, pixels: I);
}

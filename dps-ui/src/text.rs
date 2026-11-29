use core::fmt;

use crate::canvas::{Canvas, WIDTH};
use crate::font::Font;

/// Mixes `fg` over `bg` with coverage `a` (0..=15), per RGB565 channel.
fn blend(fg: u16, bg: u16, a: u16) -> u16 {
    let mix = |f: u16, b: u16| (f * a + b * (15 - a)) / 15;
    let r = mix(fg >> 11, bg >> 11);
    let g = mix((fg >> 5) & 63, (bg >> 5) & 63);
    let b = mix(fg & 31, bg & 31);
    (r << 11) | (g << 5) | b
}

/// Draws `s` with anti-aliasing against `bg`. Returns the x after the last glyph.
/// Text that would run past the right edge is cut at a whole glyph.
pub fn draw_text<C: Canvas>(c: &mut C, mut x: i32, y: i32, font: &Font, s: &str, fg: u16, bg: u16) -> i32 {
    let mut pal = [0u16; 16];
    for (a, p) in pal.iter_mut().enumerate() {
        *p = blend(fg, bg, a as u16);
    }
    let h = font.h as i32;
    for ch in s.chars() {
        let Some((w, g)) = font.glyph(ch) else { continue };
        let w = w as i32;
        if x + w > WIDTH {
            break;
        }
        let stride = (w as usize).div_ceil(2);
        let pixels = (0..h as usize).flat_map(|row| {
            (0..w as usize).map(move |col| {
                let v = g[row * stride + col / 2];
                let a = if col & 1 == 1 { v & 15 } else { v >> 4 };
                pal[a as usize]
            })
        });
        c.blit(x, y, w, h, pixels);
        x += w;
    }
    x
}

/// Right-aligned text ending at `right`, updated in place without flicker: if `old` has
/// the same glyph widths at the same positions, only the glyphs that differ are redrawn
/// (each glyph cell paints its own background); otherwise the new text is drawn over the
/// old one and only the stale margin to its left is cleared. Never blanks the text first.
pub fn draw_text_update<C: Canvas>(
    c: &mut C,
    right: i32,
    y: i32,
    font: &Font,
    new: &str,
    old: &str,
    fg: u16,
    bg: u16,
) {
    let new_w = font.text_width(new);
    let old_w = font.text_width(old);
    let x0 = right - new_w;
    let same_layout = new.chars().count() == old.chars().count()
        && new.chars().zip(old.chars()).all(|(a, b)| font.glyph(a).map(|g| g.0) == font.glyph(b).map(|g| g.0));
    if same_layout {
        let mut x = x0;
        for (a, b) in new.chars().zip(old.chars()) {
            let w = font.glyph(a).map_or(0, |g| g.0 as i32);
            if a != b {
                let mut buf = [0u8; 4];
                draw_text(c, x, y, font, a.encode_utf8(&mut buf), fg, bg);
            }
            x += w;
        }
    } else {
        if old_w > new_w {
            c.fill(right - old_w, y, old_w - new_w, font.h as i32, bg);
        }
        draw_text(c, x0, y, font, new, fg, bg);
    }
}

/// Mixes `fg` over `bg` with coverage `a` (0..=255), per RGB565 channel.
pub fn mix(fg: u16, bg: u16, a: u16) -> u16 {
    let m = |f: u16, b: u16| ((f as u32 * a as u32 + b as u32 * (255 - a as u32)) / 255) as u16;
    (m(fg >> 11, bg >> 11) << 11) | (m((fg >> 5) & 63, (bg >> 5) & 63) << 5) | m(fg & 31, bg & 31)
}

/// Fixed-capacity string buffer for `core::fmt` without an allocator.
/// Output that does not fit is cut off silently.
pub struct StrBuf<const N: usize> {
    buf: [u8; N],
    len: usize,
}

impl<const N: usize> StrBuf<N> {
    pub const fn new() -> Self {
        Self { buf: [0; N], len: 0 }
    }

    pub fn as_str(&self) -> &str {
        // Only whole `&str`s are ever copied in, so this stays valid UTF-8.
        core::str::from_utf8(&self.buf[..self.len]).unwrap_or("")
    }
}

impl<const N: usize> Default for StrBuf<N> {
    fn default() -> Self {
        Self::new()
    }
}

impl<const N: usize> fmt::Write for StrBuf<N> {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        let room = N - self.len;
        // never split a UTF-8 sequence
        let mut n = s.len().min(room);
        while !s.is_char_boundary(n) {
            n -= 1;
        }
        self.buf[self.len..self.len + n].copy_from_slice(&s.as_bytes()[..n]);
        self.len += n;
        Ok(())
    }
}

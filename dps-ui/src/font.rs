/// 4-bit anti-aliased bitmap font with per-glyph widths (see `tools/mkfont.py`).
pub struct Font {
    /// Glyph height in pixels (cropped to the rows the character set uses).
    pub h: u8,
    /// The characters in this font, in glyph order.
    pub chars: &'static str,
    /// Advance width of each glyph = width of its bitmap.
    pub widths: &'static [u8],
    /// Byte offset of each glyph in `data`.
    pub offsets: &'static [u32],
    /// Glyph rows, two pixels per byte (high nibble first), rows padded to a byte.
    pub data: &'static [u8],
}

impl Font {
    fn index(&self, ch: char) -> Option<usize> {
        self.chars.chars().position(|c| c == ch).or_else(|| self.chars.chars().position(|c| c == '?'))
    }

    /// Width and coverage data of a glyph; `None` for characters the font does not have.
    pub fn glyph(&self, ch: char) -> Option<(u8, &'static [u8])> {
        let i = self.index(ch)?;
        let w = self.widths[i];
        let start = self.offsets[i] as usize;
        let len = (w as usize).div_ceil(2) * self.h as usize;
        Some((w, &self.data[start..start + len]))
    }

    /// Width in pixels of `s`.
    pub fn text_width(&self, s: &str) -> i32 {
        s.chars().filter_map(|c| self.glyph(c)).map(|(w, _)| w as i32).sum()
    }

    /// Widest ASCII glyph (the character cell of fixed-width layouts; symbols such as
    /// "\u{21c6}" may be wider).
    pub fn max_width(&self) -> i32 {
        self.chars.chars().zip(self.widths).filter(|(c, _)| c.is_ascii()).map(|(_, &w)| w).max().unwrap_or(0) as i32
    }
}

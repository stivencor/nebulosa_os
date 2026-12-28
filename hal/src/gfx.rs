//! 2D blitter + bitmap font (NBL-53): pure drawing logic over a linear
//! 32-bpp pixel buffer. No `unsafe`, no register access — the arch crates
//! wrap a firmware-mapped framebuffer in a `Surface` (the only place the
//! raw pointer lives) and every op becomes host-testable.
//!
//! Pixel values are opaque u32 words in the panel's native layout; the
//! caller builds them (e.g. `rgb()` at the arch layer). One u32 = one pixel.

/// Glyph cell size in pixels.
pub const GLYPH_W: u32 = 8;
pub const GLYPH_H: u32 = 8;

/// A drawing surface over a linear 32-bpp buffer (one u32 per pixel).
pub struct Surface<'a> {
    buf: &'a mut [u8],
    width: u32,
    height: u32,
    stride_bytes: u32,
}

impl<'a> Surface<'a> {
    /// Wraps a linear buffer. `stride_bytes` is the byte distance between
    /// scanlines (>= width * 4).
    pub fn new(buf: &'a mut [u8], width: u32, height: u32, stride_bytes: u32) -> Self {
        Surface {
            buf,
            width,
            height,
            stride_bytes,
        }
    }

    pub fn width(&self) -> u32 {
        self.width
    }

    pub fn height(&self) -> u32 {
        self.height
    }

    /// Byte offset of pixel (x, y); `None` when out of bounds.
    fn offset(&self, x: u32, y: u32) -> Option<usize> {
        if x < self.width && y < self.height {
            Some((y as usize * self.stride_bytes as usize) + x as usize * 4)
        } else {
            None
        }
    }

    pub fn write_pixel(&mut self, x: u32, y: u32, color: u32) {
        if let Some(o) = self.offset(x, y) {
            self.buf[o..o + 4].copy_from_slice(&color.to_le_bytes());
        }
    }

    pub fn read_pixel(&self, x: u32, y: u32) -> u32 {
        match self.offset(x, y) {
            Some(o) => u32::from_le_bytes([
                self.buf[o],
                self.buf[o + 1],
                self.buf[o + 2],
                self.buf[o + 3],
            ]),
            None => 0,
        }
    }

    /// Fills the whole surface with `color`.
    pub fn fill(&mut self, color: u32) {
        self.fill_rect(0, 0, self.width, self.height, color);
    }

    /// Filled rectangle; clipped to the surface.
    pub fn fill_rect(&mut self, x: u32, y: u32, w: u32, h: u32, color: u32) {
        for yy in y..(y + h).min(self.height) {
            for xx in x..(x + w).min(self.width) {
                self.write_pixel(xx, yy, color);
            }
        }
    }

    /// Rectangle outline (1 px stroke); clipped to the surface.
    pub fn stroke_rect(&mut self, x: u32, y: u32, w: u32, h: u32, color: u32) {
        if w == 0 || h == 0 {
            return;
        }
        self.fill_rect(x, y, w, 1, color);
        if h > 1 {
            self.fill_rect(x, y + h - 1, w, 1, color);
        }
        if h > 2 {
            self.fill_rect(x, y + 1, 1, h - 2, color);
            if w > 1 {
                self.fill_rect(x + w - 1, y + 1, 1, h - 2, color);
            }
        }
    }

    /// Blits one 8x8 glyph (MSB = leftmost pixel of each row); set bits get
    /// `fg`, clear bits are left untouched.
    pub fn blit_glyph(&mut self, x: u32, y: u32, fg: u32, rows: &[u8; 8]) {
        for (row, bits) in rows.iter().enumerate() {
            for col in 0..GLYPH_W {
                if bits & (0x80 >> col) != 0 {
                    self.write_pixel(x + col, y + row as u32, fg);
                }
            }
        }
    }

    /// Renders `s` with the built-in 8x8 glyphs at pixel (x, y); each cell
    /// advances 8 px. Unknown characters advance one cell without drawing.
    pub fn text(&mut self, s: &str, x: u32, y: u32, fg: u32) {
        for (i, ch) in s.bytes().enumerate() {
            if let Some(rows) = glyph(ch) {
                self.blit_glyph(x + i as u32 * GLYPH_W, y, fg, &rows);
            }
        }
    }
}

/// Minimal 8x8 glyph set (7 rows of pixels + 1 blank): the characters the
/// smokes render. MSB = leftmost pixel. Hand-authored — letterforms are
/// approximate (documented in NBL-53).
pub fn glyph(ch: u8) -> Option<[u8; 8]> {
    let g = match ch {
        b'A' => [0x18, 0x24, 0x42, 0x7E, 0x42, 0x42, 0x42, 0x00],
        b'B' => [0xFC, 0x42, 0x42, 0x7C, 0x42, 0x42, 0xFC, 0x00],
        b'E' => [0xFE, 0x40, 0x40, 0x7C, 0x40, 0x40, 0xFE, 0x00],
        b'L' => [0x40, 0x40, 0x40, 0x40, 0x40, 0x40, 0x7E, 0x00],
        b'N' => [0x42, 0x62, 0x52, 0x4A, 0x46, 0x42, 0x42, 0x00],
        b'O' => [0x3C, 0x42, 0x42, 0x42, 0x42, 0x42, 0x3C, 0x00],
        b'S' => [0x3C, 0x42, 0x40, 0x3C, 0x02, 0x02, 0x7C, 0x00],
        b'U' => [0x42, 0x42, 0x42, 0x42, 0x42, 0x42, 0x3C, 0x00],
        b'X' => [0x42, 0x24, 0x18, 0x18, 0x18, 0x24, 0x42, 0x00],
        b'4' => [0x06, 0x0A, 0x12, 0x22, 0x7E, 0x02, 0x02, 0x00],
        b'6' => [0x1C, 0x22, 0x40, 0x7C, 0x42, 0x42, 0x3C, 0x00],
        b'8' => [0x3C, 0x42, 0x42, 0x3C, 0x42, 0x42, 0x3C, 0x00],
        b'_' => [0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0xFF, 0x00],
        b' ' => [0x00; 8],
        _ => return None,
    };
    Some(g)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn surf(w: u32, h: u32) -> Surface<'static> {
        // Host tests only: a leak-free static buffer is unnecessary — the
        // tests own the buffer for the whole run.
        let buf: &'static mut [u8] = Box::leak(vec![0u8; (w * h * 4) as usize].into_boxed_slice());
        Surface::new(buf, w, h, w * 4)
    }

    #[test]
    fn fill_and_readback() {
        let mut s = surf(16, 16);
        s.fill(0x11223344);
        assert_eq!(s.read_pixel(0, 0), 0x11223344);
        assert_eq!(s.read_pixel(15, 15), 0x11223344);
    }

    #[test]
    fn write_read_pixel_roundtrip() {
        let mut s = surf(8, 8);
        s.write_pixel(3, 5, 0xDEADBEEF);
        assert_eq!(s.read_pixel(3, 5), 0xDEADBEEF);
        // Out of bounds reads return 0; writes are dropped (no panic).
        assert_eq!(s.read_pixel(8, 0), 0);
        s.write_pixel(8, 0, 0x12345678);
        s.write_pixel(0, 8, 0x12345678);
    }

    #[test]
    fn fill_rect_clips_to_surface() {
        let mut s = surf(8, 8);
        s.fill_rect(6, 6, 10, 10, 0xFF);
        // The in-bounds part is filled; the rest of the surface is not.
        assert_eq!(s.read_pixel(7, 7), 0xFF);
        assert_eq!(s.read_pixel(5, 5), 0);
    }

    #[test]
    fn stroke_rect_outline_only() {
        let mut s = surf(16, 16);
        s.stroke_rect(4, 4, 8, 6, 0xAA);
        // Border pixels set...
        assert_eq!(s.read_pixel(4, 4), 0xAA);
        assert_eq!(s.read_pixel(11, 4), 0xAA);
        assert_eq!(s.read_pixel(4, 9), 0xAA);
        assert_eq!(s.read_pixel(11, 9), 0xAA);
        // ...the center stays clear.
        assert_eq!(s.read_pixel(7, 6), 0);
    }

    #[test]
    fn text_renders_glyph_pixels() {
        let mut s = surf(16, 8);
        s.text("N", 0, 0, 0xFF);
        // 'N' row 0 = 0x42: pixels (1,0) and (6,0) set, (0,0) clear.
        assert_eq!(s.read_pixel(1, 0), 0xFF);
        assert_eq!(s.read_pixel(6, 0), 0xFF);
        assert_eq!(s.read_pixel(0, 0), 0);
        // Row 2 = 0x52: pixel (1,2) set.
        assert_eq!(s.read_pixel(1, 2), 0xFF);
        // Unknown characters advance without drawing.
        s.text("?", 8, 0, 0xFF);
        for x in 8..16 {
            for y in 0..8 {
                assert_eq!(s.read_pixel(x, y), 0);
            }
        }
    }

    #[test]
    fn glyph_known_characters() {
        assert!(glyph(b'A').is_some());
        assert!(glyph(b' ').is_some());
        assert!(glyph(b'?').is_none());
    }
}

//! Framebuffer GOP surface (NBL-34): a drawing surface over the ramfb
//! framebuffer Limine initializes on virt (`-device ramfb`), with
//! clear/pixel/rect and a minimal 8x8 glyph set for text.
//!
//! Limine already maps the framebuffer inside its HHDM (the BootInfo carries
//! the physical base; VA = phys + HHDM offset — see kernel_main's
//! conversion). 32 bpp only in the spike; anything else reports honestly.

use nebulosa_hal::boot::{FramebufferInfo, PixelFormat};

/// A drawing surface over the firmware-mapped framebuffer.
pub struct Framebuffer {
    va: u64,
    info: FramebufferInfo,
}

impl Framebuffer {
    /// Wraps the BootInfo framebuffer. `None` when the panel is not 32 bpp
    /// (the spike only implements the 32-bit path).
    pub fn from_boot(info: FramebufferInfo, hhdm: u64) -> Option<Self> {
        if info.bpp != 32 {
            return None;
        }
        Some(Self {
            va: info.base.0 + hhdm,
            info,
        })
    }

    pub fn width(&self) -> u32 {
        self.info.width
    }

    pub fn height(&self) -> u32 {
        self.info.height
    }

    /// Builds a raw pixel value in the panel's channel order.
    pub fn rgb(&self, r: u8, g: u8, b: u8) -> u32 {
        match self.info.format {
            PixelFormat::Rgb => ((r as u32) << 16) | ((g as u32) << 8) | b as u32,
            PixelFormat::Bgr => ((b as u32) << 16) | ((g as u32) << 8) | r as u32,
        }
    }

    fn ptr(&self, x: u32, y: u32) -> *mut u32 {
        // SAFETY (callers): x/y must be inside w/h.
        (self.va + y as u64 * self.info.stride_bytes() + x as u64 * 4) as *mut u32
    }

    pub fn write_pixel(&self, x: u32, y: u32, color: u32) {
        if x < self.info.width && y < self.info.height {
            // SAFETY: in-bounds pixel on the firmware-mapped framebuffer.
            unsafe { self.ptr(x, y).write_volatile(color) };
        }
    }

    pub fn read_pixel(&self, x: u32, y: u32) -> u32 {
        if x < self.info.width && y < self.info.height {
            // SAFETY: in-bounds pixel read.
            unsafe { self.ptr(x, y).read_volatile() }
        } else {
            0
        }
    }

    /// Fills the whole surface with `color`.
    pub fn clear(&self, color: u32) {
        self.rect(0, 0, self.info.width, self.info.height, color);
    }

    /// Filled rectangle.
    pub fn rect(&self, x: u32, y: u32, w: u32, h: u32, color: u32) {
        for yy in y..(y + h).min(self.info.height) {
            for xx in x..(x + w).min(self.info.width) {
                self.write_pixel(xx, yy, color);
            }
        }
    }

    /// Renders `s` with the built-in 8x8 glyphs at pixel (x, y). Unknown
    /// characters advance one cell without drawing.
    pub fn text(&self, s: &str, x: u32, y: u32, color: u32) {
        for (i, ch) in s.bytes().enumerate() {
            if let Some(rows) = glyph(ch) {
                for (row, bits) in rows.iter().enumerate() {
                    for col in 0..8u32 {
                        if bits & (0x80 >> col) != 0 {
                            self.write_pixel(x + i as u32 * 8 + col, y + row as u32, color);
                        }
                    }
                }
            }
        }
    }
}

/// Minimal 8x8 glyph set (7 rows of pixels + 1 blank): the characters the
/// smoke renders. MSB = leftmost pixel.
fn glyph(ch: u8) -> Option<[u8; 8]> {
    let g = match ch {
        b'A' => [0x18, 0x24, 0x42, 0x7E, 0x42, 0x42, 0x42, 0x00],
        b'B' => [0xFC, 0x42, 0x42, 0x7C, 0x42, 0x42, 0xFC, 0x00],
        b'C' => [0x3C, 0x42, 0x40, 0x40, 0x40, 0x42, 0x3C, 0x00],
        b'E' => [0xFE, 0x40, 0x40, 0x7C, 0x40, 0x40, 0xFE, 0x00],
        b'H' => [0x42, 0x42, 0x42, 0x7E, 0x42, 0x42, 0x42, 0x00],
        b'L' => [0x40, 0x40, 0x40, 0x40, 0x40, 0x40, 0x7E, 0x00],
        b'N' => [0x42, 0x62, 0x52, 0x4A, 0x46, 0x42, 0x42, 0x00],
        b'O' => [0x3C, 0x42, 0x42, 0x42, 0x42, 0x42, 0x3C, 0x00],
        b'R' => [0xFC, 0x42, 0x42, 0x7C, 0x52, 0x4A, 0x44, 0x00],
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

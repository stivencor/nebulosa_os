//! Framebuffer GOP surface (NBL-32): a drawing surface over the Limine GOP
//! framebuffer, with clear/pixel/rect and a minimal 8x8 glyph set for text.
//!
//! Limine already maps the framebuffer inside its HHDM (the BootInfo carries
//! the physical base; VA = phys + HHDM offset — see kernel_main's
//! conversion). 32 bpp only in the spike (the reference panel is
//! 1280x800x32 Rgb); anything else reports honestly.
//!
//! NBL-53: the drawing logic itself lives in `hal::gfx::Surface` (pure,
//! host-tested); this wrapper only owns the raw VA and hands the surface
//! its byte slice — the single `unsafe` at the arch boundary.

use hal::boot::{FramebufferInfo, PixelFormat};
use hal::gfx::Surface;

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

    /// A pure drawing surface over the framebuffer bytes.
    ///
    /// # Safety
    /// The VA range `[va, va + stride_bytes * height)` is the
    /// firmware-mapped framebuffer (mapped via the HHDM) and this call holds
    /// the only reference to it for the surface's lifetime.
    pub fn surface(&mut self) -> Surface<'_> {
        let len = self.info.stride_bytes() as usize * self.info.height as usize;
        // SAFETY: see the contract above; in-place pixel access only.
        let buf = unsafe { core::slice::from_raw_parts_mut(self.va as *mut u8, len) };
        Surface::new(
            buf,
            self.info.width,
            self.info.height,
            self.info.stride_bytes() as u32,
        )
    }

    pub fn write_pixel(&mut self, x: u32, y: u32, color: u32) {
        self.surface().write_pixel(x, y, color);
    }

    pub fn read_pixel(&self, x: u32, y: u32) -> u32 {
        if x < self.info.width && y < self.info.height {
            let p = (self.va + y as u64 * self.info.stride_bytes() + x as u64 * 4) as *mut u32;
            // SAFETY: in-bounds pixel read on the firmware-mapped framebuffer.
            unsafe { p.read_volatile() }
        } else {
            0
        }
    }

    /// Fills the whole surface with `color`.
    pub fn clear(&mut self, color: u32) {
        self.surface().fill(color);
    }

    /// Filled rectangle.
    pub fn rect(&mut self, x: u32, y: u32, w: u32, h: u32, color: u32) {
        self.surface().fill_rect(x, y, w, h, color);
    }

    /// Renders `s` with the built-in 8x8 glyphs at pixel (x, y). Unknown
    /// characters advance one cell without drawing.
    pub fn text(&mut self, s: &str, x: u32, y: u32, color: u32) {
        self.surface().text(s, x, y, color);
    }

    /// Copies a rectangle within the surface (NBL-55: scroll/move).
    pub fn copy_rect(&mut self, sx: u32, sy: u32, w: u32, h: u32, dx: u32, dy: u32) {
        self.surface().copy_rect(sx, sy, w, h, dx, dy);
    }
}

//! Framebuffer progress console (NBL-70): early-boot diagnostics drawn on the
//! Limine framebuffer, which is guaranteed mapped (the classic 0xB8000 text
//! buffer is NOT: Limine's HHDM skips the non-RAM VGA hole). No font is
//! embedded — output is white pixel blocks a screenshot can count:
//! - `fb_bars(n)`: n blocks on the top row (stage progress),
//! - `fb_digit_bars(v, y)`: `v` encoded as decimal digits, each digit drawn
//!   as that many 16px blocks followed by a gap (line/column of a panic).

use core::sync::atomic::{AtomicU64, Ordering};

static FB_BASE: AtomicU64 = AtomicU64::new(0);
static FB_STRIDE: AtomicU64 = AtomicU64::new(0);

/// Registers the framebuffer's virtual base (as handed by Limine) and stride.
/// Ignored unless bpp == 32.
pub fn set_fb(virt_base: u64, stride_bytes: u64, bpp: u8) {
    if bpp == 32 {
        FB_BASE.store(virt_base, Ordering::Relaxed);
        FB_STRIDE.store(stride_bytes, Ordering::Relaxed);
    }
}

fn px(x: u64, y: u64) {
    let base = FB_BASE.load(Ordering::Relaxed);
    if base == 0 {
        return;
    }
    // SAFETY: the base is the framebuffer Limine mapped for us; boot is
    // single-core and pre-userspace.
    unsafe {
        ((base + y * FB_STRIDE.load(Ordering::Relaxed) + x * 4) as *mut u32)
            .write_volatile(0xFFFF_FFFF);
    }
}

/// Draws `n` white blocks on the top row; the last call's n is the count a
/// screenshot reads back.
pub fn fb_bars(n: u32) {
    for b in 0..n as u64 {
        let x0 = b * 64;
        for y in 0..40 {
            for x in 0..48 {
                px(x0 + x, y);
            }
        }
    }
}

/// Draws `v` as digit blocks at row offset `y0`: most significant digit
/// first, digit d = d blocks (16px) + a 24px gap between digits.
pub fn fb_digit_bars(v: u32, y0: u64) {
    let mut digits = [0u8; 10];
    let mut n = 0;
    let mut rest = v;
    if rest == 0 {
        digits[0] = 0;
        n = 1;
    }
    while rest > 0 {
        digits[n] = (rest % 10) as u8;
        rest /= 10;
        n += 1;
    }
    let mut x = 0u64;
    for i in (0..n).rev() {
        let d = digits[i] as u64;
        for b in 0..d {
            for y in y0..(y0 + 32) {
                for xx in 0..16 {
                    px(x + b * 32 + xx, y);
                }
            }
        }
        x += d * 32 + 24;
    }
}

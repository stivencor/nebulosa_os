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

    /// Copies an `w`x`h` rectangle from (sx, sy) to (dx, dy) within the
    /// surface (NBL-55: the scroll/window-move primitive). Clipped to the
    /// surface for both source and destination; correct when the regions
    /// overlap (row order follows the copy direction, like memmove).
    pub fn copy_rect(&mut self, sx: u32, sy: u32, w: u32, h: u32, dx: u32, dy: u32) {
        // Clip to the surface on BOTH ends.
        let w = w
            .min(self.width.saturating_sub(sx))
            .min(self.width.saturating_sub(dx));
        let h = h
            .min(self.height.saturating_sub(sy))
            .min(self.height.saturating_sub(dy));
        if w == 0 || h == 0 {
            return;
        }
        let sb = self.stride_bytes as usize;
        let bw = w as usize * 4;
        let src = (sy as usize * sb) + sx as usize * 4;
        let dst = (dy as usize * sb) + dx as usize * 4;
        let step: isize = if dy > sy { -1 } else { 1 };
        let first: isize = if step < 0 { h as isize - 1 } else { 0 };
        for i in 0..h as isize {
            let row = (first + i * step) as usize;
            let s = src + row * sb;
            let d = dst + row * sb;
            self.buf.copy_within(s..s + bw, d);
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

/// A window rectangle and its focus state (NBL-57).
#[derive(Clone, Copy)]
pub struct Window {
    pub x: u32,
    pub y: u32,
    pub w: u32,
    pub h: u32,
    pub focused: bool,
}

/// Channel colors for the window chrome.
pub struct WindowColors {
    pub focused_title: u32,
    pub idle_title: u32,
    pub body: u32,
    pub border: u32,
}

/// Title-bar height in pixels.
pub const TITLE_H: u32 = 8;

/// Composites one window onto the surface: border, title bar (bright when
/// focused, dim otherwise) and body. Pure logic over the Surface.
pub fn draw_window(surf: &mut Surface, win: &Window, c: &WindowColors) {
    surf.stroke_rect(win.x, win.y, win.w, win.h, c.border);
    let title = if win.focused {
        c.focused_title
    } else {
        c.idle_title
    };
    if win.h > TITLE_H + 1 {
        surf.fill_rect(
            win.x + 1,
            win.y + 1,
            win.w.saturating_sub(2),
            TITLE_H,
            title,
        );
        surf.fill_rect(
            win.x + 1,
            win.y + 1 + TITLE_H,
            win.w.saturating_sub(2),
            win.h - TITLE_H - 2,
            c.body,
        );
    } else {
        surf.fill_rect(
            win.x + 1,
            win.y + 1,
            win.w.saturating_sub(2),
            win.h.saturating_sub(2),
            title,
        );
    }
}

/// Taskbar height in pixels.
pub const TASKBAR_H: u32 = 16;
/// Taskbar button size (width x height).
pub const BUTTON_W: u32 = 64;
pub const BUTTON_H: u32 = 12;

/// The desktop state (NBL-61): N windows with a 1-char label each.
pub struct Desktop<const N: usize> {
    pub windows: [Window; N],
    pub labels: [u8; N],
}

/// Channel colors for the whole desktop.
pub struct DesktopColors {
    pub bg: u32,
    pub taskbar: u32,
    pub button_focused: u32,
    pub button_idle: u32,
    pub focused_title: u32,
    pub idle_title: u32,
    pub body: u32,
    pub border: u32,
    pub text: u32,
}

/// Composites the desktop: background, taskbar with one button per window
/// (bright when its window is focused, label inside), then the windows on
/// top with their per-window content labels.
pub fn draw_desktop<const N: usize>(surf: &mut Surface, d: &Desktop<N>, c: &DesktopColors) {
    surf.fill(c.bg);
    let ty = surf.height() - TASKBAR_H;
    surf.fill_rect(0, ty, surf.width(), TASKBAR_H, c.taskbar);
    for (i, w) in d.windows.iter().enumerate() {
        // Taskbar button: bright when this window is focused.
        let bx = i as u32 * (BUTTON_W + 4) + 2;
        let focused = w.focused;
        surf.fill_rect(
            bx,
            ty + 2,
            BUTTON_W,
            BUTTON_H,
            if focused {
                c.button_focused
            } else {
                c.button_idle
            },
        );
        // Button label.
        let label = [d.labels[i]];
        if let Ok(st) = core::str::from_utf8(&label) {
            surf.text(st, bx + 4, ty + 4, c.text);
        }
        // The window itself, on top of the taskbar layer, with its content
        // label in the body.
        let wc = WindowColors {
            focused_title: c.focused_title,
            idle_title: c.idle_title,
            body: c.body,
            border: c.border,
        };
        draw_window(surf, w, &wc);
        let content = [d.labels[i]];
        if let Ok(st) = core::str::from_utf8(&content) {
            surf.text(st, w.x + 3, w.y + 12, c.text);
        }
    }
}

/// A scrollable one-glyph-per-line terminal (NBL-63 v1): `R` lines, the
/// last `visible` of the scroll window rendered into a window body. The
/// scroll saturates so the last page stays put.
pub struct Term<const R: usize> {
    lines: [u8; R],
    scroll: usize,
    visible: usize,
}

impl<const R: usize> Term<R> {
    /// Builds the terminal from `R` single-glyph lines showing `visible` at
    /// a time (clamped to `R`).
    pub fn new(lines: [u8; R], visible: usize) -> Self {
        Term {
            lines,
            scroll: 0,
            visible: visible.clamp(1, R),
        }
    }

    /// Scrolls one line down; saturates at the last page.
    pub fn scroll_down(&mut self) {
        if self.scroll + self.visible < R {
            self.scroll += 1;
        }
    }

    /// Scrolls one line up; saturates at the first page.
    pub fn scroll_up(&mut self) {
        self.scroll = self.scroll.saturating_sub(1);
    }

    pub fn scroll(&self) -> usize {
        self.scroll
    }

    /// Renders the visible lines (one glyph per row) at (x, y).
    pub fn render(&self, surf: &mut Surface, x: u32, y: u32, fg: u32) {
        for i in 0..self.visible {
            let line = self.lines[self.scroll + i];
            if let Some(g) = glyph(line) {
                surf.blit_glyph(x, y + i as u32 * GLYPH_H, fg, &g);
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
        b'0' => [0x3C, 0x46, 0x4A, 0x52, 0x62, 0x42, 0x3C, 0x00],
        b'1' => [0x18, 0x28, 0x08, 0x08, 0x08, 0x08, 0x3C, 0x00],
        b'2' => [0x3C, 0x42, 0x02, 0x04, 0x08, 0x10, 0x7E, 0x00],
        b'3' => [0x3C, 0x42, 0x02, 0x1C, 0x02, 0x42, 0x3C, 0x00],
        b'5' => [0x7E, 0x40, 0x7C, 0x02, 0x02, 0x42, 0x3C, 0x00],
        b'7' => [0x7E, 0x02, 0x04, 0x08, 0x10, 0x10, 0x10, 0x00],
        b'9' => [0x3C, 0x42, 0x42, 0x3E, 0x02, 0x42, 0x3C, 0x00],
        b'C' => [0x3C, 0x42, 0x40, 0x40, 0x40, 0x42, 0x3C, 0x00],
        b'D' => [0xFC, 0x42, 0x42, 0x42, 0x42, 0x42, 0xFC, 0x00],
        b'F' => [0xFE, 0x40, 0x40, 0x7C, 0x40, 0x40, 0x40, 0x00],
        b'G' => [0x3C, 0x42, 0x40, 0x4E, 0x42, 0x42, 0x3C, 0x00],
        b'H' => [0x42, 0x42, 0x42, 0x7E, 0x42, 0x42, 0x42, 0x00],
        b'I' => [0x7E, 0x18, 0x18, 0x18, 0x18, 0x18, 0x7E, 0x00],
        b'J' => [0x3E, 0x08, 0x08, 0x08, 0x08, 0x48, 0x30, 0x00],
        b'K' => [0x42, 0x44, 0x48, 0x70, 0x48, 0x44, 0x42, 0x00],
        b'M' => [0x42, 0x66, 0x5A, 0x42, 0x42, 0x42, 0x42, 0x00],
        b'P' => [0xFC, 0x42, 0x42, 0x7C, 0x40, 0x40, 0x40, 0x00],
        b'Q' => [0x3C, 0x42, 0x42, 0x42, 0x4A, 0x44, 0x3A, 0x00],
        b'R' => [0xFC, 0x42, 0x42, 0x7C, 0x48, 0x44, 0x42, 0x00],
        b'T' => [0x7E, 0x18, 0x18, 0x18, 0x18, 0x18, 0x18, 0x00],
        b'V' => [0x42, 0x42, 0x42, 0x42, 0x42, 0x24, 0x18, 0x00],
        b'W' => [0x42, 0x42, 0x42, 0x5A, 0x5A, 0x66, 0x42, 0x00],
        b'Y' => [0x42, 0x24, 0x18, 0x18, 0x18, 0x18, 0x18, 0x00],
        b'Z' => [0x7E, 0x02, 0x04, 0x08, 0x10, 0x20, 0x7E, 0x00],
        b'_' => [0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0xFF, 0x00],
        b'.' => [0x00, 0x00, 0x00, 0x00, 0x00, 0x18, 0x18, 0x00],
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

    #[test]
    fn term_renders_visible_lines_in_order() {
        let mut s = surf(16, 32);
        let t = Term::new([b'A', b'B', b'E', b'L', b'N'], 3);
        t.render(&mut s, 0, 0, 0xFF);
        // Row 0 = line 'A' (glyph row 0 = 0x18: col 3 set, col 0 clear).
        assert_eq!(s.read_pixel(3, 0), 0xFF);
        assert_eq!(s.read_pixel(0, 0), 0);
        // Row 1 = line 'B' (0xFC: col 0 set).
        assert_eq!(s.read_pixel(0, 8), 0xFF);
        // Row 2 = line 'E' (0xFE: col 0 set).
        assert_eq!(s.read_pixel(0, 16), 0xFF);
    }

    #[test]
    fn term_scroll_moves_the_window_and_saturates() {
        let mut s = surf(16, 32);
        let mut t = Term::new([b'A', b'B', b'E', b'L', b'N'], 3);
        t.scroll_down();
        t.scroll_down();
        assert_eq!(t.scroll(), 2);
        t.render(&mut s, 0, 0, 0xFF);
        // The top visible line is now 'E' (col 0 set) and 'A' is gone.
        assert_eq!(s.read_pixel(0, 0), 0xFF);
        assert_eq!(s.read_pixel(3, 0), 0xFF); // 'E' cols 0-6
                                              // Saturate: three more downs keep the last page (lines 2-4).
        t.scroll_down();
        t.scroll_down();
        t.scroll_down();
        assert_eq!(t.scroll(), 2);
        t.render(&mut s, 0, 0, 0xFF);
        // The top visible line is 'E' (lines[2], 0xFE: cols 0-6 set).
        assert_eq!(s.read_pixel(0, 0), 0xFF);
        assert_eq!(s.read_pixel(1, 0), 0xFF);
        // The middle line is 'L' (0x40: col 1 set).
        assert_eq!(s.read_pixel(1, 8), 0xFF);
        // The bottom visible line is 'N' (last line, 0x42: col 1 set).
        assert_eq!(s.read_pixel(1, 16), 0xFF);
    }

    #[test]
    fn term_scroll_up_saturates_at_top() {
        let mut t = Term::new([b'A', b'B', b'E'], 2);
        t.scroll_up();
        assert_eq!(t.scroll(), 0);
        t.scroll_down();
        assert_eq!(t.scroll(), 1);
        t.scroll_up();
        assert_eq!(t.scroll(), 0);
    }

    fn win_colors() -> WindowColors {
        WindowColors {
            focused_title: 0x10,
            idle_title: 0x20,
            body: 0x30,
            border: 0x40,
        }
    }

    #[test]
    fn draw_window_focused_and_body() {
        let mut s = surf(32, 32);
        let w = Window {
            x: 4,
            y: 4,
            w: 16,
            h: 20,
            focused: true,
        };
        let c = win_colors();
        draw_window(&mut s, &w, &c);
        // Border stroke.
        assert_eq!(s.read_pixel(4, 4), 0x40);
        // Title bar: bright when focused.
        assert_eq!(s.read_pixel(6, 6), 0x10);
        // Body below the title bar.
        assert_eq!(s.read_pixel(6, 15), 0x30);
    }

    #[test]
    fn draw_desktop_taskbar_and_buttons() {
        let mut s = surf(160, 40);
        let c = DesktopColors {
            bg: 0x01,
            taskbar: 0x02,
            button_focused: 0x03,
            button_idle: 0x04,
            focused_title: 0x05,
            idle_title: 0x06,
            body: 0x07,
            border: 0x08,
            text: 0x09,
        };
        let d = Desktop {
            windows: [
                Window {
                    x: 2,
                    y: 2,
                    w: 20,
                    h: 16,
                    focused: true,
                },
                Window {
                    x: 30,
                    y: 2,
                    w: 20,
                    h: 16,
                    focused: false,
                },
            ],
            labels: [b'A', b'B'],
        };
        draw_desktop(&mut s, &d, &c);
        // Background filled.
        assert_eq!(
            s.read_pixel(60, 4),
            0x01,
            "bg60x4={:#x}",
            s.read_pixel(60, 4)
        );
        // Taskbar strip at the bottom (y 24..40 for height 40).
        assert_eq!(
            s.read_pixel(140, 30),
            0x02,
            "tb={:#x}",
            s.read_pixel(140, 30)
        );
        // Button A (focused, bright) at (2, 26); button B idle at (70? clipped).
        assert_eq!(s.read_pixel(4, 28), 0x03, "btnA={:#x}", s.read_pixel(4, 28));
        // Window A title bar: focused_title at (4, 4) (y+2 within the title).
        assert_eq!(s.read_pixel(4, 4), 0x05, "wA={:#x}", s.read_pixel(4, 4));
        // Window B title bar: idle.
        assert_eq!(s.read_pixel(32, 4), 0x06, "wB={:#x}", s.read_pixel(32, 4));
    }

    #[test]
    fn draw_desktop_focus_moves_button_highlight() {
        let mut s = surf(160, 40);
        let c = DesktopColors {
            bg: 0x01,
            taskbar: 0x02,
            button_focused: 0x03,
            button_idle: 0x04,
            focused_title: 0x05,
            idle_title: 0x06,
            body: 0x07,
            border: 0x08,
            text: 0x09,
        };
        let mut d = Desktop {
            windows: [
                Window {
                    x: 2,
                    y: 2,
                    w: 20,
                    h: 16,
                    focused: true,
                },
                Window {
                    x: 30,
                    y: 2,
                    w: 20,
                    h: 16,
                    focused: false,
                },
            ],
            labels: [b'A', b'B'],
        };
        draw_desktop(&mut s, &d, &c);
        assert_eq!(s.read_pixel(4, 28), 0x03); // A focused
        assert_eq!(s.read_pixel(72, 28), 0x04); // B idle
                                                // Focus swap + recompose.
        d.windows[0].focused = false;
        d.windows[1].focused = true;
        draw_desktop(&mut s, &d, &c);
        assert_eq!(s.read_pixel(4, 28), 0x04); // A now idle
        assert_eq!(s.read_pixel(72, 28), 0x03); // B now focused
    }

    #[test]
    fn draw_window_focus_swap() {
        let mut s = surf(32, 32);
        let c = win_colors();
        let mut w1 = Window {
            x: 0,
            y: 0,
            w: 10,
            h: 16,
            focused: true,
        };
        let w2 = Window {
            x: 16,
            y: 0,
            w: 10,
            h: 16,
            focused: false,
        };
        draw_window(&mut s, &w1, &c);
        draw_window(&mut s, &w2, &c);
        assert_eq!(s.read_pixel(2, 2), 0x10); // w1 focused
        assert_eq!(s.read_pixel(18, 2), 0x20); // w2 idle
                                               // Focus switch + recompose: title colors swap.
        w1.focused = false;
        let mut w2f = w2;
        w2f.focused = true;
        draw_window(&mut s, &w1, &c);
        draw_window(&mut s, &w2f, &c);
        assert_eq!(s.read_pixel(2, 2), 0x20); // w1 now idle
        assert_eq!(s.read_pixel(18, 2), 0x10); // w2 now focused
    }

    #[test]
    fn copy_rect_non_overlapping() {
        let mut s = surf(16, 8);
        s.fill_rect(0, 0, 4, 4, 0xAA);
        s.copy_rect(0, 0, 4, 4, 8, 4);
        assert_eq!(s.read_pixel(8, 4), 0xAA);
        assert_eq!(s.read_pixel(11, 7), 0xAA);
        // The source stays intact.
        assert_eq!(s.read_pixel(0, 0), 0xAA);
        // Outside the copied region: untouched.
        assert_eq!(s.read_pixel(12, 4), 0);
    }

    #[test]
    fn copy_rect_horizontal_overlap() {
        let mut s = surf(16, 4);
        s.fill_rect(0, 0, 4, 1, 0xAA);
        s.fill_rect(0, 0, 2, 1, 0xBB); // marker on pixels 0-1
                                       // Shift the 4-pixel row 2 px right: overlapping horizontally.
                                       // memmove of the full row: row[k+2] = old row[k].
        s.copy_rect(0, 0, 4, 1, 2, 0);
        assert_eq!(s.read_pixel(2, 0), 0xBB); // old pixel 0
        assert_eq!(s.read_pixel(4, 0), 0xAA); // old pixel 2
        assert_eq!(s.read_pixel(5, 0), 0xAA); // old pixel 3
        assert_eq!(s.read_pixel(0, 0), 0xBB); // retained
        assert_eq!(s.read_pixel(1, 0), 0xBB); // retained
    }

    #[test]
    fn copy_rect_vertical_overlap_down() {
        let mut s = surf(8, 8);
        s.fill_rect(0, 0, 8, 2, 0xAA); // rows 0-1
        s.fill_rect(0, 0, 8, 1, 0xBB); // marker on row 0
                                       // Scroll down 1 row: dst_y > src_y -> bottom-up order required.
                                       // memmove of the block: row[dy+r] = old row[sy+r].
        s.copy_rect(0, 0, 8, 2, 0, 1);
        assert_eq!(s.read_pixel(0, 1), 0xBB); // old row 0
        assert_eq!(s.read_pixel(0, 2), 0xAA); // old row 1
        assert_eq!(s.read_pixel(0, 0), 0xBB); // retained
    }

    #[test]
    fn copy_rect_clipped_to_surface() {
        let mut s = surf(8, 8);
        s.fill_rect(0, 0, 8, 8, 0xAA);
        // Destination partially off-screen: the clip drops those pixels.
        s.copy_rect(0, 0, 8, 8, 4, 6);
        assert_eq!(s.read_pixel(4, 6), 0xAA);
        assert_eq!(s.read_pixel(7, 7), 0xAA);
        // Fully out-of-bounds: no-op, no panic.
        s.copy_rect(0, 0, 8, 8, 16, 0);
        s.copy_rect(0, 0, 8, 8, 0, 16);
    }
}

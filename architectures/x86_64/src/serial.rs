//! COM1 serial console (migrated from the NBL-9 spike).
//!
//! NBL-70: fully non-blocking. The uart_16550 crate's `init()` drains THR in
//! an unbounded loop and `send_raw()` spins forever while the 16550 never
//! reports ready — under VirtualBox (UART disabled or stalled) that hung the
//! boot with zero output. Serial is a diagnostic channel: poll LSR a bounded
//! number of times per byte, then drop; never block the boot.

use core::fmt;
use core::fmt::Write;

const COM1: u16 = 0x3F8;
/// LSR polls per byte before dropping it.
const TX_POLLS: u32 = 200;

#[inline]
fn out(port: u16, v: u8) {
    // SAFETY: COM1 is the standard ISA serial port.
    unsafe {
        core::arch::asm!("out dx, al", in("dx") port, in("al") v, options(nostack));
    }
}

#[inline]
fn inp(port: u16) -> u8 {
    // SAFETY: COM1 is the standard ISA serial port.
    unsafe {
        let r: u8;
        core::arch::asm!("in al, dx", out("al") r, in("dx") port, options(nostack));
        r
    }
}

/// COM1 console: bounded-poll, drop-on-stall (never blocks the boot).
pub struct Serial;

pub fn serial() -> Serial {
    // 115200 8N1; no drain wait (the crate's init() can hang on dead UARTs).
    out(COM1 + 1, 0x00);
    out(COM1 + 3, 0x80);
    out(COM1, 0x01);
    out(COM1 + 1, 0x00);
    out(COM1 + 3, 0x03);
    out(COM1 + 2, 0xC7);
    out(COM1 + 4, 0x0B);
    Serial
}

impl Serial {
    fn tx(&mut self, b: u8) {
        for _ in 0..TX_POLLS {
            if inp(COM1 + 5) & 0x20 != 0 {
                out(COM1, b);
                return;
            }
            core::hint::spin_loop();
        }
        // Stalled UART: drop the byte.
    }
}

impl Write for Serial {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        for b in s.bytes() {
            self.tx(b);
        }
        Ok(())
    }
}

pub fn log(msg: &str) {
    let mut port = serial();
    let _ = writeln!(port, "{msg}");
}

/// NBL-37: HAL console trait over the 16550 UART.
pub struct SerialConsole;

impl hal::console::ConsoleOut for SerialConsole {
    fn write_str(&mut self, s: &str) {
        let mut uart = serial();
        let _ = uart.write_str(s);
    }
}

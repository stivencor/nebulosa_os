//! Spike console via QEMU semihosting (migrated from the NBL-7 spike).
//!
//! The Limine HHDM (0xffff0000…) maps only RAM, so PL011 MMIO faults until
//! the kernel manages its own page tables (Fase 5+). Semihosting is an HLT
//! trap handled by QEMU, independent of page tables.

use core::fmt::Write;
use nebulosa_hal::console::ConsoleOut;

const SYS_WRITE0: u64 = 0x04;

pub fn semihosting_call(op: u64, arg: u64) -> u64 {
    // SAFETY: HLT #0xF000 is the A64 semihosting trap; QEMU handles it
    // with -semihosting-config enabled and performs no memory access.
    unsafe {
        let ret;
        core::arch::asm!(
            "hlt #0xF000",
            in("w0") op as u32,
            in("x1") arg,
            lateout("x0") ret,
            options(nostack)
        );
        ret
    }
}

/// Console output: the PL011 once `uart::init` succeeded, semihosting
/// before that (or if the mapping failed). The deterministic exit stays on
/// semihosting either way.
pub fn write_bytes(bytes: &[u8]) {
    if crate::uart::ready() {
        for b in bytes {
            crate::uart::write_byte(*b);
        }
        return;
    }
    // Semihosting SYS_WRITE0 needs a NUL-terminated buffer.
    let mut buf = [0u8; 513];
    let n = bytes.len().min(buf.len() - 1);
    buf[..n].copy_from_slice(&bytes[..n]);
    semihosting_call(SYS_WRITE0, core::ptr::from_ref(&buf).cast::<u8>() as u64);
}

pub fn log(msg: &str) {
    write_bytes(msg.as_bytes());
}

pub struct Console {
    buf: [u8; 512],
    len: usize,
}

impl Default for Console {
    fn default() -> Self {
        Self::new()
    }
}

impl Console {
    pub const fn new() -> Self {
        Self {
            buf: [0; 512],
            len: 0,
        }
    }

    fn flush(&mut self) {
        if self.len > 0 {
            self.buf[self.len] = 0;
            write_bytes(&self.buf[..self.len]);
            self.len = 0;
        }
    }
}

impl Write for Console {
    fn write_str(&mut self, s: &str) -> core::fmt::Result {
        for b in s.bytes() {
            if self.len >= self.buf.len() - 1 {
                self.flush();
            }
            self.buf[self.len] = b;
            self.len += 1;
            if b == b'\n' {
                self.flush();
            }
        }
        Ok(())
    }
}

/// NBL-37: HAL console trait over the PL011 driver.
pub struct Pl011Console;

impl ConsoleOut for Pl011Console {
    fn write_str(&mut self, s: &str) {
        for b in s.bytes() {
            crate::uart::write_byte(b);
        }
    }
}

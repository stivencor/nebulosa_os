//! Spike console via QEMU semihosting (migrated from the NBL-7 spike).
//!
//! The Limine HHDM (0xffff0000…) maps only RAM, so PL011 MMIO faults until
//! the kernel manages its own page tables (Fase 5+). Semihosting is an HLT
//! trap handled by QEMU, independent of page tables.

use core::fmt::Write;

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

pub fn log(msg: &str) {
    let mut buf = [0u8; 512];
    let n = msg.len().min(buf.len() - 1);
    buf[..n].copy_from_slice(&msg.as_bytes()[..n]);
    semihosting_call(SYS_WRITE0, core::ptr::from_ref(&buf).cast::<u8>() as u64);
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
            semihosting_call(
                SYS_WRITE0,
                core::ptr::from_ref(&self.buf).cast::<u8>() as u64,
            );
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

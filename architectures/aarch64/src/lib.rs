//! AArch64 architecture support for Nebulosa OS (NBL-17).
//!
//! Per ADR-0003, all system-register access lives here. The spike console
//! is semihosting (HHDM maps only RAM until paging, Fase 5+); the EL1
//! vector table lands with basic sync/IRQ handling.

#![no_std]

pub mod console;
pub mod context;
pub mod exceptions;
pub mod framebuffer;
pub mod paging;
pub mod timer;
pub mod uart;
pub mod userland;

/// Deterministic shutdown via semihosting SYS_EXIT (handled by QEMU).
pub fn exit(status: u32) -> ! {
    const SYS_EXIT: u64 = 0x18;
    const ADP_STOPPED_APPLICATION_EXIT: u64 = 0x20026;
    let block = [ADP_STOPPED_APPLICATION_EXIT, status as u64];
    // SAFETY: block outlives the call; QEMU reads it synchronously.
    unsafe {
        core::arch::asm!(
            "hlt #0xF000",
            in("w0") SYS_EXIT as u32,
            in("x1") core::ptr::from_ref(&block).cast::<u8>(),
            options(nostack)
        );
    }
    loop {
        // SAFETY: wfe is a harmless wait-for-event hint on aarch64.
        unsafe { core::arch::asm!("wfe", options(nostack)) };
    }
}

//! x86_64 architecture support for Nebulosa OS (NBL-16).
//!
//! Per ADR-0003, all register access lives here — the kernel consumes this
//! crate and never touches hardware directly. Serial and the deterministic
//! QEMU exit are migrated from the NBL-9 spike; the IDT lands with basic
//! handlers (breakpoint continues, fatal faults log + exit).

#![no_std]
// IDT handlers use the x86-interrupt ABI — nightly-only (ADR-0008: this is
// the feature that justifies the pinned nightly toolchain).
#![feature(abi_x86_interrupt)]

pub mod apic;
pub mod context;
pub mod framebuffer;
pub mod interrupts;
pub mod keyboard;
pub mod mouse;
pub mod paging;
pub mod serial;
pub mod storage;
pub mod timer;
pub mod userland;
pub mod vga;

use core::fmt::Write;
pub use serial::serial;
pub use x86_64::instructions::interrupts::{disable, enable};

/// Deterministic shutdown under QEMU's isa-debug-exit device.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u32)]
pub enum QemuExitCode {
    Success = 0x10,
    Failed = 0x11,
}

pub fn exit_qemu(exit_code: QemuExitCode) -> ! {
    // SAFETY: QEMU's isa-debug-exit port (0xf4) is the documented
    // deterministic shutdown mechanism for test kernels. NOTE: without the
    // device attached (VirtualBox, real hardware) this write freezes the
    // vCPU (0xf4 is the FDC DMA port) - never call it outside CI harnesses.
    unsafe {
        let mut port = x86_64::instructions::port::Port::new(0xf4);
        port.write(exit_code as u32);
    }
    loop {
        core::hint::spin_loop();
    }
}

/// Logs a fatal condition and exits QEMU with a failure code.
pub fn fatal(msg: &str) -> ! {
    let _ = writeln!(serial(), "[fatal] {msg}");
    exit_qemu(QemuExitCode::Failed);
}

/// Triggers a breakpoint exception; requires `interrupts::init()` first.
pub fn trigger_breakpoint() {
    // SAFETY: int3 with the IDT loaded is handled by breakpoint_handler
    // and execution resumes right after this instruction.
    unsafe { core::arch::asm!("int3") }
}

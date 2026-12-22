//! Interrupt descriptor table with basic handlers (NBL-16).
//!
//! - `breakpoint` (int3) logs and returns — the smoke test relies on it.
//! - Fatal faults (divide error, page fault, GPF) log and exit QEMU with a
//!   failure code instead of triple-faulting silently.

use crate::serial;
use core::fmt::Write;
use spin::Lazy;
use x86_64::structures::idt::{InterruptDescriptorTable, InterruptStackFrame, PageFaultErrorCode};

static IDT: Lazy<InterruptDescriptorTable> = Lazy::new(|| {
    let mut idt = InterruptDescriptorTable::new();
    idt.breakpoint.set_handler_fn(breakpoint_handler);
    idt.divide_error.set_handler_fn(divide_error_handler);
    idt.page_fault.set_handler_fn(page_fault_handler);
    idt.general_protection_fault
        .set_handler_fn(general_protection_fault_handler);
    // IRQ0 (remapped to vector 32): the PIT tick.
    idt[crate::timer::TIMER_VECTOR as u8].set_handler_fn(timer_handler);
    idt
});

extern "x86-interrupt" fn timer_handler(_stack_frame: InterruptStackFrame) {
    super::timer::timer_handler();
}

/// Loads the IDT. Call once during arch init.
pub fn init() {
    IDT.load();
    serial::log("[int] IDT loaded");
}

extern "x86-interrupt" fn breakpoint_handler(stack_frame: InterruptStackFrame) {
    let mut port = serial();
    let _ = writeln!(
        port,
        "[int] breakpoint handled at {:#?}",
        stack_frame.instruction_pointer
    );
    // Returns with iretq: execution continues after the int3.
}

extern "x86-interrupt" fn divide_error_handler(stack_frame: InterruptStackFrame) {
    let _ = writeln!(
        serial(),
        "[fatal] divide error at {:#?}",
        stack_frame.instruction_pointer
    );
    crate::exit_qemu(crate::QemuExitCode::Failed);
}

extern "x86-interrupt" fn page_fault_handler(
    stack_frame: InterruptStackFrame,
    error_code: PageFaultErrorCode,
) {
    let _ = writeln!(
        serial(),
        "[fatal] page fault at {:#?} (causes: {error_code:?}); cr2 = {:?}",
        stack_frame.instruction_pointer,
        x86_64::registers::control::Cr2::read()
    );
    crate::exit_qemu(crate::QemuExitCode::Failed);
}

extern "x86-interrupt" fn general_protection_fault_handler(
    stack_frame: InterruptStackFrame,
    error_code: u64,
) {
    let _ = writeln!(
        serial(),
        "[fatal] general protection fault at {:#?} (error code {error_code:#x})",
        stack_frame.instruction_pointer
    );
    crate::exit_qemu(crate::QemuExitCode::Failed);
}

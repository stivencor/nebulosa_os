//! Interrupt descriptor table with basic handlers (NBL-16).
//!
//! - `breakpoint` (int3) logs and returns — the smoke test relies on it.
//! - Fatal faults (divide error, page fault, GPF) log and exit QEMU with a
//!   failure code instead of triple-faulting silently.

use crate::serial;
use core::fmt::Write;
use spin::Lazy;
use x86_64::registers::segmentation::SegmentSelector;
use x86_64::structures::idt::{InterruptDescriptorTable, InterruptStackFrame, PageFaultErrorCode};

static IDT: Lazy<InterruptDescriptorTable> = Lazy::new(|| {
    let mut idt = InterruptDescriptorTable::new();
    idt.breakpoint.set_handler_fn(breakpoint_handler);
    idt.divide_error.set_handler_fn(divide_error_handler);
    idt.page_fault.set_handler_fn(page_fault_handler);
    idt.general_protection_fault
        .set_handler_fn(general_protection_fault_handler);
    idt.invalid_opcode.set_handler_fn(invalid_opcode_handler);
    // SAFETY: the double-fault handler must not fault; it logs and exits.
    unsafe {
        idt.double_fault
            .set_handler_fn(double_fault_handler)
            .set_stack_index(0);
    }
    // IRQ0 (remapped to vector 32): the PIT tick / LAPIC timer.
    idt[crate::timer::TIMER_VECTOR as u8].set_handler_fn(timer_handler);
    // IRQ1 (routed by the IO-APIC, NBL-36): the PS/2 keyboard.
    idt[33].set_handler_fn(keyboard_handler);
    // IRQ12 (routed by the IO-APIC, NBL-62): the PS/2 mouse.
    idt[44].set_handler_fn(mouse_handler);
    // NBL-23: the ONLY user-callable gate — int 0x80 with DPL=3. Every other
    // vector keeps DPL=0, so a ring-3 `int` on any other vector faults (#GP)
    // instead of escalating privilege.
    // SAFETY: the stub address is a valid code pointer (global_asm below).
    unsafe {
        idt[0x80]
            .set_handler_addr(crate::userland::syscall_entry_addr())
            .set_privilege_level(x86_64::PrivilegeLevel::Ring3);
    }
    // NBL-31: the LAPIC spurious vector (0xFF, set in SPIV) must be caught —
    // a spurious interrupt requires NO EOI and no action.
    idt[255].set_handler_fn(spurious_handler);
    idt
});

extern "x86-interrupt" fn spurious_handler(_f: InterruptStackFrame) {
    // Spurious LAPIC interrupt: acknowledged by the CPU itself, no EOI.
}

extern "x86-interrupt" fn invalid_opcode_handler(stack_frame: InterruptStackFrame) {
    let _ = writeln!(
        serial(),
        "[fatal] invalid opcode at {:#?}",
        stack_frame.instruction_pointer
    );
    crate::exit_qemu(crate::QemuExitCode::Failed);
}

// SAFETY: registered on its own IST stack (index 0) so a faulting handler
// context cannot turn the #DF into a triple fault.
extern "x86-interrupt" fn double_fault_handler(
    stack_frame: InterruptStackFrame,
    error_code: u64,
) -> ! {
    let _ = writeln!(
        serial(),
        "[fatal] DOUBLE FAULT at {:#?} (error code {error_code:#x})",
        stack_frame.instruction_pointer
    );
    crate::exit_qemu(crate::QemuExitCode::Failed);
}

extern "x86-interrupt" fn timer_handler(_stack_frame: InterruptStackFrame) {
    super::timer::timer_handler();
}

extern "x86-interrupt" fn keyboard_handler(_stack_frame: InterruptStackFrame) {
    crate::keyboard::irq_handler();
}

extern "x86-interrupt" fn mouse_handler(_stack_frame: InterruptStackFrame) {
    crate::mouse::irq_handler();
}

/// Loads the IDT. Call once during arch init.
pub fn init() {
    IDT.load();
    serial::log("[int] IDT loaded");
}

/// NBL-23: rewrites the segment selector of a built IDT gate. The syscall
/// gate (0x80) is registered inside the Lazy initializer, which runs at the
/// FIRST `IDT.load()` — before the kernel's own GDT — so the gate captured
/// Limine's kernel CS. After our GDT is loaded, the selector must be patched
/// to our CS or the CPU rejects the gate with #GP(gate selector).
pub fn patch_gate_cs(vector: u8, cs: SegmentSelector) {
    // SAFETY: the IDT is a plain RAM table that stays put after load;
    // rewriting only the selector field of one entry keeps the rest intact.
    let entry = (&*IDT as *const InterruptDescriptorTable).cast::<u8>();
    unsafe {
        let slot = entry.add(vector as usize * 16).cast::<u64>() as *mut u64;
        let lo = slot.read_volatile();
        // Selector lives in bits [31:16]; type/DPL/P ([47:32]) must survive.
        slot.write_volatile((lo & !0x0000_0000_FFFF_0000) | ((cs.0 as u64) << 16));
    }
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
    mut stack_frame: InterruptStackFrame,
    error_code: PageFaultErrorCode,
) {
    // NBL-49: a ring-3 fault is contained - logged with the process id and
    // the fault address, then the CPU frame is rewritten to land in the
    // kernel tail (which restores the boot space and ends the smoke).
    let user_fault = stack_frame.code_segment.0 & 0b11 == 0b11;
    if user_fault {
        let cr2 = x86_64::registers::control::Cr2::read()
            .map(|v| v.as_u64())
            .unwrap_or(0);
        let rip = stack_frame.instruction_pointer.as_u64();
        // SAFETY: from_mut points at the frame start (RIP, CS, RFLAGS, RSP,
        // SS) on the kernel stack the handler runs on; nobody else touches
        // it before the iretq.
        let ok = unsafe {
            crate::userland::handle_user_fault(
                core::ptr::from_mut(&mut stack_frame) as *mut u64,
                rip,
                cr2,
                error_code.bits(),
            )
        };
        if !ok {
            let _ = writeln!(
                serial(),
                "[fatal] unexpected user fault (other process incomplete)"
            );
            crate::exit_qemu(crate::QemuExitCode::Failed);
        }
        // The rewritten frame's iretq lands in user_smoke_after (Success).
        return;
    }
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

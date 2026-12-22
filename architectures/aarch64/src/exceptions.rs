//! EL1 vector table (VBAR_EL1) with basic sync/IRQ handling (NBL-17).
//!
//! Hand-rolled on purpose (decision documented in DEPENDENCIES.md): the
//! spike needs 16 branch stubs + ESR decode - ~100 lines, no crate.
//!
//! The stubs save x0-x30 (exceptions preserve nothing), call a Rust handler
//! with the frame pointer, restore and `eret`. The sync handler decodes
//! ESR_EL1.EC: BRK (0x3C) advances ELR and continues; anything else is fatal
//! (log + halt via semihosting).

use crate::console;
use core::arch::asm;
use core::sync::atomic::{AtomicU64, Ordering};

/// ESR_EL1.EC for a BRK instruction (AArch64).
const EC_BRK: u64 = 0x3C;
/// ESR_EL1.EC for an SVC instruction from AArch64 (NBL-23 syscall path).
const EC_SVC: u64 = 0x15;

// Both are `static mut` so they land in .bss (writable): non-mut zeroed
// statics go to .rodata and the stubs/handlers must write them.
// SAFETY (crate-wide): single-core spike, exception context only.
static mut SYNC_HANDLED: AtomicU64 = AtomicU64::new(0);

#[repr(C)]
struct Frame {
    // x0-x30 saved by the stub (16 stp pairs; x30 shares the last pair).
    _regs: [u64; 32],
}

extern "C" {
    static exception_vectors: u8;
}

fn read_esr_el1() -> u64 {
    let v;
    // SAFETY: system register read, no side effects.
    unsafe { asm!("mrs {}, esr_el1", out(reg) v, options(nostack)) };
    v
}

fn read_far_el1() -> u64 {
    let v;
    // SAFETY: system register read, no side effects.
    unsafe { asm!("mrs {}, far_el1", out(reg) v, options(nostack)) };
    v
}

fn read_elr_el1() -> u64 {
    let v;
    // SAFETY: system register read, no side effects.
    unsafe { asm!("mrs {}, elr_el1", out(reg) v, options(nostack)) };
    v
}

/// Sync exception (current EL, SP_EL1 - vector offset 0x200).
#[no_mangle]
extern "C" fn sync_handler(_frame: *mut Frame) {
    let esr = read_esr_el1();
    let ec = (esr >> 26) & 0x3F;
    if ec == EC_BRK {
        // BRK is 4 bytes wide on AArch64: resume right past it. The advance
        // goes into the FRAME's ELR slot - the stub epilogue reloads
        // SPSR/ELR from the frame (the banks may hold another thread's state
        // by the time a frozen handler resumes), so a bank-only write here
        // would be overwritten and re-execute the same BRK forever.
        unsafe {
            let elr = *(_frame.byte_add(264) as *mut u64);
            *(_frame.byte_add(264) as *mut u64) = elr.wrapping_add(4);
        }
        // SAFETY: static mut, single-core spike, exception context only.
        // Raw-pointer access avoids the shared-ref-to-mutable-static lint.
        unsafe { (*core::ptr::addr_of_mut!(SYNC_HANDLED)).fetch_add(1, Ordering::Relaxed) };
        console::log("[int] breakpoint (BRK) handled, ELR advanced\n");
    } else if ec == EC_SVC {
        // NBL-23: an SVC â€” from EL0 (first userspace process) or EL1. The
        // stub's SP0 path already captured the interrupted SP correctly for
        // both EL0t and EL1t (both live in SP_EL0).
        // SAFETY: the frame pointer came from the stub (exception context).
        unsafe { crate::userland::svc_dispatch(_frame as *const u64) };
    } else {
        console::log("[fatal] unhandled sync exception: EC=");
        let mut buf = [0u8; 32];
        console::log(fmt_hex(ec, &mut buf));
        console::log(" ESR=");
        console::log(fmt_hex(esr, &mut buf));
        console::log(" FAR=");
        console::log(fmt_hex(read_far_el1(), &mut buf));
        console::log(" ELR=");
        console::log(fmt_hex(read_elr_el1(), &mut buf));
        console::log(" frame=");
        console::log(fmt_hex(_frame as u64, &mut buf));
        console::log("\n");
        // Deterministic exit instead of halt: the semihosting chardev only
        // flushes on shutdown, so a halt would hide the diagnostics.
        crate::exit(1);
    }
}

/// IRQ (current EL - vector offsets 0x080/0x280): dispatched to the
/// generic timer / GIC driver (NBL-28).
#[no_mangle]
extern "C" fn irq_handler(_frame: *mut Frame) {
    crate::timer::irq_dispatch();
}

/// FIQ + SError + lower-EL vectors all end here in the spike.
#[no_mangle]
extern "C" fn unhandled_vector(_frame: *mut Frame) {
    let mut buf = [0u8; 32];
    console::log("[fatal] unexpected exception vector: EC=");
    console::log(fmt_hex((read_esr_el1() >> 26) & 0x3F, &mut buf));
    console::log(" ESR=");
    console::log(fmt_hex(read_esr_el1(), &mut buf));
    console::log(" ELR=");
    console::log(fmt_hex(read_elr_el1(), &mut buf));
    console::log("\n");
    crate::exit(1);
}

fn fmt_hex(mut v: u64, buf: &mut [u8]) -> &str {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut i = buf.len();
    if v == 0 {
        i -= 1;
        buf[i] = b'0';
    }
    while v > 0 && i > 0 {
        i -= 1;
        buf[i] = HEX[(v & 0xF) as usize];
        v >>= 4;
    }
    i -= 2;
    buf[i] = b'0';
    buf[i + 1] = b'x';
    core::str::from_utf8(&buf[i..]).unwrap_or("?")
}

core::arch::global_asm!(
    // 16 vectors * 128 bytes; the kernel runs at EL1 with SP_EL1, so the
    // live entries are offsets 0x200 (sync) and 0x280 (IRQ). Stubs switch to
    // the CURRENT THREAD's exception stack (top held in TPIDR_EL1 - with
    // preemption, a frozen handler frame must live on the interrupted
    // thread's own stack) and only clobber x16/x17 (IP0/IP1).
    ".section .text.exceptions, \"ax\"",
    ".balign 2048",
    ".global exception_vectors",
    "exception_vectors:",
    ".balign 128; b sync_stub",      // 0x000 cur EL SP0 sync (SPSel=0!)
    ".balign 128; b irq_stub",       // 0x080 cur EL SP0 irq (SPSel=0!)
    ".balign 128; b unhandled_stub", // 0x100 cur EL SP0 fiq
    ".balign 128; b unhandled_stub", // 0x180 cur EL SP0 serr
    ".balign 128; b sync_stub",      // 0x200 cur EL SPx sync
    ".balign 128; b irq_stub",       // 0x280 cur EL SPx irq
    ".balign 128; b irq_stub",       // 0x300 cur EL SPx fiq
    ".balign 128; b unhandled_stub", // 0x380 cur EL SPx serr
    ".balign 128; b sync_stub",      // 0x400 lower EL A64 sync (NBL-23: SVC from EL0)
    ".balign 128; b unhandled_stub", // 0x480 lower EL A64 irq
    ".balign 128; b unhandled_stub", // 0x500 lower EL A64 fiq
    ".balign 128; b unhandled_stub", // 0x580 lower EL A64 serr
    ".balign 128; b unhandled_stub", // 0x600 lower EL A32 sync
    ".balign 128; b unhandled_stub", // 0x680 lower EL A32 irq
    ".balign 128; b unhandled_stub", // 0x700 lower EL A32 fiq
    ".balign 128; b unhandled_stub", // 0x780 lower EL A32 serr
    "sync_stub:",
    // SP0 path: correct for EL1t (kernel, BRK smoke) AND for EL0 SVC entries
    // (NBL-23: the interrupted SP of an EL0t context also lives in SP_EL0).
    // Only an EL1h sync (vector 0x200) would restore the wrong bank - guest
    // syncs from EL1h threads are fatal in this spike, so it never returns.
    "mrs x16, tpidr_el1", // current thread's exception stack top
    "mrs x17, sp_el0",    // interrupted sp: kernel runs EL1t, so the
    // live sp is SP_EL0 (QEMU forces M=EL1h on
    // entry, so `mov sp` here is SP_EL1 junk)
    "mov sp, x16", // switch to the exception stack
    "stp x0, x1, [sp, #0]",
    "stp x2, x3, [sp, #16]",
    "stp x4, x5, [sp, #32]",
    "stp x6, x7, [sp, #48]",
    "stp x8, x9, [sp, #64]",
    "stp x10, x11, [sp, #80]",
    "stp x12, x13, [sp, #96]",
    "stp x14, x15, [sp, #112]",
    "stp x16, x17, [sp, #128]",
    "stp x18, x19, [sp, #144]",
    "stp x20, x21, [sp, #160]",
    "stp x22, x23, [sp, #176]",
    "stp x24, x25, [sp, #192]",
    "stp x26, x27, [sp, #208]",
    "stp x28, x29, [sp, #224]",
    "str x30, [sp, #240]",
    "str x17, [sp, #248]", // interrupted sp, for evidence
    // ERET state goes in the frame: the handler may context-switch away and
    // this stub only returns MUCH later (after other threads took their own
    // exceptions), so SPSR_EL1/ELR_EL1 must be reloaded from private storage.
    "mrs x16, spsr_el1",
    "str x16, [sp, #256]",
    "mrs x16, elr_el1",
    "str x16, [sp, #264]",
    "mov x0, sp",
    "bl sync_handler",
    "ldr x16, [sp, #256]",
    "msr spsr_el1, x16",
    "ldr x16, [sp, #264]",
    "msr elr_el1, x16",
    "ldr x17, [sp, #248]",
    "ldp x0, x1, [sp, #0]",
    "ldp x2, x3, [sp, #16]",
    "ldp x4, x5, [sp, #32]",
    "ldp x6, x7, [sp, #48]",
    "ldp x8, x9, [sp, #64]",
    "ldp x10, x11, [sp, #80]",
    "ldp x12, x13, [sp, #96]",
    "ldp x14, x15, [sp, #112]",
    "ldp x16, x17, [sp, #128]",
    "ldp x18, x19, [sp, #144]",
    "ldp x20, x21, [sp, #160]",
    "ldp x22, x23, [sp, #176]",
    "ldp x24, x25, [sp, #192]",
    "ldp x26, x27, [sp, #208]",
    "ldp x28, x29, [sp, #224]",
    "ldr x30, [sp, #240]",
    "msr sp_el0, x17", // restore the interrupted sp (SP_EL0)
    "eret",
    "irq_stub:",
    // The interrupted context may be EL1t (kernel + threads resumed via eret)
    // or EL1h (threads spawned from inside a handler): pick the live sp bank.
    "mrs x16, spsr_el1", // interrupted PSTATE, set by the entry
    "tbnz x16, #0, 9f",  // bit0 = SPSel: 1=EL1h, 0=EL1t
    "mrs x17, sp_el0",   // EL1t: live sp is SP_EL0
    "b 8f",
    "9: mov x17, sp",        // EL1h: live sp is SP_EL1 (still live here)
    "8: mrs x16, tpidr_el1", // current thread's exception stack top
    "mov sp, x16",           // switch to the exception stack
    "stp x0, x1, [sp, #0]",
    "stp x2, x3, [sp, #16]",
    "stp x4, x5, [sp, #32]",
    "stp x6, x7, [sp, #48]",
    "stp x8, x9, [sp, #64]",
    "stp x10, x11, [sp, #80]",
    "stp x12, x13, [sp, #96]",
    "stp x14, x15, [sp, #112]",
    "stp x16, x17, [sp, #128]",
    "stp x18, x19, [sp, #144]",
    "stp x20, x21, [sp, #160]",
    "stp x22, x23, [sp, #176]",
    "stp x24, x25, [sp, #192]",
    "stp x26, x27, [sp, #208]",
    "stp x28, x29, [sp, #224]",
    "str x30, [sp, #240]",
    "str x17, [sp, #248]", // interrupted sp, for evidence
    "mrs x16, spsr_el1",
    "str x16, [sp, #256]",
    "mrs x16, elr_el1",
    "str x16, [sp, #264]",
    "mov x0, sp",
    "bl irq_handler",
    "ldr x16, [sp, #256]",
    "msr spsr_el1, x16",
    "ldr x16, [sp, #264]",
    "msr elr_el1, x16",
    "ldr x17, [sp, #248]",
    "ldp x0, x1, [sp, #0]",
    "ldp x2, x3, [sp, #16]",
    "ldp x4, x5, [sp, #32]",
    "ldp x6, x7, [sp, #48]",
    "ldp x8, x9, [sp, #64]",
    "ldp x10, x11, [sp, #80]",
    "ldp x12, x13, [sp, #96]",
    "ldp x14, x15, [sp, #112]",
    "ldp x16, x17, [sp, #128]",
    "ldp x18, x19, [sp, #144]",
    "ldp x20, x21, [sp, #160]",
    "ldp x22, x23, [sp, #176]",
    "ldp x24, x25, [sp, #192]",
    "ldp x26, x27, [sp, #208]",
    "ldp x28, x29, [sp, #224]",
    "ldr x30, [sp, #240]",
    "ldr x16, [sp, #256]", // interrupted PSTATE from the frame
    "tbnz x16, #0, 7f",
    "ldr x17, [sp, #248]",
    "msr sp_el0, x17", // EL1t: restore SP_EL0
    "b 6f",
    "7: mov sp, x17", // EL1h: restore the interrupted SP_EL1
    "6: eret",
    "unhandled_stub:",
    "mrs x16, tpidr_el1",
    "mov sp, x16",
    "mov x0, sp",
    "bl unhandled_vector",
    "b .",
);

/// Exception stack for the stubs: SP_EL1's bank is unreliable here (QEMU
/// rejects `msr sp_el1` with EC=0 and the Limine-provided value is a tiny
/// region), so the stubs switch to this static stack in .bss instead.
/// `static mut` is deliberate: non-mut zeroed statics land in .rodata.
#[used]
pub static mut EXCEPTION_STACK: [u64; 512] = [0; 512]; // 4 KiB

/// Loads the vector table into VBAR_EL1 and installs the boot thread's
/// exception stack in TPIDR_EL1. Call once during arch init.
pub fn init() {
    // The stubs read the exception stack top from TPIDR_EL1; the boot thread
    // uses the static boot stack until the scheduler installs per-thread
    // stacks (context switch loads each thread's own top).
    // SAFETY: TPIDR_EL1 is EL1-only state; setting it is part of early init.
    unsafe {
        asm!(
            "adrp x16, {exc_stack}",
            "add x16, x16, :lo12:{exc_stack}",
            // 288-byte headroom inside the 4 KiB array: the stubs write the
            // frame at [tpidr .. tpidr+264], so the top must be len*8-288
            // (same convention as context::Thread::spawn). The original
            // #4080 overflowed the array into neighboring .bss statics.
            "add x16, x16, #3808",
            "msr tpidr_el1, x16",
            exc_stack = sym EXCEPTION_STACK,
            options(nostack)
        );
    }
    // Limine enters the kernel with CPACR_EL1.FPEN = 0: any FP/NEON
    // instruction (the compiler emits them for memcpy/copy_from_slice even
    // though we never use floats) traps with EC=7. Enable FP/SIMD for EL0
    // and EL1. (Evidence: qemu -d int showed ESR EC=7 at semihosting_call.)
    const CPACR_FPEN_SMEN: u64 = (0b11 << 20) | (0b11 << 22);
    // SAFETY: CPACR_EL1 is an EL1 system register; enabling FP/SIMD is the
    // documented early-kernel setup before any FP-capable code runs.
    unsafe { asm!("msr cpacr_el1, {}", in(reg) CPACR_FPEN_SMEN, options(nostack)) };

    let table = core::ptr::addr_of!(exception_vectors) as u64;
    let mut buf = [0u8; 32];
    console::log("[int] init: writing VBAR_EL1 = ");
    console::log(fmt_hex(table, &mut buf));
    console::log("\n");
    // SAFETY: VBAR_EL1 requires 2 KiB alignment; the table is .balign 2048.
    unsafe {
        asm!("msr vbar_el1, {}", in(reg) table, options(nostack));
    }
    let vbar = read_vbar_el1();
    console::log("[int] init: VBAR_EL1 readback = ");
    console::log(fmt_hex(vbar, &mut buf));
    console::log("\n");
}

fn read_vbar_el1() -> u64 {
    let v;
    // SAFETY: system register read, no side effects.
    unsafe { asm!("mrs {}, vbar_el1", out(reg) v, options(nostack)) };
    v
}

/// Triggers a BRK (breakpoint) sync exception; requires `init()` first.
pub fn trigger_breakpoint() {
    // SAFETY: BRK with the vector table loaded is handled by sync_handler,
    // which advances ELR past the instruction and resumes execution.
    unsafe { asm!("brk #0", options(nostack)) };
}

/// How many BRK exceptions have been handled (smoke evidence).
pub fn sync_handled() -> u64 {
    // SAFETY: static mut, single-core spike.
    unsafe { (*core::ptr::addr_of_mut!(SYNC_HANDLED)).load(Ordering::Relaxed) }
}

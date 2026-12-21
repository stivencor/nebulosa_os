//! EL1 vector table (VBAR_EL1) with basic sync/IRQ handling (NBL-17).
//!
//! Hand-rolled on purpose (decision documented in DEPENDENCIES.md): the
//! spike needs 16 branch stubs + ESR decode â€” ~100 lines, no crate.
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

fn write_elr_el1(v: u64) {
    // SAFETY: advancing ELR past a BRK is the documented way to resume.
    unsafe { asm!("msr elr_el1, {}", in(reg) v, options(nostack)) }
}

/// Sync exception (current EL, SP_EL1 â€” vector offset 0x200).
#[no_mangle]
extern "C" fn sync_handler(_frame: *mut Frame) {
    let esr = read_esr_el1();
    let ec = (esr >> 26) & 0x3F;
    if ec == EC_BRK {
        // BRK is 4 bytes wide on AArch64: resume right past it.
        write_elr_el1(read_elr_el1() + 4);
        // SAFETY: static mut, single-core spike, exception context only.
        // Raw-pointer access avoids the shared-ref-to-mutable-static lint.
        unsafe { (*core::ptr::addr_of_mut!(SYNC_HANDLED)).fetch_add(1, Ordering::Relaxed) };
        console::log("[int] breakpoint (BRK) handled, ELR advanced\n");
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

/// IRQ (current EL, SP_EL1 — vector offset 0x280): dispatched to the
/// generic timer / GIC driver (NBL-28).
#[no_mangle]
extern "C" fn irq_handler(frame: *mut Frame) {
    // DIAG: log the interrupted SP (frame+248) of the first few IRQs.
    // SAFETY: static mut, exception context only.
    unsafe {
        static N: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);
        let n = N.fetch_add(1, Ordering::Relaxed);
        if n < 3 {
            let sp_saved = *(frame.byte_add(248) as *const u64);
            console::log("[int] irq sp_saved=");
            let mut buf = [0u8; 32];
            console::log(fmt_hex(sp_saved, &mut buf));
            console::log(" elr=");
            console::log(fmt_hex(read_elr_el1(), &mut buf));
            console::log("\n");
        }
    }
    crate::timer::irq_dispatch();
}

/// FIQ + SError + lower-EL vectors all end here in the spike.
#[no_mangle]
extern "C" fn unhandled_vector(_frame: *mut Frame) {
    console::log("[fatal] unexpected exception vector\n");
    halt();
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

fn halt() -> ! {
    loop {
        // SAFETY: wfe is a harmless wait-for-event hint on aarch64.
        unsafe { asm!("wfe", options(nostack)) };
    }
}

core::arch::global_asm!(
    // 16 vectors ? 128 bytes; the kernel runs at EL1 with SP_EL1, so the
    // live entries are offsets 0x200 (sync) and 0x280 (IRQ). Stubs switch to
    // the CURRENT THREAD's exception stack (top held in TPIDR_EL1 â€” with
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
    ".balign 128; b irq_stub", // 0x300 cur EL SPx fiq
    ".balign 128; b unhandled_stub", // 0x380 cur EL SPx serr
    ".balign 128; b unhandled_stub", // 0x400 lower EL A64 sync
    ".balign 128; b unhandled_stub", // 0x480 lower EL A64 irq
    ".balign 128; b unhandled_stub", // 0x500 lower EL A64 fiq
    ".balign 128; b unhandled_stub", // 0x580 lower EL A64 serr
    ".balign 128; b unhandled_stub", // 0x600 lower EL A32 sync
    ".balign 128; b unhandled_stub", // 0x680 lower EL A32 irq
    ".balign 128; b unhandled_stub", // 0x700 lower EL A32 fiq
    ".balign 128; b unhandled_stub", // 0x780 lower EL A32 serr
    "sync_stub:",
    "mrs x16, tpidr_el1",           // current thread's exception stack top
    "mov x17, sp",                  // interrupted sp (IP1 scratch)
    "mov sp, x16",                  // switch to the exception stack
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
    "str x17, [sp, #248]",          // interrupted sp, for evidence
    "mov x0, sp",
    "bl sync_handler",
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
    "mov sp, x17",                  // restore the interrupted sp
    "eret",
    "irq_stub:",
    "mrs x16, tpidr_el1",           // current thread's exception stack top
    "mov x17, sp",                  // interrupted sp (IP1 scratch)
    "mov sp, x16",                  // switch to the exception stack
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
    "str x17, [sp, #248]",          // interrupted sp, for evidence
    "mov x0, sp",
    "bl irq_handler",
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
    "mov sp, x17",                  // restore the interrupted sp
    "eret",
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
            "add x16, x16, #4080",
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

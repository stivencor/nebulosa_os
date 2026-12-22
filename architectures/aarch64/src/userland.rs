//! First userspace support (NBL-23, aarch64): EL0 entry via `eret`, the SVC
//! syscall path, and the kernel resume trampoline.
//!
//! Spike scope (documented for the security review):
//! - Single user process, entered with DAIF masked: no preemption of
//!   userspace yet.
//! - The kernel runs at EL1t (SP_EL0 active) and the user at EL0t (also
//!   SP_EL0): the SAME bank, so the kernel SP is saved before the eret and
//!   carried back through the stub's sp_saved frame slot (ADR-0009 layout).
//! - EL1 reads the user buffer through its user VA directly: Cortex-A57 is
//!   ARMv8.0 (no PAN); on v8.1+ the equivalent needs PSTATE.PAN=0 or a copy
//!   through the HHDM (noted for the security review).
//!
//! Syscall contract (parity with x86_64): `x8=1` → write (x0 = user VA of an
//! u64 counter). After 3 round-trips the dispatcher rewrites the frame's
//! SPSR/ELR/sp_saved so the stub's eret lands in the kernel
//! (`aarch64_user_resume`), proving control is regained safely.

use crate::console::{self, Console};
use core::arch::asm;
use core::fmt::Write;

/// Kernel SP at the EL0 transition; restored through the frame's sp_saved
/// slot when the smoke ends.
static mut KERNEL_SP: u64 = 0;

/// The user program: x19 = data page VA (seeded by the kernel before eret).
/// loop: increment the counter, x8=1 (write), x0=data VA, svc 0, b loop.
pub const USER_CODE: [u8; 32] = {
    let mut b = [0u8; 32];
    let w: [u32; 8] = [
        0xF940_0260, // ldr x0, [x19]
        0x9100_0400, // add x0, x0, #1
        0xF900_0260, // str x0, [x19]
        0xD280_0028, // mov x8, #1
        0xAA13_03E0, // mov x0, x19
        0xD280_0101, // mov x1, #8
        0xD400_0001, // svc #0
        0x17FF_FFF9, // b loop (-7 words)
    ];
    let mut i = 0;
    while i < 8 {
        let v = w[i].to_le_bytes();
        b[i * 4] = v[0];
        b[i * 4 + 1] = v[1];
        b[i * 4 + 2] = v[2];
        b[i * 4 + 3] = v[3];
        i += 1;
    }
    b
};

/// Enters the userspace process at EL0. `kernel_sp` is the caller's SP; it
/// comes back through the frame's sp_saved slot on exit.
///
/// # Safety
/// `code`/`stack`/`data` must be mapped EL0-accessible in the ACTIVE address
/// space (switch_to'd by the caller); the process never returns — the exit
/// path resumes in `aarch64_user_resume`.
pub unsafe fn enter_el0(code: u64, stack: u64, data: u64, kernel_sp: u64) -> ! {
    // SAFETY: static mut, single-core spike, written before any SVC.
    unsafe {
        core::ptr::addr_of_mut!(KERNEL_SP).write_volatile(kernel_sp);
    }
    // SAFETY: system register writes + eret; the target mapping exists and
    // the SPSR masks DAIF (no preemption inside the user smoke).
    unsafe {
        asm!(
            "msr sp_el0, {ustack}",
            "msr spsr_el1, {spsr}", // EL0t + DAIF masked
            "msr elr_el1, {code}",
            "mov x19, {data}",
            "eret",
            ustack = in(reg) stack,
            spsr = in(reg) 0x3C0u64,
            code = in(reg) code,
            data = in(reg) data,
            options(noreturn)
        );
    }
}

/// SVC dispatch from sync_handler (EC=0x15). `frame` is the stub's saved
/// register frame (u64 slots): x0@[0], x8@[8], sp_saved@[31], SPSR@[32],
/// ELR@[33] (ADR-0009 layout).
///
/// # Safety
/// `frame` must point at the stub's saved exception frame on the current
/// thread's exception stack, in exception context.
pub unsafe fn svc_dispatch(frame: *const u64) {
    // SAFETY: the frame lives on the current thread's exception stack, in the
    // exception context; slots below are written back before the stub erets.
    let (nr, x0) = unsafe { (*frame.add(8), *frame) };
    match nr {
        1 => {
            // write: the buffer is the user's counter page — read through the
            // user VA (TTBR0 is the process; no PAN on Cortex-A57).
            let n = unsafe { (x0 as *const u64).read_volatile() };
            let _ = writeln!(Console::new(), "[user] syscall write n={n}");
            if n >= 3 {
                // Smoke complete: rewrite the frame so the stub's eret lands
                // back in the kernel with the saved kernel SP.
                unsafe {
                    let ksp = core::ptr::addr_of_mut!(KERNEL_SP).read_volatile();
                    (frame.add(31) as *mut u64).write_volatile(ksp);
                    (frame.add(32) as *mut u64).write_volatile(0x3C4); // EL1t+DAIF
                    let f: unsafe extern "C" fn() = aarch64_user_resume;
                    (frame.add(33) as *mut u64).write_volatile(f as *const () as u64);
                }
            }
        }
        other => {
            let _ = writeln!(
                Console::new(),
                "[user] unknown syscall nr={other} (ignored)"
            );
        }
    }
}

/// Kernel-side tail of the user smoke: reached only via the rewritten frame
/// (SPSR=EL1t, ELR=here, SP_EL0=kernel SP). Prints [ready] and exits — the
/// boot's own tail never runs (same pattern as the x86_64 user smoke).
extern "Rust" fn user_smoke_after() {
    console::log("[user] kernel regained control after userspace round-trips\n");
    console::log("[ready]\n");
    crate::exit(0);
}

extern "C" {
    fn aarch64_user_resume();
}

core::arch::global_asm!(
    ".section .text.userland, \"ax\"",
    ".global aarch64_user_resume",
    "aarch64_user_resume:",
    "bl {after}",
    "wfe", // unreachable: user_smoke_after exits QEMU
    after = sym user_smoke_after,
);

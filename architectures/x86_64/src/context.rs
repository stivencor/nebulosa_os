//! Thread context and cooperative context switch (NBL-22, ADR-0005).
//!
//! Design: each thread owns a stack; the saved context is just the stack
//! pointer. The callee-saved registers and the resume address are stored ON
//! the stack by `switch_to` (push sequence + implicit return address), so a
//! freshly spawned thread only needs a hand-crafted stack whose `ret` target
//! is its entry point.
//!
//! `switch_to` is written in global asm because it swaps callee-saved
//! registers the compiler otherwise assumes are preserved.

use core::arch::asm;

/// Saved machine state of a switched-out thread: just the stack pointer.
/// The registers live on the stack (pushed by `switch_to`).
#[repr(C)]
pub struct Context {
    pub saved_rsp: u64,
}

/// A thread: stack + saved context + per-thread counter for the smoke.
pub struct Thread<'a> {
    pub stack: &'a mut [u8],
    pub context: Context,
    pub ticks: u64,
}

impl<'a> Thread<'a> {
    /// Creates a thread whose entry is `entry`. The stack is crafted so the
    /// first switch pops zeroes into the callee-saved registers and `ret`s
    /// into `entry` with RSP ≡ 8 (mod 16), per the System V ABI.
    ///
    /// # Safety
    /// `stack` must be exclusively owned and at least 512 bytes; `entry`
    /// must be a valid kernel-code pointer for the thread's lifetime.
    pub unsafe fn spawn(stack: &'a mut [u8], entry: extern "C" fn()) -> Self {
        let base = stack.as_mut_ptr() as u64;
        let top = (base + stack.len() as u64) & !0xF;

        // Crafted frame, descending: entry at top-8; callee-saved zeroes
        // below; initial saved_rsp = top - 56 (rsp ≡ 8 mod 16 at entry).
        unsafe {
            ((top - 8) as *mut u64).write_volatile(entry as usize as u64);
            for off in [16, 24, 32, 40, 48] {
                ((top - off) as *mut u64).write_volatile(0);
            }
        }

        Self {
            stack,
            context: Context {
                saved_rsp: top - 56,
            },
            ticks: 0,
        }
    }
}

/// Saves the current thread's state into `from` and resumes `to`.
///
/// # Safety
/// Both threads' stacks must be exclusively owned and valid; the caller must
/// not touch either stack except through the Thread API.
#[inline(never)]
pub unsafe fn switch_to(from: &mut Context, to: &mut Context) {
    // SAFETY: rdi/rsi point at valid Contexts; the asm preserves the
    // compiler's registers by pushing/popping them on the from-thread's
    // stack (the standard context-switch contract).
    asm!(
        "push rbp",
        "push rbx",
        "push r12",
        "push r13",
        "push r14",
        "push r15",
        "mov [rdi], rsp",   // from->saved_rsp
        "mov rsp, [rsi]",   // switch stacks
        "pop r15",
        "pop r14",
        "pop r13",
        "pop r12",
        "pop rbx",
        "pop rbp",
        "ret",              // resume to (fresh: entry | old: call site)
        in("rdi") from as *mut Context,
        in("rsi") to as *mut Context,
        options(nostack),
    );
}

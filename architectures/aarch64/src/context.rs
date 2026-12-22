//! Thread context and cooperative context switch (NBL-28, mirrors the
//! x86_64 NBL-22 design).
//!
//! Each thread owns a stack; the saved context is the stack pointer plus the
//! top of its private exception stack. The callee-saved registers live on
//! the thread's stack (pushed by `switch_to`), so a freshly spawned thread
//! only needs a hand-crafted frame whose `ret` target is its entry point.
//!
//! The exception-stack top travels in the context because the vector-table
//! stubs switch to it via TPIDR_EL1: with preemptive switching, a frozen
//! handler frame must live on the interrupted thread's own exception stack
//! (a shared static stack would be corrupted by the next eviction).

use core::arch::asm;

/// Saved machine state of a switched-out thread: stack pointer + the top of
/// its private exception stack (loaded into TPIDR_EL1 on resume) + the user
/// address-space root to load into TTBR0_EL1 on resume (NBL-28: preemption
/// must keep each thread's mappings active).
#[repr(C)]
pub struct Context {
    pub saved_sp: u64,
    pub exc_stack_top: u64,
    pub ttbr0: u64,
}

/// A thread: stack + saved context.
pub struct Thread<'a> {
    pub stack: &'a mut [u8],
    pub context: Context,
}

impl<'a> Thread<'a> {
    /// Creates a thread whose entry is `entry`, with `exc_stack` as its
    /// private exception stack. The frame is crafted so the first switch
    /// pops zeroes into x19-x29 and `ret`s into `entry`.
    ///
    /// # Safety
    /// `stack` and `exc_stack` must be exclusively owned for the thread's
    /// lifetime; `entry` must be a valid kernel-code pointer.
    pub unsafe fn spawn(
        stack: &'a mut [u8],
        exc_stack: &'a mut [u64],
        ttbr0: u64,
        entry: extern "C" fn(),
    ) -> Self {
        let base = stack.as_mut_ptr() as u64;
        let top = (base + stack.len() as u64) & !0xF;

        // switch_to pushes six stp pairs (x19..x30) from sp downwards, so the
        // captured saved_sp is the frame's BOTTOM and the resume order is
        // x29/x30 first (at saved_sp+0/+8). Seed x30=entry at top-88
        // (= saved_sp+8); the rest of the 96-byte frame is .bss zeroes.
        unsafe {
            ((top - 88) as *mut u64).write_volatile(entry as usize as u64);
            ((top - 96) as *mut u64).write_volatile(0);
        }

        let exc_base = exc_stack.as_mut_ptr() as u64;
        Self {
            stack,
            context: Context {
                saved_sp: top - 96,
                // The stub writes [sp, #0..264] from this top (256 bytes of
                // saved regs + SPSR/ELR at #256/#264): leave a full 288 bytes
                // of headroom inside the array. len() is ELEMENTS (u64); the
                // top must be computed in bytes (len * 8).
                exc_stack_top: exc_base + exc_stack.len() as u64 * 8 - 288,
                ttbr0,
            },
        }
    }
}

/// Saves the current thread's state into `from` and resumes `to`.
///
/// # Safety
/// Both threads' stacks must be exclusively owned and valid; the caller must
/// not touch either stack except through the Thread API. Code across the
/// switch must only touch kernel-half mappings or mappings valid in `to`'s
/// address space.
#[inline(never)]
pub unsafe fn switch_to(from: &mut Context, to: &mut Context) {
    // SAFETY: x0/x1 point at valid Contexts; the asm swaps the callee-saved
    // set and the stack pointer symmetrically, retargets TPIDR_EL1 so the
    // vector-table stubs use the destination thread's exception stack, and
    // swaps TTBR0 with a full EL1 TLB flush (vmalle1is) so the resumed thread
    // sees only its own user mappings (the kernel half is TTBR1, shared by
    // hardware). The flush makes stale user translations impossible without
    // ASIDs; NBL-23 replaces it with per-space ASIDs.
    asm!(
        "stp x19, x20, [sp, #-16]!",
        "stp x21, x22, [sp, #-16]!",
        "stp x23, x24, [sp, #-16]!",
        "stp x25, x26, [sp, #-16]!",
        "stp x27, x28, [sp, #-16]!",
        "stp x29, x30, [sp, #-16]!",
        "mov x16, sp",
        "str x16, [x0]", // from->saved_sp
        "mrs x17, ttbr0_el1",
        "and x17, x17, #0x0000fffffffff000",
        "str x17, [x0, #16]", // from->ttbr0
        "ldr x17, [x1, #8]", // to->exc_stack_top
        "msr tpidr_el1, x17",
        "ldr x17, [x1, #16]", // to->ttbr0
        "msr ttbr0_el1, x17",
        "dsb ish",
        "tlbi vmalle1is",
        "dsb ish",
        "isb",
        "ldr x16, [x1]", // to->saved_sp
        "mov sp, x16",
        "ldp x29, x30, [sp], #16",
        "ldp x27, x28, [sp], #16",
        "ldp x25, x26, [sp], #16",
        "ldp x23, x24, [sp], #16",
        "ldp x21, x22, [sp], #16",
        "ldp x19, x20, [sp], #16",
        "ret",
        in("x0") from as *mut Context,
        in("x1") to as *mut Context,
        out("x16") _,
        out("x17") _,
        options(nostack),
    );
}

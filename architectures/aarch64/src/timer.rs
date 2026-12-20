//! Generic timer EL1 + GICv2 routing (NBL-28): the virtual EL1 timer fires
//! PPI 11 (INTID 27) at ~100 Hz, the GIC delivers it to the kernel's IRQ
//! vector, and a registered preemption hook (same contract as x86_64
//! NBL-25) runs after the EOI. The hook may context-switch: the interrupted
//! thread's handler frame stays frozen on its private exception stack until
//! it is resumed.
//!
//! The GIC is device MMIO at QEMU virt's fixed addresses; the HHDM covers
//! RAM only (NBL-17 lesson), so `init` maps the window through TTBR1 first.
//! CNTP_TVAL/CNTV_TVAL are one-shot down-counters: the dispatch re-arms the
//! timer on every tick (the PIT is periodic in hardware; this is not).

use crate::console;
use core::arch::asm;
use core::sync::atomic::{AtomicU64, Ordering};

/// MMIO window mapped over the GIC: GICD at +0x0000, GICC at +0x10000
/// (QEMU virt defaults to GICv2 at 0x08000000/0x08010000).
const GIC_VA: u64 = 0xFFFF_FFFF_9400_0000;
const GICD_CTLR: u64 = GIC_VA;
const GICD_IGROUPR: u64 = GIC_VA + 0x80;
const GICD_ISENABLER: u64 = GIC_VA + 0x100;
const GICD_IPRIORITYR: u64 = GIC_VA + 0x400;
const GICC_CTLR: u64 = GIC_VA + 0x1_0000;
const GICC_PMR: u64 = GIC_VA + 0x1_0004;
const GICC_IAR: u64 = GIC_VA + 0x1_000C;
const GICC_EOIR: u64 = GIC_VA + 0x1_0010;

/// Virtual EL1 timer PPI (INTID 27): no EL2 CNTHCTL gating â€” the timer
/// Linux uses on every platform.
const TIMER_INTID: u32 = 27;

/// Tick counter. Atomic, NOT a lock: the IRQ handler increments it and a
/// handler spinning on a lock retained by the interrupted thread would
/// deadlock the kernel (x86_64 NBL-25 fix, same rule here).
static TICKS: AtomicU64 = AtomicU64::new(0);

static mut TIMER_HOOK: Option<extern "C" fn()> = None;

/// Registers the preemption hook. Call once during init.
///
/// # Safety
/// The hook runs in IRQ context; it must not block or take locks.
pub unsafe fn set_hook(hook: extern "C" fn()) {
    core::ptr::addr_of_mut!(TIMER_HOOK).write_volatile(Some(hook));
}

/// Removes the preemption hook (back to tick-only mode).
pub fn clear_hook() {
    // SAFETY: unregistering only clears the slot; no preconditions.
    unsafe {
        core::ptr::addr_of_mut!(TIMER_HOOK).write_volatile(None);
    }
}

/// Current tick count.
pub fn ticks() -> u64 {
    TICKS.load(Ordering::Relaxed)
}

fn rd32(addr: u64) -> u32 {
    // SAFETY: the GIC window is mapped by init over device MMIO.
    unsafe { (addr as *const u32).read_volatile() }
}

fn wr32(addr: u64, v: u32) {
    // SAFETY: the GIC window is mapped by init over device MMIO.
    unsafe { (addr as *mut u32).write_volatile(v) }
}

fn read_cntfrq() -> u64 {
    let v: u64;
    // SAFETY: system register read, no side effects.
    unsafe { asm!("mrs {}, cntfrq_el0", out(reg) v, options(nostack)) };
    v
}

/// IRQ dispatch from the vector table: read INTID, EOI, re-arm, count the
/// tick, run the registered hook.
pub fn irq_dispatch() {
    let iar = rd32(GICC_IAR);
    let intid = iar & 0x3FF;
    // EOI first, then the hook â€” same ordering as the x86_64 PIT handler.
    wr32(GICC_EOIR, iar);
    if intid == TIMER_INTID {
        TICKS.fetch_add(1, Ordering::Relaxed);
        // Re-arm: the down-counter is one-shot.
        let freq = read_cntfrq();
        // SAFETY: timer register write, EL1-accessible.
        unsafe { asm!("msr cntv_tval_el0, {}", in(reg) freq / 100, options(nostack)) };
        // SAFETY: single-core; the hook was registered once during init and
        // runs with preemption logically disabled (inside the IRQ).
        let hook = unsafe { core::ptr::addr_of!(TIMER_HOOK).read_volatile() };
        if let Some(h) = hook {
            h();
        }
    }
}

/// Maps the GIC window, wires the timer PPI and starts the timer at ~100 Hz.
pub fn init(hhdm: u64) {
    if crate::paging::map_kernel_block(hhdm, GIC_VA, 0x0800_0000).is_err() {
        console::log("[timer] FAIL: GIC mapping (empty L2 slot expected)\n");
        return;
    }
    // Group0 everywhere (IGROUPR=0 is the reset default): on this GIC the
    // timer then signals FIQ to EL1-NS, so the FIQ vector is wired to the
    // same dispatcher and PSTATE.F is unmasked alongside I. Without security
    // extensions IGROUPR is RAZ/WI and the timer arrives as plain IRQ.
    wr32(GICD_IGROUPR, 0);
    wr32(GICD_CTLR, 1);
    wr32(GICC_CTLR, 1);
    wr32(GICC_PMR, 0xFF);
    // Timer PPI: highest priority (0), enabled on its INTID. IPRIORITYR is
    // byte-per-INTID, so the aligned word covers INTIDs 24..27.
    wr32(GICD_IPRIORITYR + (TIMER_INTID / 4) as u64 * 4, 0x0000_0000);
    wr32(
        GICD_ISENABLER + (TIMER_INTID / 32) as u64 * 4,
        1 << (TIMER_INTID % 32),
    );
    // Virtual EL1 timer: ~100 Hz from the system counter frequency.
    let freq = read_cntfrq();
    let tval = freq / 100;
    // SAFETY: timer registers are EL1-writable; enabling the virtual timer
    // is the documented way to get periodic PPI 27.
    unsafe {
        asm!("msr cntv_tval_el0, {}", in(reg) tval, options(nostack));
        asm!("msr cntv_ctl_el0, {}", in(reg) 1u64, options(nostack));
        // Unmask IRQs at EL1 (PSTATE.I): Limine enters with DAIF.I set.
        asm!("msr daifclr, #6", options(nostack));
    }
    console::log("[timer] GIC wired, CNTFRQ=");
    let mut buf = [0u8; 32];
    console::log(crate::paging::fmt_hex(freq, &mut buf));
    console::log(" Hz, tval=");
    let mut buf2 = [0u8; 32];
    console::log(crate::paging::fmt_hex(tval, &mut buf2));
    console::log("\n");
}

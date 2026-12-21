//! Generic timer EL1 + GICv3 routing (NBL-28): the virtual EL1 timer fires
//! PPI 11 (INTID 27) at ~100 Hz, the GICv3 delivers it to the kernel's IRQ
//! vector, and a registered preemption hook (same contract as x86_64
//! NBL-25) runs after the EOI. The hook may context-switch: the interrupted
//! thread's handler frame stays frozen on its private exception stack until
//! it is resumed.
//!
//! GICv3 for an NS-EL1 kernel without LPIs:
//! - distributor (GICD) enables Group1;
//! - the CPU0 redistributor (GICR, 64 KiB RD + 64 KiB SGI base) wakes, and
//!   its SGI frame enables/groups/prioritizes INTID 27;
//! - the CPU interface is pure system registers (ICC_SRE/PMR/IGRPEN1) and
//!   the ack/eoi go through ICC_IAR1/EOIR1 — no IAR group maze (the GICv2
//!   migration attempt failed exactly there: Group1 acked through GICC_IAR
//!   returns 1022 unless ACK_CTL, which is S-only from EL1-NS).
//!
//! Both the GICD and the redistributor live in one 2 MiB window on QEMU
//! virt (GICD 0x08000000, GICR 0x080A0000); the HHDM covers RAM only
//! (NBL-17 lesson), so `init` maps the window through TTBR1 first. The
//! harness boots the machine with `gic-version=3` (mkiso).

use crate::console;
use core::arch::asm;
use core::sync::atomic::{AtomicU64, Ordering};

/// MMIO window mapped over the GIC: GICD at +0x0000, GICR (CPU0) at
/// +0xA0000 — one 2 MiB block covers both (QEMU virt, gic-version=3).
const GIC_VA: u64 = 0xFFFF_FFFF_9400_0000;
const GICD_CTLR: u64 = GIC_VA;
const GICR_RD_BASE: u64 = GIC_VA + 0xA_0000; // redistributor CPU0 (RD)
const GICR_RD_WAKER: u64 = GICR_RD_BASE + 0x14;
const GICR_SGI_BASE: u64 = GICR_RD_BASE + 0x1_0000;
const GICR_SGI_IGROUPR0: u64 = GICR_SGI_BASE + 0x80;
const GICR_SGI_ISENABLER0: u64 = GICR_SGI_BASE + 0x100;
const GICR_SGI_IPRIORITYR: u64 = GICR_SGI_BASE + 0x400;

/// Virtual EL1 timer PPI (INTID 27): no EL2 CNTHCTL gating — the timer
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

/// IRQ dispatch from the vector table: ack, EOI, re-arm, count the tick,
/// run the registered hook.
pub fn irq_dispatch() {
    let iar: u64;
    // SAFETY: system register read — acknowledges the active Group1 IRQ.
    unsafe { asm!("mrs {}, icc_iar1_el1", out(reg) iar, options(nostack)) };
    let intid = iar & 0x3FF;
    // EOI first, then the hook — same ordering as the x86_64 PIT handler.
    // SAFETY: system register write, EL1-accessible.
    unsafe { asm!("msr icc_eoir1_el1, {}", in(reg) iar, options(nostack)) };
    if intid == TIMER_INTID as u64 {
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

/// Maps the GIC window, wakes the redistributor, wires the timer PPI and
/// starts the timer at ~100 Hz.
pub fn init(hhdm: u64) {
    console::log("[timer] init: mapping GIC\n");
    if crate::paging::map_kernel_block(hhdm, GIC_VA, 0x0800_0000).is_err() {
        console::log("[timer] FAIL: GIC mapping (empty L2 slot expected)\n");
        return;
    }
    console::log("[timer] init: GIC mapped, enabling\n");
    // Distributor: enable Group1 (bit1; bit0 RAZ/WI with DS=1).
    wr32(GICD_CTLR, 0x2);
    console::log("[timer] init: dist enabled\n");
    // Redistributor: wake the CPU interface if it reports asleep. GICR_WAKER
    // bit1 = ProcessorSleep (RW), bit2 = ChildrenAsleep (RO); the UEFI leaves
    // ProcessorSleep=1, and the redistributor then hides its SGI frame.
    let waker = rd32(GICR_RD_WAKER);
    console::log("[timer] init: waker read\n");
    if waker & 0x2 != 0 {
        wr32(GICR_RD_WAKER, waker & !0x2);
        while rd32(GICR_RD_WAKER) & 0x4 != 0 {
            core::hint::spin_loop();
        }
    }
    console::log("[timer] init: rd awake\n");
    // SGI/PPI frame: INTID 27 in Group1, priority 0, enabled. IPRIORITYR is
    // byte-per-INTID, so the aligned word covers INTIDs 24..27.
    wr32(GICR_SGI_IGROUPR0, 1 << TIMER_INTID);
    wr32(GICR_SGI_IPRIORITYR + (TIMER_INTID / 4) as u64 * 4, 0x0000_0000);
    wr32(GICR_SGI_ISENABLER0, 1 << TIMER_INTID);
    console::log("[timer] init: sgi frame wired\n");
    // CPU interface over system registers: SRE first, then priority mask
    // and Group1 enable.
    // SAFETY: ICC_* are EL1-accessible GICv3 system registers.
    unsafe {
        asm!("msr icc_sre_el1, {}", in(reg) 1u64, options(nostack));
    }
    console::log("[timer] init: sre written\n");
    // SAFETY: ICC_* are EL1-accessible GICv3 system registers.
    unsafe {
        asm!("msr icc_pmr_el1, {}", in(reg) 0xFFu64, options(nostack));
        asm!("msr icc_igrpen1_el1, {}", in(reg) 1u64, options(nostack));
    }
    console::log("[timer] init: cpu iface enabled\n");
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
    // DIAG: SRE must stick (if the interface stays MMIO-only, no delivery).
    let sre: u64;
    // SAFETY: system register read, no side effects.
    unsafe { asm!("mrs {}, icc_sre_el1", out(reg) sre, options(nostack)) };
    console::log("[timer] GICv3 wired, CNTFRQ=");
    let mut buf = [0u8; 32];
    console::log(crate::paging::fmt_hex(freq, &mut buf));
    console::log(" Hz, tval=");
    let mut buf2 = [0u8; 32];
    console::log(crate::paging::fmt_hex(tval, &mut buf2));
    console::log(" sre=");
    let mut buf3 = [0u8; 32];
    console::log(crate::paging::fmt_hex(sre, &mut buf3));
    console::log("\n");
}

//! Local APIC (NBL-31): discovery, enable, and the LAPIC timer as the tick
//! source — replacing the legacy 8259 PIC + PIT combo (which stays only as
//! the one-time calibration clock).
//!
//! The LAPIC MMIO window is a fixed 4 KiB device page (base from
//! IA32_APIC_BASE, default 0xFEE00000), mapped with NO_CACHE|NO_EXECUTE.
//! All register access is 32-bit volatile; offsets:
//!   0x0B0 EOI, 0x0F0 SPIV, 0x320 LVT timer, 0x380 initial count,
//!   0x390 current count, 0x3E0 divide configuration.

use crate::paging;
use crate::serial;
use core::arch::asm;
use hal::frame::PhysicalFrameAllocator;

const LAPIC_MMIO_VA: u64 = 0xFFFF_FFFF_9100_0000; // kernel-half window
const IA32_APIC_BASE: u32 = 0x1B;
const LAPIC_DEFAULT_PHYS: u64 = 0xFEE0_0000;

const IO_APIC_MMIO_VA: u64 = 0xFFFF_FFFF_9200_0000;
const IO_APIC_PHYS: u64 = 0xFEC0_0000;
const IOREGSEL: u64 = 0x00;
const IOWIN: u64 = 0x10;

static mut IO_APIC_VA: u64 = 0;

// Register offsets from the LAPIC base.
const REG_EOI: u64 = 0x0B0;
const REG_SPIV: u64 = 0x0F0;
const REG_LVT_TIMER: u64 = 0x320;
const REG_ICR: u64 = 0x380; // initial count (down-counter)
const REG_CCR: u64 = 0x390; // current count
const REG_TDCR: u64 = 0x3E0; // divide configuration

const SPIV_ENABLE: u32 = 1 << 8;
const LVT_MASK: u32 = 1 << 16;
const LVT_PERIODIC: u32 = 1 << 17;
const TDCR_DIV16: u32 = 0x3;

static mut LAPIC_VA: u64 = 0;
static mut SOURCE_IS_LAPIC: bool = false;

/// Whether the tick IRQ now arrives through the LAPIC (vs the legacy PIC).
pub fn source_is_lapic() -> bool {
    // SAFETY: static mut, set once during init, read-only afterwards.
    unsafe { core::ptr::addr_of!(SOURCE_IS_LAPIC).read_volatile() }
}

fn rd32(offset: u64) -> u32 {
    // SAFETY: LAPIC_VA was mapped by init (4 KiB NO_CACHE window); offset is
    // a documented register below 0x400.
    unsafe {
        let p = (LAPIC_VA + offset) as *const u32;
        p.read_volatile()
    }
}

fn wr32(offset: u64, v: u32) {
    // SAFETY: see rd32.
    unsafe {
        let p = (LAPIC_VA + offset) as *mut u32;
        p.write_volatile(v);
    }
}

/// EOI for the interrupt currently in service — required after every LAPIC
/// vector.
pub fn eoi() {
    wr32(REG_EOI, 0);
}

/// Maps the IO-APIC window (fixed MMIO at 0xFEC00000) alongside the LAPIC.
pub fn io_apic_map(hhdm: u64, alloc: &mut dyn PhysicalFrameAllocator) -> bool {
    if let Err(e) = paging::map_kernel_mmio(hhdm, IO_APIC_MMIO_VA, IO_APIC_PHYS, alloc) {
        let mut port = serial::serial();
        let _ = core::fmt::Write::write_fmt(
            &mut port,
            core::format_args!("[apic] FAIL: IO-APIC map: {e:?}\n"),
        );
        return false;
    }
    // SAFETY: static mut, set once during boot init.
    unsafe {
        core::ptr::addr_of_mut!(IO_APIC_VA).write_volatile(IO_APIC_MMIO_VA);
    }
    true
}

/// Routes a legacy GSI to a vector through the IO-APIC: fixed delivery, edge
/// trigger, unmasked, destination = physical APIC ID 0 (single core).
pub fn io_apic_route(gsi: u8, vector: u8) {
    // SAFETY: the window was mapped by io_apic_map; register writes follow
    // the IOREGSEL/IOWIN indexed access protocol.
    unsafe {
        let va = core::ptr::addr_of!(IO_APIC_VA).read_volatile();
        let sel = (va + IOREGSEL) as *mut u32;
        let win = (va + IOWIN) as *mut u32;
        let lo = 0x10 + 2 * gsi as u64;
        sel.write_volatile(lo as u32);
        win.write_volatile(vector as u32); // fixed delivery, edge, unmasked
        sel.write_volatile((lo + 1) as u32);
        win.write_volatile(0); // physical destination: APIC ID 0
    }
}

/// Detects the LAPIC (CPUID leaf 1 EDX bit 9), maps its MMIO window and
/// enables it via SPIV with a spurious vector of 0xFF. Returns false (with a
/// log) if the LAPIC is absent — the caller then keeps the PIT path.
pub fn init(hhdm: u64, alloc: &mut dyn PhysicalFrameAllocator) -> bool {
    // CPUID leaf 1: EDX bit 9 = APIC present.
    let edx: u32;
    // SAFETY: cpuid with leaf 1 in EAX; rbx is saved/restored manually
    // (callee-saved) and no memory access happens.
    unsafe {
        asm!(
            "push rbx",
            "mov eax, 1",
            "cpuid",
            "pop rbx",
            out("eax") _,
            lateout("edx") edx,
            out("ecx") _,
            options(nostack)
        );
    }
    if edx & (1 << 9) == 0 {
        serial::log("[apic] CPUID reports no local APIC — staying on PIC/PIT");
        return false;
    }

    // Base from IA32_APIC_BASE (bits 35:12); default 0xFEE00000.
    let base_lo: u32;
    let base_hi: u32;
    // SAFETY: MSR read, no side effects.
    unsafe {
        asm!(
            "rdmsr",
            in("ecx") IA32_APIC_BASE,
            out("eax") base_lo,
            out("edx") base_hi,
            options(nostack)
        );
    }
    let base = (((base_hi as u64) << 32) | base_lo as u64) & 0x0000_FFFF_FFFF_F000;
    let base = if base == 0 { LAPIC_DEFAULT_PHYS } else { base };

    if let Err(e) = paging::map_kernel_mmio(hhdm, LAPIC_MMIO_VA, base, alloc) {
        let mut port = serial::serial();
        let _ = core::fmt::Write::write_fmt(
            &mut port,
            core::format_args!("[apic] FAIL: MMIO map: {e:?}"),
        );
        return false;
    }
    // SAFETY: static mut, single-core boot, set exactly once here.
    unsafe {
        core::ptr::addr_of_mut!(LAPIC_VA).write_volatile(LAPIC_MMIO_VA);
    }

    // Version sanity: bits 7:0 = version (should be >= 0x10 on QEMU).
    let ver = rd32(0x030) & 0xFF;

    // Enable: SPIV = spurious vector 0xFF | enable bit. LVT timer stays
    // masked until the calibration completes.
    wr32(REG_SPIV, 0xFF | SPIV_ENABLE);

    // IO-APIC window: legacy GSIs (keyboard IRQ1, ...) route through it now
    // that the LAPIC is enabled (LINT0 masked blocks direct PIC delivery).
    io_apic_map(hhdm, alloc);

    let mut port = serial::serial();
    let _ = core::fmt::Write::write_fmt(
        &mut port,
        core::format_args!(
            "[apic] LAPIC at {base:#x} (va {LAPIC_MMIO_VA:#x}) version {ver:#x}, enabled\n"
        ),
    );
    true
}

/// Starts the LAPIC counter (divide 16, initial count max, LVT masked) so a
/// PIT-driven window can measure its rate.
pub fn timer_calibrate_start() {
    wr32(REG_TDCR, TDCR_DIV16);
    wr32(REG_LVT_TIMER, TIMER_VECTOR_LAPIC | LVT_MASK); // masked: count only
    wr32(REG_ICR, 0xFFFF_FFFF);
}

/// Reads the elapsed LAPIC ticks (ICR - current) and stores the initial
/// count for a 100 Hz periodic timer given `pit_ticks` PIT ticks as window.
pub fn timer_calibrate_finish(pit_ticks: u64) -> u32 {
    let ccr = rd32(REG_CCR) as u64;
    let started = 0xFFFF_FFFFu64;
    let elapsed = started - ccr;
    // The window spanned `pit_ticks` PIT ticks (~10 ms each); the ICR for a
    // 100 Hz LAPIC timer is the elapsed counter delta divided by the tick
    // count.
    (elapsed / pit_ticks).max(1) as u32
}

/// Switches the tick source to the LAPIC timer: unmasks the LVT timer in
/// periodic mode with the calibrated initial count.
pub fn timer_start(icr: u32) {
    wr32(REG_ICR, icr);
    wr32(REG_LVT_TIMER, TIMER_VECTOR_LAPIC | LVT_PERIODIC);
    // SAFETY: static mut, set once after a green calibration.
    unsafe {
        core::ptr::addr_of_mut!(SOURCE_IS_LAPIC).write_volatile(true);
    }
}

/// The vector the LAPIC timer uses — same 32 as the remapped IRQ0, so the
/// IDT entry keeps working.
const TIMER_VECTOR_LAPIC: u32 = crate::timer::TIMER_VECTOR as u32;

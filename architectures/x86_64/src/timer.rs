//! PIT timer with IRQ0 (NBL-15): the 8259 PIC is remapped to vectors 32-47,
//! every line except the cascade is masked, and channel 0 runs at ~100 Hz.
//! `wait_ticks` busy-waits with the vCPU yielding — no sleeps in tests.

use crate::serial;
use core::sync::atomic::{AtomicU64, Ordering};
use hal::frame::PhysicalFrameAllocator;
use x86_64::instructions::port::Port;

const PIC1_CMD: u16 = 0x20;
const PIC1_DATA: u16 = 0x21;
const PIC2_CMD: u16 = 0xA0;
const PIC2_DATA: u16 = 0xA1;
const PIC_EOI: u8 = 0x20;

const PIT_CH0_DATA: u16 = 0x40;
const PIT_CMD: u16 = 0x43;
/// 1193182 Hz / 11932 ≈ 100 Hz.
const PIT_DIVISOR: u16 = 11932;
/// Vector for IRQ0 after remapping (0x20 + 0).
pub const TIMER_VECTOR: usize = 32;

/// Tick counter. Atomic, NOT a spinlock Mutex: the IRQ0 handler increments
/// it, and a handler spinning on a lock retained by the interrupted thread
/// (e.g. a thread inside `ticks()`) would deadlock the kernel — atomics
/// cannot be held, so the handler can never block on it.
static TICKS: AtomicU64 = AtomicU64::new(0);

/// Preemption hook: called from the timer handler after the EOI. The kernel
/// registers its scheduler here (NBL-25). The hook may perform a context
/// switch — the interrupted thread's handler frame stays on its stack and is
/// restored when the scheduler returns to it.
static mut TIMER_HOOK: Option<extern "C" fn()> = None;

/// Registers the preemption hook. Call once during kernel init.
///
/// # Safety
/// The hook runs in interrupt context with preemption logically disabled;
/// it must not block.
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

/// Extern "x86-interrupt" handler registered by `interrupts::init` —
/// not public; the IDT wiring lives beside the IDT.
pub(super) fn timer_handler() {
    // SAFETY: single-core hook read (registered once during init, runs with
    // preemption disabled). The EOI goes to the ACTIVE source: the LAPIC
    // timer (NBL-31) once calibrated, the legacy PIC during calibration.
    unsafe {
        if super::apic::source_is_lapic() {
            super::apic::eoi();
        } else {
            let mut eoi = Port::new(PIC1_CMD);
            eoi.write(PIC_EOI);
        }
        TICKS.fetch_add(1, Ordering::Relaxed);
        let hook = core::ptr::addr_of!(TIMER_HOOK).read_volatile();
        if let Some(h) = hook {
            h();
        }
    }
}

/// Remaps the PIC to vectors 32-47 and masks everything except the cascade.
/// # Safety
/// Must run with interrupts disabled and the IDT covering vectors 32-47.
unsafe fn remap_pic() {
    let mut pic1_cmd: Port<u8> = Port::new(PIC1_CMD);
    let mut pic1_data: Port<u8> = Port::new(PIC1_DATA);
    let mut pic2_cmd: Port<u8> = Port::new(PIC2_CMD);
    let mut pic2_data: Port<u8> = Port::new(PIC2_DATA);

    // ICW1: init + ICW4.
    pic1_cmd.write(0x11);
    pic2_cmd.write(0x11);
    // ICW2: vector offsets (master → 0x20, slave → 0x28).
    pic1_data.write(0x20);
    pic2_data.write(0x28);
    // ICW3: cascade wiring.
    pic1_data.write(0x04);
    pic2_data.write(0x02);
    // ICW4: 8086 mode.
    pic1_data.write(0x01);
    pic2_data.write(0x01);
    // OCW1: mask all lines except the cascade (IRQ2) for now.
    pic1_data.write(!(1 << 2));
    pic2_data.write(0xFF);
}

fn write_mask(pic_data: u16, irq: u8, masked: bool) {
    // SAFETY: OCW1 mask register access on the given PIC.
    unsafe {
        let mut port: Port<u8> = Port::new(pic_data);
        let mut mask = port.read();
        if masked {
            mask |= 1 << irq;
        } else {
            mask &= !(1 << irq);
        }
        port.write(mask);
    }
}

/// Latches and reads the PIT channel 0 down-counter (16-bit).
fn pit_read_count() -> u16 {
    // SAFETY: latch command + 2-byte readback on channel 0.
    unsafe {
        let mut cmd: Port<u8> = Port::new(PIT_CMD);
        let mut ch0: Port<u8> = Port::new(PIT_CH0_DATA);
        cmd.write(0x00); // latch channel 0
        let lo = ch0.read();
        let hi = ch0.read();
        u16::from_le_bytes([lo, hi])
    }
}

/// Configures the tick source (NBL-31): the LAPIC timer, calibrated by
/// polling the PIT down-counter (16 wraps = ~160 ms, IRQs disabled the whole
/// time — the LAPIC, once enabled, blocks PIC delivery because LINT0 stays
/// masked). If the LAPIC is unavailable the legacy PIT path stays.
pub fn init(hhdm: u64, alloc: &mut dyn PhysicalFrameAllocator) {
    // SAFETY: single-threaded boot, IDT loaded (vector 32 registered),
    // interrupts still disabled (IRQs only enabled AFTER the source switch).
    unsafe {
        let lapic = crate::apic::init(hhdm, alloc);
        remap_pic();
        let mut cmd: Port<u8> = Port::new(PIT_CMD);
        let mut ch0: Port<u8> = Port::new(PIT_CH0_DATA);
        // Channel 0, lobyte/hibyte, mode 3 (square wave) at ~100 Hz: the
        // calibration clock (polled via pit_read_count, no IRQ involved).
        cmd.write(0x36);
        ch0.write((PIT_DIVISOR & 0xFF) as u8);
        ch0.write((PIT_DIVISOR >> 8) as u8);
        if lapic {
            // Calibrate: LAPIC counter vs 16 PIT wraps (~160 ms), polling
            // with IRQs disabled.
            crate::apic::timer_calibrate_start();
            let mut wraps: u64 = 0;
            let mut last = pit_read_count();
            let mut spins: u64 = 0;
            while wraps < 16 {
                let c = pit_read_count();
                if c > last {
                    // down-counter wrapped: one ~10 ms window elapsed
                    wraps += 1;
                }
                last = c;
                spins += 1;
                if spins > 800_000_000 {
                    serial::log("[timer] FAIL: PIT wrap polling timed out");
                    crate::exit_qemu(crate::QemuExitCode::Failed);
                }
            }
            let icr = crate::apic::timer_calibrate_finish(wraps);
            // Source switch: mask the whole 8259 (master + slave) — the PIT
            // loses its delivery path — and unmask the LAPIC timer.
            write_mask(PIC1_DATA, 0, true);
            write_mask(PIC1_DATA, 2, true);
            let mut pic2_data: Port<u8> = Port::new(PIC2_DATA);
            pic2_data.write(0xFF);
            crate::apic::timer_start(icr);
            x86_64::instructions::interrupts::enable();
            let mut port = serial::serial();
            let _ = core::fmt::Write::write_fmt(
                &mut port,
                core::format_args!(
                    "[timer] LAPIC timer at ~100 Hz (icr={icr:#x}, source=lapic, PIC masked)\n"
                ),
            );
            return;
        }
        // Legacy fallback: PIT IRQ0 through the PIC.
        write_mask(PIC1_DATA, 0, false); // unmask IRQ0
        x86_64::instructions::interrupts::enable();
    }
    serial::log("[timer] PIT at ~100 Hz, IRQ0 enabled");
}

/// Current tick count.
pub fn ticks() -> u64 {
    TICKS.load(Ordering::Relaxed)
}

/// Busy-waits until at least `n` ticks have elapsed since now.
pub fn wait_ticks(n: u64) -> u64 {
    let target = ticks() + n;
    while ticks() < target {
        core::hint::spin_loop();
    }
    ticks()
}

/// NBL-37: HAL tick-source trait over the PIT/LAPIC tick counter.
pub struct TickHandle;

impl hal::time::TickSource for TickHandle {
    fn ticks(&self) -> u64 {
        ticks()
    }
}

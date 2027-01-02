//! PS/2 keyboard (NBL-36): ports 0x60/0x64 with IRQ1 routed through the
//! IO-APIC to vector 33. The scancode decode lives in `hal::input`
//! (host-tested); this module only touches registers and buffers events.
//!
//! Event buffer: lock-free SPSC ring — the write index is only advanced by
//! the IRQ1 handler (single core), the read index only by the kernel.

use hal::input::{Decoder, KeyEvent};
use x86_64::instructions::port::Port;

const PS2_STATUS: u16 = 0x64; // bit 0: output buffer full
const PS2_DATA: u16 = 0x60;
const KBD_VECTOR: u8 = 33; // IRQ1 routed by the IO-APIC

const EVENTS_LEN: usize = 64;

static mut DECODER: Decoder = Decoder::new();
static mut EVENTS: [Option<KeyEvent>; EVENTS_LEN] = [None; EVENTS_LEN];
static mut WRITE_IDX: usize = 0; // IRQ1 only
static mut READ_IDX: usize = 0; // kernel only

/// Initializes the PS/2 controller (enables port 1 with IRQ delivery) and
/// routes IRQ1 (GSI 1) to vector 33 through the IO-APIC.
pub fn init() {
    // SAFETY: controller command/data ports; single-core boot, IRQs masked.
    unsafe {
        let mut cmd: Port<u8> = Port::new(0x64);
        // Enable the first PS/2 port.
        cmd.write(0xAE);
        // Controller config: IRQ1 delivery on (bit 0), port 1 clock on
        // (bit 4 clear).
        cmd.write(0x20);
        let mut data: Port<u8> = Port::new(0x60);
        let mut cfg = data.read();
        cfg |= 0x01;
        cfg &= !0x10;
        cmd.write(0x60);
        data.write(cfg);
        // Flush any stale output byte.
        let mut status: Port<u8> = Port::new(PS2_STATUS);
        while status.read() & 1 != 0 {
            data.read();
        }
    }
    crate::apic::io_apic_route(1, KBD_VECTOR);
}

/// IRQ1 handler (vector 33): read the scancode and decode it.
pub(super) fn irq_handler() {
    // SAFETY: status/data port reads; single core, IRQ context (no IRQ
    // nesting: the IDT gate masks IF).
    unsafe {
        let mut status: Port<u8> = Port::new(PS2_STATUS);
        if status.read() & 1 != 0 {
            let mut data: Port<u8> = Port::new(PS2_DATA);
            let b = data.read();
            // NBL-71: bounded trace of the first REAL IRQ bytes (the
            // delivery path was only ever smoke-tested synthetically).
            if IRQ_LOGS < 3 {
                IRQ_LOGS += 1;
                crate::serial::log("[kbd-irq] real byte");
            }
            handle_byte(b);
        }
        crate::apic::eoi(); // the IRQ arrived through the LAPIC
    }
}

static mut IRQ_LOGS: u32 = 0;

/// Decodes one raw byte and buffers the event, if any. Also used by the
/// smoke with synthetic scancodes.
fn handle_byte(byte: u8) {
    // SAFETY: static mut; the decoder runs only here (IRQ context, IF
    // masked) or in the smoke with IRQs masked around it.
    unsafe {
        let dec = core::ptr::addr_of_mut!(DECODER);
        if let Some(ev) = (*dec).feed(byte) {
            let w = core::ptr::addr_of_mut!(WRITE_IDX).read_volatile();
            (*core::ptr::addr_of_mut!(EVENTS).cast::<[Option<KeyEvent>; EVENTS_LEN]>())
                [w % EVENTS_LEN] = Some(ev);
            core::ptr::addr_of_mut!(WRITE_IDX).write_volatile((w + 1) % EVENTS_LEN);
        }
    }
}

/// Smoke helper: feeds synthetic raw bytes through the same decode path as
/// the IRQ handler. IRQs must be masked by the caller (the decoder state is
/// shared with IRQ1). Returns the number of buffered events.
pub fn feed_synthetic(bytes: &[u8]) -> usize {
    let before = event_count();
    for b in bytes {
        handle_byte(*b);
    }
    event_count() - before
}

fn event_count() -> usize {
    // SAFETY: static mut, read-only snapshot.
    unsafe {
        let w = core::ptr::addr_of_mut!(WRITE_IDX).read_volatile();
        let r = core::ptr::addr_of_mut!(READ_IDX).read_volatile();
        (w + EVENTS_LEN - r) % EVENTS_LEN
    }
}

/// Pops the next decoded event, if any.
pub fn read_event() -> Option<KeyEvent> {
    // SAFETY: SPSC ring — READ_IDX is only advanced here.
    unsafe {
        let w = core::ptr::addr_of_mut!(WRITE_IDX).read_volatile();
        let r = core::ptr::addr_of_mut!(READ_IDX).read_volatile();
        if r == w {
            return None;
        }
        let ev = (*core::ptr::addr_of_mut!(EVENTS).cast::<[Option<KeyEvent>; EVENTS_LEN]>())
            [r % EVENTS_LEN]
            .take();
        core::ptr::addr_of_mut!(READ_IDX).write_volatile((r + 1) % EVENTS_LEN);
        ev
    }
}

/// NBL-37: HAL event-source trait over the keyboard ring.
pub struct KeyboardHandle;

impl hal::input::KeyEventSource for KeyboardHandle {
    fn read_event(&mut self) -> Option<KeyEvent> {
        read_event()
    }
}

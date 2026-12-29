//! PS/2 mouse (NBL-62): the 8042 AUX port, IRQ12 delivery, 3-byte packet
//! decoding (buttons + signed dx/dy) and the desktop cursor position.
//!
//! The same decode path serves the IRQ12 handler and the smoke's synthetic
//! packets (mirroring keyboard.rs's feed_synthetic pattern).

use crate::serial;
use core::fmt::Write;
use x86_64::instructions::port::Port;

const MOUSE_VECTOR: u8 = 44; // IRQ12 routed by the IO-APIC
const PS2_DATA: u16 = 0x60;
const PS2_STATUS: u16 = 0x64;
const PS2_COMMAND: u16 = 0x64;

const SCREEN_W: i64 = 1280;
const SCREEN_H: i64 = 800;
/// Cursor square size (the caller draws it).
pub const CURSOR_SIZE: u32 = 4;

/// Desktop cursor position (top-left of the cursor square).
static mut CURSOR: (i64, i64) = (640, 400);
/// Packet assembly state: IRQ12 delivers the 3 bytes one at a time.
static mut PKT: [u8; 3] = [0; 3];
static mut PKT_IDX: usize = 0;
/// Button bits from the last packet: bit0 left, bit1 right, bit2 middle.
static mut BUTTONS: u8 = 0;

fn out(port: u16, v: u8) {
    // SAFETY: port write to the 8042 controller/data registers.
    unsafe { Port::new(port).write(v) }
}

fn inb(port: u16) -> u8 {
    // SAFETY: port read from the 8042 status/data registers.
    unsafe { Port::new(port).read() }
}

fn wait_write() {
    for _ in 0..100_000 {
        if inb(PS2_STATUS) & 0x02 == 0 {
            return;
        }
    }
}

fn wait_read() {
    for _ in 0..100_000 {
        if inb(PS2_STATUS) & 0x01 == 1 {
            return;
        }
    }
}

fn aux_write(v: u8) {
    wait_write();
    out(PS2_COMMAND, 0xD4); // next byte goes to the AUX (mouse) port
    wait_write();
    out(PS2_DATA, v);
}

fn aux_read() -> u8 {
    wait_read();
    inb(PS2_DATA)
}

/// Enables the 8042 AUX mouse: aux port, IRQ12 in the controller config,
/// default settings (0xF6) and data reporting (0xF4). Best-effort: every
/// step is bounded-waited and the init logs its completion.
pub fn init() {
    wait_write();
    out(PS2_COMMAND, 0xA8); // enable the auxiliary port
    wait_write();
    out(PS2_COMMAND, 0x20); // read the controller command byte
    wait_read();
    let cfg = inb(PS2_DATA) | 0b0000_0011; // enable both IRQ1 and IRQ12
    wait_write();
    out(PS2_COMMAND, 0x60); // write the controller command byte back
    wait_write();
    out(PS2_DATA, cfg);
    aux_write(0xF6); // defaults
    let _ = aux_read(); // ack
    aux_write(0xF4); // enable data reporting
    let _ = aux_read(); // ack
    crate::apic::io_apic_route(12, MOUSE_VECTOR);
    let mut port = serial();
    let _ = writeln!(
        port,
        "[mouse] ps/2 init: aux on, reporting on, IRQ12 -> v{MOUSE_VECTOR}"
    );
}

/// Applies one decoded packet: buttons + saturating cursor movement.
fn apply(b0: u8, dx: i64, dy: i64) {
    // SAFETY: statics, single-core; the IRQ handler runs with IF=0 and the
    // synthetic path runs before userspace exists (no nesting).
    unsafe {
        let (cx, cy) = *core::ptr::addr_of!(CURSOR);
        let nx = (cx + dx).clamp(0, SCREEN_W - CURSOR_SIZE as i64);
        let ny = (cy + dy).clamp(0, SCREEN_H - CURSOR_SIZE as i64);
        *core::ptr::addr_of_mut!(CURSOR) = (nx, ny);
        *core::ptr::addr_of_mut!(BUTTONS) = b0 & 0b111;
    }
}

/// Decodes one byte of a 3-byte PS/2 packet; every third byte applies it.
/// Byte 0: bits 0-2 buttons, bit 3 always set (resync), bits 4-5 dx/dy sign.
/// Bytes 1-2: X/Y deltas (sign-extended from byte 0).
pub fn handle_byte(b: u8) {
    // SAFETY: statics, single-core (IF=0 in the IRQ context).
    unsafe {
        let i = *core::ptr::addr_of!(PKT_IDX);
        if i == 0 && b & 0x08 == 0 {
            return; // resync: packet byte 0 must have bit 3 set
        }
        PKT[i] = b;
        if i == 2 {
            *core::ptr::addr_of_mut!(PKT_IDX) = 0;
            let b0 = PKT[0];
            let dx = (PKT[1] as i64) - if b0 & 0x10 != 0 { 256 } else { 0 };
            let dy = (PKT[2] as i64) - if b0 & 0x20 != 0 { 256 } else { 0 };
            apply(b0, dx, dy);
        } else {
            *core::ptr::addr_of_mut!(PKT_IDX) = i + 1;
        }
    }
}

/// Feeds a synthetic packet through the same decode path the IRQ12 handler
/// uses (the smoke's mouse movement).
pub fn feed_synthetic(packet: [u8; 3]) {
    for b in packet {
        handle_byte(b);
    }
}

/// The desktop cursor position (top-left of the cursor square).
pub fn pos() -> (u32, u32) {
    // SAFETY: statics, single-core.
    unsafe {
        let (x, y) = *core::ptr::addr_of!(CURSOR);
        (x as u32, y as u32)
    }
}

/// The button bits from the last packet: bit0 left, bit1 right, bit2 middle.
pub fn buttons() -> u8 {
    // SAFETY: statics, single-core.
    unsafe { *core::ptr::addr_of!(BUTTONS) }
}

/// IRQ12 handler (vector 44): read the packet byte and decode it.
pub(super) fn irq_handler() {
    // SAFETY: status/data port reads; single core, IRQ context (no IRQ
    // nesting: the IDT gate masks IF).
    unsafe {
        let mut status: Port<u8> = Port::new(PS2_STATUS);
        if status.read() & 1 != 0 {
            let mut data: Port<u8> = Port::new(PS2_DATA);
            handle_byte(data.read());
        }
        crate::apic::eoi(); // the IRQ arrived through the LAPIC
    }
    // PCAT compatibility: the 8042 may also need an EOI on port 0xA0 for
    // IRQ12; harmless to issue.
    out(0xA0, 0x20);
}

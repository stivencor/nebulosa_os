//! PL011 UART0 console (NBL-33): QEMU virt's first serial port at MMIO
//! 0x09000000, mapped through TTBR1 with `map_kernel_block` (the same
//! mechanism as the GIC window — direct MMIO access without a mapping
//! data-aborts, verified in NBL-7).
//!
//! Registers (offsets from the UART base): UARTDR 0x000, UARTFR 0x018
//! (TXFF bit 5), UARTIBRD 0x024, UARTFBRD 0x028, UARTLCR_H 0x02C, UARTCR
//! 0x030, UARTIMSC 0x038, UARTICR 0x044.
//!
//! The deterministic exit stays on semihosting (SYS_EXIT); only the console
//! output moves to the PL011.

use crate::paging;
use core::arch::asm;

const UART_VA: u64 = 0xFFFF_FFFF_9500_0000; // L2 slot next to the GIC window
const UART_PHYS: u64 = 0x0900_0000;

const REG_DR: u64 = 0x000;
const REG_FR: u64 = 0x018;
const REG_IBRD: u64 = 0x024;
const REG_FBRD: u64 = 0x028;
const REG_LCR_H: u64 = 0x02C;
const REG_CR: u64 = 0x030;
const REG_IMSC: u64 = 0x038;
const REG_ICR: u64 = 0x044;

const FR_TXFF: u32 = 1 << 5;

static mut READY: bool = false;

/// Whether `init` mapped and configured the UART (writes before this are
/// routed to the semihosting fallback by console.rs).
pub fn ready() -> bool {
    // SAFETY: static mut, set once during init.
    unsafe { core::ptr::addr_of!(READY).read_volatile() }
}

fn rd32(offset: u64) -> u32 {
    // SAFETY: the UART window was mapped by init (2 MiB TTBR1 block).
    unsafe {
        let p = (UART_VA + offset) as *const u32;
        p.read_volatile()
    }
}

fn wr32(offset: u64, v: u32) {
    // SAFETY: see rd32.
    unsafe {
        let p = (UART_VA + offset) as *mut u32;
        p.write_volatile(v);
    }
}

/// Maps the UART MMIO window and programs 115200 8N1 (virt clock 24 MHz,
/// divisor 13.0208 → IBRD=13, FBRD=1). Interrupts stay off (spike).
/// Returns false if the mapping failed (caller falls back to semihosting).
pub fn init(hhdm: u64) -> bool {
    if paging::map_kernel_block(hhdm, UART_VA, UART_PHYS).is_err() {
        return false;
    }
    // SAFETY: static mut, single-core boot, set exactly once here.
    unsafe {
        wr32(REG_CR, 0); // disable while configuring
        wr32(REG_ICR, 0x7FF); // clear pending interrupt state
        wr32(REG_IMSC, 0); // no UART IRQs in the spike
        wr32(REG_IBRD, 13);
        wr32(REG_FBRD, 1);
        wr32(REG_LCR_H, 0x70); // 8-bit word, FIFO enable
        wr32(REG_CR, 0x301); // UARTEN | TXE | RXE
        core::ptr::addr_of_mut!(READY).write_volatile(true);
    }
    true
}

/// Blocking byte write (polls UARTFR.TXFF). No-op until `init` succeeds.
pub fn write_byte(b: u8) {
    // SAFETY: static mut, set by init.
    unsafe {
        if !core::ptr::addr_of!(READY).read_volatile() {
            return;
        }
    }
    // SAFETY: the window was mapped; TXFF polling is the documented write
    // handshake.
    unsafe {
        asm!("dsb sy", options(nostack));
        while rd32(REG_FR) & FR_TXFF != 0 {
            core::hint::spin_loop();
        }
        wr32(REG_DR, b as u32);
        asm!("dsb sy", options(nostack));
    }
}

//! COM1 serial console (migrated from the NBL-9 spike).

use core::fmt::Write;
use uart_16550::backend::PioBackend;
use uart_16550::{Config, Uart16550Tty};

pub fn serial() -> Uart16550Tty<PioBackend> {
    // SAFETY: COM1 (0x3F8) always exists on the QEMU reference machine
    // (q35); the default config is the 115200 8N1 the emulator provides.
    unsafe { Uart16550Tty::new_port(0x3F8, Config::default()) }.expect("valid COM1 port")
}

pub fn log(msg: &str) {
    let mut port = serial();
    let _ = writeln!(port, "{msg}");
}

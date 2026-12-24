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

/// NBL-37: HAL console trait over the 16550 UART.
pub struct SerialConsole;

impl hal::console::ConsoleOut for SerialConsole {
    fn write_str(&mut self, s: &str) {
        let mut uart = serial();
        let _ = uart.write_str(s);
    }
}

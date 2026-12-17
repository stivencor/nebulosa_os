//! Nebulosa OS kernel entry point (NBL-9 boot spike).
//!
//! Proves the UEFI boot handoff works: prints a banner over COM1, dumps a
//! BootInfo summary and exits QEMU deterministically. Serial I/O is
//! spike-only code — the arch driver moves to `architectures/x86_64` in
//! Fase 3/7 per ADR-0003.

#![no_std]
#![no_main]

use bootloader_api::info::Optional;
use bootloader_api::{entry_point, BootInfo};
use core::fmt::Write;
use uart_16550::backend::PioBackend;
use uart_16550::{Config, Uart16550Tty};
use x86_64::instructions::port::Port;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u32)]
pub enum QemuExitCode {
    Success = 0x10,
    Failed = 0x11,
}

pub fn exit_qemu(exit_code: QemuExitCode) -> ! {
    // SAFETY: writing to QEMU's isa-debug-exit port (0xf4) is the documented
    // deterministic shutdown mechanism for test kernels.
    unsafe {
        let mut port = Port::new(0xf4);
        port.write(exit_code as u32);
    }
    loop {
        core::hint::spin_loop();
    }
}

fn serial() -> Uart16550Tty<PioBackend> {
    // SAFETY: COM1 (0x3F8) always exists on the QEMU reference machine (q35);
    // the default config is the 115200 8N1 the emulator provides.
    unsafe { Uart16550Tty::new_port(0x3F8, Config::default()) }.expect("valid COM1 port")
}

entry_point!(kernel_main);

fn kernel_main(boot_info: &'static mut BootInfo) -> ! {
    let mut port = serial();
    writeln!(port, "Nebulosa OS x86_64 boot OK (NBL-9 spike)").unwrap();
    writeln!(
        port,
        "framebuffer present: {}",
        matches!(boot_info.framebuffer, Optional::Some(_))
    )
    .unwrap();
    writeln!(
        port,
        "memory regions: {}",
        boot_info.memory_regions.iter().count()
    )
    .unwrap();
    exit_qemu(QemuExitCode::Success);
}

/// This function is called on panic.
#[panic_handler]
#[cfg(not(test))]
fn panic(info: &core::panic::PanicInfo) -> ! {
    let _ = writeln!(serial(), "PANIC: {info}");
    exit_qemu(QemuExitCode::Failed);
}

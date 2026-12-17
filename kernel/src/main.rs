//! Nebulosa OS kernel entry point (NBL-9 boot spike).
//!
//! The x86_64 spike proves the UEFI boot handoff: prints a banner over COM1,
//! dumps a BootInfo summary and exits QEMU deterministically. Serial I/O is
//! spike-only code — the arch driver moves to `architectures/x86_64` in
//! Fase 3/7 per ADR-0003. Other architectures get a neutral stub until their
//! boot path lands (NBL-7 for AArch64).

#![no_std]
#![no_main]

#[cfg(target_arch = "x86_64")]
mod spike {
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
        // SAFETY: writing to QEMU's isa-debug-exit port (0xf4) is the
        // documented deterministic shutdown mechanism for test kernels.
        unsafe {
            let mut port = Port::new(0xf4);
            port.write(exit_code as u32);
        }
        loop {
            core::hint::spin_loop();
        }
    }

    fn serial() -> Uart16550Tty<PioBackend> {
        // SAFETY: COM1 (0x3F8) always exists on the QEMU reference machine
        // (q35); the default config is the 115200 8N1 the emulator provides.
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

    /// This function is called on panic (x86_64 spike build).
    #[panic_handler]
    fn panic(info: &core::panic::PanicInfo) -> ! {
        let _ = writeln!(serial(), "PANIC: {info}");
        exit_qemu(QemuExitCode::Failed);
    }
}

#[cfg(not(target_arch = "x86_64"))]
#[panic_handler]
fn panic(_info: &core::panic::PanicInfo) -> ! {
    loop {
        core::hint::spin_loop();
    }
}

/// Bare-metal entry stub for non-x86_64 targets (real AArch64 boot: NBL-7).
#[cfg(not(target_arch = "x86_64"))]
#[no_mangle]
pub extern "C" fn _start() -> ! {
    loop {
        core::hint::spin_loop();
    }
}

//! Nebulosa OS kernel entry point (NBL-9 boot spike).
//!
//! Two boot paths under comparison in ADR-0002, selected by feature:
//! - `boot-bootloader` (default): crate `bootloader` 0.11 (UEFI/BIOS x86_64).
//! - `boot-limine`: Limine boot protocol 12.x (multi-arch, higher-half ELF).
//!
//! Serial I/O is spike-only code — the arch driver moves to
//! `architectures/x86_64` in Fase 3/7 per ADR-0003.

#![no_std]
#![no_main]

#[cfg(all(feature = "boot-bootloader", feature = "boot-limine"))]
compile_error!("boot-bootloader and boot-limine are mutually exclusive boot paths");

#[cfg(all(
    target_arch = "x86_64",
    any(feature = "boot-bootloader", feature = "boot-limine")
))]
mod qemu {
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

    pub fn serial() -> Uart16550Tty<PioBackend> {
        // SAFETY: COM1 (0x3F8) always exists on the QEMU reference machine
        // (q35); the default config is the 115200 8N1 the emulator provides.
        unsafe { Uart16550Tty::new_port(0x3F8, Config::default()) }.expect("valid COM1 port")
    }

    /// This function is called on panic (x86_64 spike builds).
    #[panic_handler]
    fn panic(info: &core::panic::PanicInfo) -> ! {
        let _ = writeln!(serial(), "PANIC: {info}");
        exit_qemu(QemuExitCode::Failed);
    }
}

// ---------------------------------------------------------------------------
// Boot path A: crate `bootloader` 0.11
// ---------------------------------------------------------------------------
#[cfg(all(target_arch = "x86_64", feature = "boot-bootloader"))]
mod boot {
    use bootloader_api::info::Optional;
    use bootloader_api::{entry_point, BootInfo};
    use core::fmt::Write;

    entry_point!(kernel_main);

    fn kernel_main(boot_info: &'static mut BootInfo) -> ! {
        let mut port = super::qemu::serial();
        writeln!(
            port,
            "Nebulosa OS x86_64 boot OK (NBL-9 spike, bootloader crate)"
        )
        .unwrap();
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
        super::qemu::exit_qemu(super::qemu::QemuExitCode::Success);
    }
}

// ---------------------------------------------------------------------------
// Boot path B: Limine boot protocol (higher-half ELF, multi-arch)
// ---------------------------------------------------------------------------
#[cfg(all(target_arch = "x86_64", feature = "boot-limine"))]
mod boot {
    use core::fmt::Write;
    use limine::request::{FramebufferRequest, HhdmRequest};
    use limine::{BaseRevision, RequestsEndMarker, RequestsStartMarker};

    // Layout per the official Limine test kernel: base revision tag lives
    // INSIDE the marker range (between start and end markers).
    #[used]
    #[link_section = ".limine_requests_start_marker"]
    static START_MARKER: RequestsStartMarker = RequestsStartMarker::new();
    #[used]
    #[link_section = ".limine_requests"]
    static BASE_REVISION: BaseRevision = BaseRevision::new();
    #[used]
    #[link_section = ".limine_requests"]
    static HHDM_REQ: HhdmRequest = HhdmRequest::new();
    #[used]
    #[link_section = ".limine_requests"]
    static FB_REQ: FramebufferRequest = FramebufferRequest::new();
    #[used]
    #[link_section = ".limine_requests_end_marker"]
    static END_MARKER: RequestsEndMarker = RequestsEndMarker::new();

    #[no_mangle]
    pub extern "C" fn _start() -> ! {
        let mut port = super::qemu::serial();
        writeln!(port, "Nebulosa OS x86_64 boot OK (NBL-9 spike, Limine)").unwrap();

        if !BASE_REVISION.is_supported() {
            let _ = writeln!(
                port,
                "base revision not supported: {:?}",
                BASE_REVISION.actual_revision()
            );
            super::qemu::exit_qemu(super::qemu::QemuExitCode::Failed);
        }

        match HHDM_REQ.response() {
            Some(resp) => writeln!(port, "hhdm offset: {:#x}", resp.offset).unwrap(),
            None => writeln!(port, "no hhdm response").unwrap(),
        }
        match FB_REQ.response() {
            Some(resp) => {
                let fbs = resp.framebuffers();
                writeln!(port, "framebuffers: {}", fbs.len()).unwrap();
                for fb in fbs {
                    writeln!(
                        port,
                        "fb: {}x{} bpp={} pitch={}",
                        fb.width, fb.height, fb.bpp, fb.pitch
                    )
                    .unwrap();
                }
            }
            None => writeln!(port, "no framebuffer response").unwrap(),
        }
        super::qemu::exit_qemu(super::qemu::QemuExitCode::Success);
    }
}

// ---------------------------------------------------------------------------
// Non-x86_64 stub (real AArch64 boot: NBL-7)
// ---------------------------------------------------------------------------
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

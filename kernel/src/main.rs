//! Nebulosa OS kernel entry point.
//!
//! Boot path: Limine boot protocol (ADR-0002). The glue translates Limine
//! responses into `nebulosa_hal::boot::BootInfo` (NBL-4) — the kernel never
//! touches provider types outside this module. Serial I/O is spike-only code
//! — the arch driver moves to `architectures/x86_64` in Fase 3/7 per
//! ADR-0003. Non-x86_64 targets get a neutral stub until their boot path
//! lands (NBL-7).

#![no_std]
#![no_main]

#[cfg(target_arch = "x86_64")]
mod boot {
    use core::fmt::Write;
    use limine::request::{FramebufferRequest, HhdmRequest, MemmapRequest};
    use limine::{BaseRevision, RequestsEndMarker, RequestsStartMarker};
    use nebulosa_hal::boot::{
        BootInfo, FramebufferInfo, MemoryRegion, MemoryRegionType, PhysAddr, PixelFormat,
    };
    use uart_16550::backend::PioBackend;
    use uart_16550::{Config, Uart16550Tty};
    use x86_64::instructions::port::Port;

    // Layout per the official Limine test kernel: start marker, then requests
    // (incl. base revision tag), then end marker.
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
    static MEMMAP_REQ: MemmapRequest = MemmapRequest::new();
    #[used]
    #[link_section = ".limine_requests"]
    static FB_REQ: FramebufferRequest = FramebufferRequest::new();
    #[used]
    #[link_section = ".limine_requests_end_marker"]
    static END_MARKER: RequestsEndMarker = RequestsEndMarker::new();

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

    /// This function is called on panic (x86_64 build).
    #[panic_handler]
    fn panic(info: &core::panic::PanicInfo) -> ! {
        let _ = writeln!(serial(), "PANIC: {info}");
        exit_qemu(QemuExitCode::Failed);
    }

    /// Spike cap on translated memory regions (QEMU reports ~34).
    const MAX_REGIONS: usize = 256;

    fn map_region_type(t: u64) -> MemoryRegionType {
        match t {
            limine::memmap::MEMMAP_USABLE => MemoryRegionType::Usable,
            limine::memmap::MEMMAP_RESERVED => MemoryRegionType::Reserved,
            limine::memmap::MEMMAP_ACPI_RECLAIMABLE => MemoryRegionType::AcpiReclaimable,
            limine::memmap::MEMMAP_ACPI_NVS => MemoryRegionType::AcpiNvs,
            limine::memmap::MEMMAP_BAD_MEMORY => MemoryRegionType::BadMemory,
            limine::memmap::MEMMAP_BOOTLOADER_RECLAIMABLE => {
                MemoryRegionType::BootloaderReclaimable
            }
            limine::memmap::MEMMAP_EXECUTABLE_AND_MODULES => MemoryRegionType::KernelAndModules,
            limine::memmap::MEMMAP_FRAMEBUFFER => MemoryRegionType::Framebuffer,
            _ => MemoryRegionType::MappedReserved,
        }
    }

    #[no_mangle]
    pub extern "C" fn _start() -> ! {
        let mut port = serial();

        if !BASE_REVISION.is_supported() {
            let _ = writeln!(
                port,
                "base revision not supported: {:?}",
                BASE_REVISION.actual_revision()
            );
            exit_qemu(QemuExitCode::Failed);
        }

        let hhdm_offset = HHDM_REQ.response().map(|r| r.offset).unwrap_or(0);

        // Translate the Limine memory map into hal regions (stack buffer; the
        // spike never returns from _start, so the borrow outlives its use).
        let mut regions = [MemoryRegion::EMPTY; MAX_REGIONS];
        let mut n = 0usize;
        if let Some(resp) = MEMMAP_REQ.response() {
            for e in resp.entries() {
                if n == regions.len() {
                    break;
                }
                regions[n] = MemoryRegion {
                    start: PhysAddr(e.base),
                    len: e.length,
                    kind: map_region_type(e.type_),
                };
                n += 1;
            }
        }

        let framebuffer = FB_REQ
            .response()
            .and_then(|r| r.framebuffers().first().copied())
            .map(|fb: &limine::framebuffer::Framebuffer| FramebufferInfo {
                base: PhysAddr(fb.address() as u64),
                width: fb.width as u32,
                height: fb.height as u32,
                stride_px: (fb.pitch / 4) as u32,
                bpp: fb.bpp as u8,
                format: if fb.red_mask_shift > fb.blue_mask_shift {
                    PixelFormat::Rgb
                } else {
                    PixelFormat::Bgr
                },
            });

        let boot = BootInfo {
            hhdm_offset,
            memory_regions: &regions[..n],
            framebuffer,
        };

        writeln!(port, "Nebulosa OS x86_64 boot OK (NBL-4, hal::BootInfo)").unwrap();
        writeln!(port, "hhdm offset: {:#x}", boot.hhdm_offset).unwrap();
        writeln!(
            port,
            "regions: {} (usable: {:#x} bytes)",
            boot.memory_regions.len(),
            boot.total_usable_bytes()
        )
        .unwrap();
        match boot.framebuffer {
            Some(fb) => writeln!(
                port,
                "fb: {}x{} bpp={} fmt={:?} stride_px={}",
                fb.width, fb.height, fb.bpp, fb.format, fb.stride_px
            )
            .unwrap(),
            None => writeln!(port, "no framebuffer").unwrap(),
        }
        exit_qemu(QemuExitCode::Success);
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

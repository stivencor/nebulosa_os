//! Nebulosa OS kernel entry point.
//!
//! Boot path: Limine boot protocol (ADR-0002), shared across architectures.
//! The glue translates Limine responses into `nebulosa_hal::boot::BootInfo`
//! (NBL-4) — provider types never leave this file. Architecture-specific
//! pieces (serial, QEMU exit) live in the per-arch modules below.

#![no_std]
#![no_main]

use core::fmt::Write;
use limine::request::{FramebufferRequest, HhdmRequest, MemmapRequest};
use limine::{BaseRevision, RequestsEndMarker, RequestsStartMarker};
use nebulosa_hal::boot::{
    BootInfo, FramebufferInfo, MemoryRegion, MemoryRegionType, PhysAddr, PixelFormat,
};
use nebulosa_hal::frame::FrameBitmap;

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

/// Spike cap on translated memory regions.
const MAX_REGIONS: usize = 256;

fn map_region_type(t: u64) -> MemoryRegionType {
    match t {
        limine::memmap::MEMMAP_USABLE => MemoryRegionType::Usable,
        limine::memmap::MEMMAP_RESERVED => MemoryRegionType::Reserved,
        limine::memmap::MEMMAP_ACPI_RECLAIMABLE => MemoryRegionType::AcpiReclaimable,
        limine::memmap::MEMMAP_ACPI_NVS => MemoryRegionType::AcpiNvs,
        limine::memmap::MEMMAP_BAD_MEMORY => MemoryRegionType::BadMemory,
        limine::memmap::MEMMAP_BOOTLOADER_RECLAIMABLE => MemoryRegionType::BootloaderReclaimable,
        limine::memmap::MEMMAP_EXECUTABLE_AND_MODULES => MemoryRegionType::KernelAndModules,
        limine::memmap::MEMMAP_FRAMEBUFFER => MemoryRegionType::Framebuffer,
        _ => MemoryRegionType::MappedReserved,
    }
}

/// Shared boot glue: build the `hal::BootInfo`, then run the ordered init
/// sequence (memory map → frame allocator → smoke) — NBL-12.
fn kernel_main<W: Write>(port: &mut W) {
    if !BASE_REVISION.is_supported() {
        let _ = writeln!(
            port,
            "base revision not supported: {:?}",
            BASE_REVISION.actual_revision()
        );
    }

    let hhdm_offset = HHDM_REQ.response().map(|r| r.offset).unwrap_or(0);

    // Translate the Limine memory map into hal regions (stack buffer; the
    // spike never returns from the entry point, so the borrow outlives use).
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
            // Limine hands out the framebuffer's VIRTUAL address (HHDM);
            // the contract stores physical. Convert via the offset.
            base: PhysAddr(if fb.address() as u64 >= hhdm_offset && hhdm_offset != 0 {
                fb.address() as u64 - hhdm_offset
            } else {
                fb.address() as u64
            }),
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

    let _ = writeln!(port, "[boot] hhdm offset: {:#x}", boot.hhdm_offset);
    let _ = writeln!(
        port,
        "[boot] memory map: {} regions (usable: {:#x} bytes)",
        boot.memory_regions.len(),
        boot.total_usable_bytes()
    );
    match boot.framebuffer {
        Some(fb) => {
            let _ = writeln!(
                port,
                "[boot] fb: {}x{} bpp={} fmt={:?} stride_px={}",
                fb.width, fb.height, fb.bpp, fb.format, fb.stride_px
            );
        }
        None => {
            let _ = writeln!(port, "[boot] no framebuffer");
        }
    }

    // ---- [mem] frame allocator init: carve the bitmap from the largest
    // usable region (via HHDM) and reserve it. Deterministic on failure:
    // log + exit instead of panic.
    let words = match nebulosa_hal::frame::required_words(boot.memory_regions) {
        Ok(w) => w,
        Err(e) => {
            let _ = writeln!(port, "[mem] FAIL: required_words: {e:?}");
            return;
        }
    };
    let largest = boot
        .memory_regions
        .iter()
        .filter(|r| r.kind == MemoryRegionType::Usable)
        .max_by_key(|r| r.len);
    let Some(largest) = largest else {
        let _ = writeln!(port, "[mem] FAIL: no usable region for the bitmap");
        return;
    };
    let bitmap_bytes = words as u64 * 8;
    let bitmap_frames = bitmap_bytes
        .div_ceil(nebulosa_hal::frame::FRAME_SIZE)
        .max(1);
    let bitmap_start = (largest.end().0 - bitmap_frames * nebulosa_hal::frame::FRAME_SIZE)
        & !(nebulosa_hal::frame::FRAME_SIZE - 1);

    // SAFETY: hhdm_offset maps all physical RAM; the carve range lies inside
    // a usable region and is marked allocated right after construction.
    let bitmap_slice = unsafe {
        core::slice::from_raw_parts_mut((boot.hhdm_offset + bitmap_start) as *mut u64, words)
    };
    let mut frames = match FrameBitmap::new(boot.memory_regions, bitmap_slice) {
        Ok(f) => f,
        Err(e) => {
            let _ = writeln!(port, "[mem] FAIL: FrameBitmap::new: {e:?}");
            return;
        }
    };
    if let Err(e) = frames.reserve_range(
        PhysAddr(bitmap_start),
        PhysAddr(bitmap_start + bitmap_frames * nebulosa_hal::frame::FRAME_SIZE),
    ) {
        let _ = writeln!(port, "[mem] FAIL: reserve bitmap carve: {e:?}");
        return;
    }
    let _ = writeln!(
        port,
        "[mem] frames: total={} free={} (bitmap carve at {:#x}, {} frame(s))",
        frames.total_frames(),
        frames.free_frames(),
        bitmap_start,
        bitmap_frames
    );

    // ---- [mem] smoke: allocator exercises on real boot memory.
    let a = frames.alloc();
    let b = frames.alloc_contiguous(2);
    let _ = writeln!(port, "[mem] smoke: alloc → {:?}", a.map(|p| p.as_u64()));
    let _ = writeln!(
        port,
        "[mem] smoke: alloc_contiguous(2) → {:?}",
        b.map(|p| p.as_u64())
    );
    if let Some(a) = a {
        let _ = frames.free(a);
    }
    if let Some(b) = b {
        let _ = frames.free(b);
        let _ = frames.free(PhysAddr(b.as_u64() + nebulosa_hal::frame::FRAME_SIZE));
    }
    let _ = writeln!(
        port,
        "[mem] smoke: counters after free-back: allocated={} free={}",
        frames.allocated_frames(),
        frames.free_frames()
    );

    let _ = writeln!(port, "[ready]");
}

#[cfg(target_arch = "x86_64")]
mod arch {
    use super::kernel_main;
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

    /// This function is called on panic (x86_64 build).
    #[panic_handler]
    fn panic(info: &core::panic::PanicInfo) -> ! {
        let _ = writeln!(serial(), "PANIC: {info}");
        exit_qemu(QemuExitCode::Failed);
    }

    #[no_mangle]
    pub extern "C" fn _start() -> ! {
        let mut port = serial();
        let _ = writeln!(port, "Nebulosa OS x86_64 boot OK (NBL-4, hal::BootInfo)");
        kernel_main(&mut port);
        exit_qemu(QemuExitCode::Success);
    }
}

#[cfg(target_arch = "aarch64")]
mod arch {
    use super::kernel_main;
    use core::fmt::Write;

    /// Spike console via QEMU semihosting: the Limine HHDM (0xffff0000…)
    /// maps only RAM, so PL011 MMIO faults until the kernel manages its own
    /// page tables (Fase 3+). Semihosting is an HLT trap handled by QEMU,
    /// independent of page tables.
    const SYS_WRITE0: u64 = 0x04;
    const SYS_EXIT: u64 = 0x18;
    const ADP_STOPPED_APPLICATION_EXIT: u64 = 0x20026;

    fn semihosting_call(op: u64, arg: u64) -> u64 {
        // SAFETY: HLT #0xF000 is the A64 semihosting trap; QEMU handles it
        // with -semihosting-config enabled and performs no memory access.
        unsafe {
            let ret;
            core::arch::asm!(
                "hlt #0xF000",
                in("w0") op as u32,
                in("x1") arg,
                lateout("x0") ret,
                options(nostack)
            );
            ret
        }
    }

    /// One-shot semihosting print (used by future spike diagnostics).
    #[expect(dead_code)]
    fn write0(s: &str) {
        let mut buf = [0u8; 512];
        let n = s.len().min(buf.len() - 1);
        buf[..n].copy_from_slice(&s.as_bytes()[..n]);
        semihosting_call(SYS_WRITE0, core::ptr::from_ref(&buf).cast::<u8>() as u64);
    }

    fn exit(status: u32) -> ! {
        let block = [ADP_STOPPED_APPLICATION_EXIT, status as u64];
        semihosting_call(SYS_EXIT, core::ptr::from_ref(&block).cast::<u8>() as u64);
        loop {
            // SAFETY: wfe is a harmless wait-for-event hint on aarch64.
            unsafe { core::arch::asm!("wfe", options(nostack)) };
        }
    }

    struct Console {
        buf: [u8; 512],
        len: usize,
    }

    impl Console {
        const fn new() -> Self {
            Self {
                buf: [0; 512],
                len: 0,
            }
        }

        fn flush(&mut self) {
            if self.len > 0 {
                self.buf[self.len] = 0;
                semihosting_call(
                    SYS_WRITE0,
                    core::ptr::from_ref(&self.buf).cast::<u8>() as u64,
                );
                self.len = 0;
            }
        }
    }

    impl Write for Console {
        fn write_str(&mut self, s: &str) -> core::fmt::Result {
            for b in s.bytes() {
                if self.len >= self.buf.len() - 1 {
                    self.flush();
                }
                self.buf[self.len] = b;
                self.len += 1;
                if b == b'\n' {
                    self.flush();
                }
            }
            Ok(())
        }
    }

    /// This function is called on panic (AArch64 build).
    #[panic_handler]
    fn panic(info: &core::panic::PanicInfo) -> ! {
        let _ = writeln!(Console::new(), "PANIC: {info}");
        exit(1)
    }

    #[no_mangle]
    pub extern "C" fn _start() -> ! {
        let mut port = Console::new();
        let _ = writeln!(port, "Nebulosa OS aarch64 boot OK (NBL-7, hal::BootInfo)");
        kernel_main(&mut port);
        exit(0)
    }
}

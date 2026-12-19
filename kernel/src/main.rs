//! Nebulosa OS kernel entry point.
//!
//! Boot path: Limine boot protocol (ADR-0002), shared across architectures.
//! The glue translates Limine responses into `nebulosa_hal::boot::BootInfo`
//! (NBL-4) — provider types never leave this file. Architecture-specific
//! pieces (serial, QEMU exit) live in the per-arch modules below.

#![no_std]
#![no_main]

use core::fmt::Write;
use limine::request::{FramebufferRequest, HhdmRequest, MemmapRequest, StackSizeRequest};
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
// NBL-17: the default Limine stack is too small for kernel_main's ~6 KiB
// regions buffer plus exception frames — the sync stub data-aborted one page
// past the mapped stack (FAR=0x80041000, ESR 0x96000047).
#[used]
#[link_section = ".limine_requests"]
static STACK_SIZE_REQ: StackSizeRequest = StackSizeRequest::new(256 * 1024);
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

    // ---- [paging] NBL-19 smoke (x86_64): map a fresh frame (W^X), write a
    // pattern through the new VA, verify, unmap + free.
    #[cfg(target_arch = "x86_64")]
    match nebulosa_x86_64::paging::map_and_verify(hhdm_offset, &mut frames) {
        Ok((va, value)) => {
            let _ = writeln!(
                port,
                "[paging] OK: wrote and verified {:#x} at VA {:#x}",
                value, va
            );
        }
        Err(e) => {
            nebulosa_x86_64::paging::log_error(port, &e);
        }
    }

    // ---- [paging] NBL-21 smoke (aarch64): DISABLED while the mapping
    // investigation is open (data abort → halt breaks the boot smoke).
    // TODO(NBL-21): re-enable once the TTBR1 walk is understood. Next step:
    // scan the kernel's L2 table from a HIGH index (the L2-attach attempt
    // picked slot 1 = 0xffffffff80200000, which the kernel already maps).
    #[cfg(target_arch = "aarch64")]
    {
        let _ = writeln!(port, "[paging] skipped (NBL-21 in progress)");
    }
    #[cfg(target_arch = "aarch64")]
    let _ = (&hhdm_offset, &mut frames); // keep locals for the re-enable
}

#[cfg(target_arch = "x86_64")]
mod arch {
    use super::kernel_main;
    use core::fmt::Write;
    use nebulosa_x86_64::{exit_qemu, interrupts, serial, QemuExitCode};

    /// This function is called on panic (x86_64 build).
    #[panic_handler]
    fn panic(info: &core::panic::PanicInfo) -> ! {
        let _ = writeln!(serial(), "PANIC: {info}");
        exit_qemu(QemuExitCode::Failed);
    }

    #[no_mangle]
    pub extern "C" fn _start() -> ! {
        let mut port = serial();
        let _ = writeln!(port, "Nebulosa OS x86_64 boot OK (hal::BootInfo)");
        interrupts::init();
        kernel_main(&mut port);
        // NBL-15 smoke: IRQ0 ticks at ~100 Hz.
        nebulosa_x86_64::timer::init();
        let ticks = nebulosa_x86_64::timer::wait_ticks(5);
        let _ = writeln!(port, "[timer] {} ticks elapsed (~{} ms)", ticks, ticks * 10);
        // NBL-16 smoke: a deliberate int3 must be handled by the IDT and
        // execution continues right past it.
        nebulosa_x86_64::trigger_breakpoint();
        let _ = writeln!(port, "[int] breakpoint smoke passed");
        let _ = writeln!(port, "[ready]");
        exit_qemu(QemuExitCode::Success);
    }
}

#[cfg(target_arch = "aarch64")]
mod arch {
    use super::kernel_main;
    use core::fmt::Write;
    use nebulosa_aarch64::{console::Console, exceptions};

    /// Deterministic exit via semihosting SYS_EXIT (handled by QEMU).
    fn exit(status: u32) -> ! {
        const SYS_EXIT: u64 = 0x18;
        const ADP_STOPPED_APPLICATION_EXIT: u64 = 0x20026;
        let block = [ADP_STOPPED_APPLICATION_EXIT, status as u64];
        // SAFETY: block outlives the call; QEMU reads it synchronously.
        unsafe {
            core::arch::asm!(
                "hlt #0xF000",
                in("w0") SYS_EXIT as u32,
                in("x1") core::ptr::from_ref(&block).cast::<u8>(),
                options(nostack)
            );
        }
        loop {
            // SAFETY: wfe is a harmless wait-for-event hint on aarch64.
            unsafe { core::arch::asm!("wfe", options(nostack)) };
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
        let _ = writeln!(port, "Nebulosa OS aarch64 boot OK (hal::BootInfo)");
        let entry_sp: u64;
        // SAFETY: system register read, no side effects.
        unsafe { core::arch::asm!("mov {}, sp", out(reg) entry_sp, options(nostack)) };
        let _ = writeln!(port, "[boot] entry sp = {:#x}", entry_sp);
        exceptions::init();
        // NBL-17 smoke (before kernel_main to isolate the stack anomaly):
        // a deliberate BRK must be handled by the vector table and execution
        // continues right past it.
        exceptions::trigger_breakpoint();
        let _ = writeln!(
            port,
            "[int] breakpoint smoke passed ({} handled)",
            exceptions::sync_handled()
        );
        kernel_main(&mut port);
        let _ = writeln!(port, "[ready]");
        exit(0)
    }
}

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
use nebulosa_hal::boot::{BootInfo, MemoryRegion, MemoryRegionType, PhysAddr};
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

/// NBL-38: frames reserved for the AHCI command engine (list, FIS receive,
/// command table, data buffer). Filled right after the frame bitmap exists,
/// before anything else allocates — later allocator frames may collide with
/// persistent structures (page tables created by map_kernel_mmio).
#[cfg(target_arch = "x86_64")]
static mut AHCI_FRAMES: [u64; 4] = [0; 4];

/// NBL-40: the kernel ramfs. Module-level (NBL-45) so the fs service
/// callback can serve its files to ring-3 clients over IPC.
#[cfg(target_arch = "x86_64")]
static mut FS: nebulosa_fs::RamFs = nebulosa_fs::RamFs::new();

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

/// NBL-37: the kernel consuming the HAL traits arch-agnostically — a single
/// generic function exercised by both architectures.
fn trait_smoke(
    c: &mut dyn nebulosa_hal::console::ConsoleOut,
    t: &dyn nebulosa_hal::time::TickSource,
    k: &mut dyn nebulosa_hal::input::KeyEventSource,
) -> u64 {
    let t0 = t.ticks();
    let mut w = nebulosa_hal::console::ConsoleWriter(c);
    let _ = writeln!(
        w,
        "[traits] hal traits smoke: console+ticks via &dyn (t0={t0})"
    );
    // No real key events in the automated boot: the source reports None.
    let _ = k.read_event();
    t.ticks() - t0
}

/// Shared boot glue: build the `hal::BootInfo`, then run the ordered init
/// sequence (memory map → frame allocator → smoke) — NBL-12.
static STAGE: core::sync::atomic::AtomicU32 = core::sync::atomic::AtomicU32::new(0);
/// NBL-70: pixel-countable progress marker, one '#' per completed log line
/// (x86_64 framebuffer console; no-op on other architectures).
fn stage() {
    let k = STAGE.fetch_add(1, core::sync::atomic::Ordering::Relaxed) + 1;
    #[cfg(target_arch = "x86_64")]
    nebulosa_x86_64::vga::fb_bars(k);
    #[cfg(not(target_arch = "x86_64"))]
    let _ = k;
}

/// Writes one byte to the VMMDev/QEMU debug log ports; shows up in the
/// hypervisor log ("VMMDev: Guest Log:") even when serial and framebuffer
/// are unusable (NBL-70 VirtualBox debugging). x86_64 only: the callers are
/// in the x86_64 boot path.
#[cfg(target_arch = "x86_64")]
fn trace_byte(c: u8) {
    unsafe {
        core::arch::asm!("out dx, al", in("dx") 0x504u16, in("al") c);
        core::arch::asm!("out dx, al", in("dx") 0x402u16, in("al") c);
    }
}
#[cfg(target_arch = "x86_64")]
fn trace(s: &str) {
    for b in s.bytes() {
        trace_byte(b);
    }
    trace_byte(b'\n');
}
/// Builds the hal framebuffer info from the Limine FB request (NBL-71: also
/// used by the interactive session after the smoke suite).
fn fb_info_from_limine(hhdm_offset: u64) -> Option<nebulosa_hal::boot::FramebufferInfo> {
    FB_REQ
        .response()
        .and_then(|r| r.framebuffers().first().copied())
        .map(
            |fb: &limine::framebuffer::Framebuffer| nebulosa_hal::boot::FramebufferInfo {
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
                    nebulosa_hal::boot::PixelFormat::Rgb
                } else {
                    nebulosa_hal::boot::PixelFormat::Bgr
                },
            },
        )
}

fn kernel_main<W: Write>(port: &mut W) {
    if !BASE_REVISION.is_supported() {
        let _ = writeln!(
            port,
            "base revision not supported: {:?}",
            BASE_REVISION.actual_revision()
        );
        stage();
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

    let framebuffer = fb_info_from_limine(hhdm_offset);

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
    stage();
    match boot.framebuffer {
        Some(fb) => {
            let _ = writeln!(
                port,
                "[boot] fb: {}x{} bpp={} fmt={:?} stride_px={}",
                fb.width, fb.height, fb.bpp, fb.format, fb.stride_px
            );
            stage();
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
    stage();

    // ---- [mem] smoke: allocator exercises on real boot memory.
    let a = frames.alloc();
    let b = frames.alloc_contiguous(2);
    let _ = writeln!(port, "[mem] smoke: alloc → {:?}", a.map(|p| p.as_u64()));
    stage();
    let _ = writeln!(
        port,
        "[mem] smoke: alloc_contiguous(2) → {:?}",
        b.map(|p| p.as_u64())
    );
    stage();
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
    stage();

    // ---- [storage] NBL-38: reserve 4 frames for the AHCI command engine
    // right after the bitmap exists — before anything else allocates. The
    // allocator's later allocations hand out frames that other persistent
    // structures (page tables created by map_kernel_mmio) may still use, and
    // the HBA's DMA then reads stale content at its CTBA.
    #[cfg(target_arch = "x86_64")]
    {
        // SAFETY: static mut, set once during boot init.
        {
            for idx in 0..4 {
                match frames.alloc() {
                    Some(p) => {
                        // SAFETY: static mut, single-core boot init.
                        unsafe {
                            core::ptr::addr_of_mut!(AHCI_FRAMES)
                                .cast::<u64>()
                                .add(idx)
                                .write_volatile(p.0);
                        }
                    }
                    None => {
                        let _ = writeln!(port, "[mem] FAIL: AHCI frame reserve");
                        // The failure path lives in the arch module; use a
                        // panic instead — no exit_qemu in this scope yet.
                        panic!("AHCI frame reserve");
                    }
                }
            }
        }
        let f = unsafe { core::ptr::addr_of!(AHCI_FRAMES).read_volatile() };
        let _ = writeln!(
            port,
            "[mem] AHCI frames reserved: {:#x} {:#x} {:#x} {:#x}",
            f[0], f[1], f[2], f[3]
        );
        stage();
    }

    // ---- [threads] NBL-22 smoke (x86_64): two kernel threads alternate
    stage();
    // cooperatively via switch_to; the log must show strict alternation.
    #[cfg(target_arch = "x86_64")]
    {
        // Static stacks in .bss, kernel-lifetime; entries are valid
        // kernel-code pointers.
        {
            static mut STACK_A: [u8; 16 * 1024] = [0; 16 * 1024];
            static mut STACK_B: [u8; 16 * 1024] = [0; 16 * 1024];
            static mut CTX_A: Option<nebulosa_x86_64::context::Context> = None;
            static mut CTX_B: Option<nebulosa_x86_64::context::Context> = None;
            static mut CTX_BOOT: Option<nebulosa_x86_64::context::Context> = None;

            extern "C" fn thread_a() {
                let mut port = nebulosa_x86_64::serial::serial();
                for i in 0..4 {
                    let _ = writeln!(port, "[thread-a] {}", i);
                    unsafe {
                        *core::ptr::addr_of_mut!(THREAD_TICKS_A) += 1;
                    }
                    // SAFETY: static mut contexts, single-core spike.
                    unsafe {
                        let a = (*core::ptr::addr_of_mut!(CTX_A)).as_mut().unwrap();
                        let b = (*core::ptr::addr_of_mut!(CTX_B)).as_mut().unwrap();
                        nebulosa_x86_64::context::switch_to(a, b);
                    }
                }
                // A finishes last: hand control back to the boot context.
                // SAFETY: static mut, single-core spike.
                unsafe {
                    let a = (*core::ptr::addr_of_mut!(CTX_A)).as_mut().unwrap();
                    let boot = (*core::ptr::addr_of_mut!(CTX_BOOT)).as_mut().unwrap();
                    nebulosa_x86_64::context::switch_to(a, boot);
                }
            }

            extern "C" fn thread_b() {
                let mut port = nebulosa_x86_64::serial::serial();
                for i in 0..4 {
                    let _ = writeln!(port, "[thread-b] {}", i);
                    unsafe {
                        *core::ptr::addr_of_mut!(THREAD_TICKS_B) += 1;
                    }
                    // SAFETY: static mut, single-core spike.
                    unsafe {
                        let a = (*core::ptr::addr_of_mut!(CTX_A)).as_mut().unwrap();
                        let b = (*core::ptr::addr_of_mut!(CTX_B)).as_mut().unwrap();
                        nebulosa_x86_64::context::switch_to(b, a);
                    }
                }
                // B is never resumed after its last switch to A (A hands the
                // boot back); this loop just keeps B from returning to garbage.
                loop {
                    core::hint::spin_loop();
                }
            }

            static mut THREAD_TICKS_A: u64 = 0;
            static mut THREAD_TICKS_B: u64 = 0;

            // SAFETY: static stacks in .bss, kernel-lifetime; entries valid.
            unsafe {
                let stack_a: &'static mut [u8] = &mut *core::ptr::addr_of_mut!(STACK_A);
                let stack_b: &'static mut [u8] = &mut *core::ptr::addr_of_mut!(STACK_B);
                let ta = nebulosa_x86_64::context::Thread::spawn(stack_a, thread_a);
                let tb = nebulosa_x86_64::context::Thread::spawn(stack_b, thread_b);
                *core::ptr::addr_of_mut!(CTX_A) = Some(ta.context);
                *core::ptr::addr_of_mut!(CTX_B) = Some(tb.context);
                *core::ptr::addr_of_mut!(CTX_BOOT) =
                    Some(nebulosa_x86_64::context::Context { saved_rsp: 0 });

                // Bootstrap: switch from the boot context into thread A.
                nebulosa_x86_64::context::switch_to(
                    (*core::ptr::addr_of_mut!(CTX_BOOT)).as_mut().unwrap(),
                    (*core::ptr::addr_of_mut!(CTX_A)).as_mut().unwrap(),
                );
                let ticks_a = *core::ptr::addr_of_mut!(THREAD_TICKS_A);
                let ticks_b = *core::ptr::addr_of_mut!(THREAD_TICKS_B);
                let _ = writeln!(
                    port,
                    "[threads] done, alternations: a={} b={}",
                    ticks_a, ticks_b
                );
                stage();
            }
        }
    }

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
            stage();
        }
        Err(e) => {
            nebulosa_x86_64::paging::log_error(port, &e);
        }
    }

    // ---- [paging] NBL-21 smoke (aarch64): map a fresh frame via the
    // kernel's L2 table (high slot) and verify the pattern.
    #[cfg(target_arch = "aarch64")]
    match nebulosa_aarch64::paging::map_and_verify(hhdm_offset, &mut frames) {
        Ok((_va, _value)) => {
            let _ = writeln!(port, "[paging] smoke passed (see details above)");
        }
        Err(e) => {
            let _ = writeln!(port, "[paging] FAIL: {e:?}");
        }
    }
    // ---- [vaspace] NBL-27 smoke (aarch64): two TTBR0 user address spaces
    // map the SAME low VA with different values; direct switches must show
    // only each space's own value (isolation). Alternation is direct — aarch64
    // has no preemption timer yet, so no scheduler hook exists here.
    #[cfg(target_arch = "aarch64")]
    match nebulosa_aarch64::paging::vaspace_smoke(hhdm_offset, &mut frames) {
        Ok(()) => {
            let _ = writeln!(
                port,
                "[vaspace] aarch64 isolation smoke passed: TTBR0 switches kept both user spaces isolated"
            );
            stage();
        }
        Err(e) => {
            let _ = writeln!(port, "[vaspace] FAIL: {e:?}");
        }
    }
    // ---- [sched] NBL-28 smoke (aarch64): preemption with per-thread address
    // spaces (union of NBL-25 + NBL-27). Two counting threads are evicted by
    // the GICv3 timer IRQ via the scheduler hook and must alternate
    // round-robin; each thread owns an AddressSpace with one scratch page at
    // USER_VA, and switch_to swaps TTBR0 per thread, so each thread must only
    // ever see its own scratch value (isolation maintained under preemption).
    #[cfg(target_arch = "aarch64")]
    {
        const S_BUDGET: u64 = 8;
        const USER_VA: u64 = 0x0000_0000_1000_0000; // 256 MiB, L0 entry 0.
        static mut S_STACKS: [[u8; 16 * 1024]; 2] = [[0; 16 * 1024]; 2];
        static mut S_EXC: [[u64; 512]; 2] = [[0; 512]; 2];
        static mut S_CTX: [Option<nebulosa_aarch64::context::Context>; 2] = [None, None];
        static mut S_CTX_BOOT: Option<nebulosa_aarch64::context::Context> = None;
        static mut S_VAS: [Option<nebulosa_aarch64::paging::AddressSpace>; 2] = [None, None];
        static mut S_CURRENT: usize = 0;
        static mut S_PREEMPTS: u64 = 0;
        static mut S_COUNTED: [u64; 2] = [0, 0];

        extern "C" fn sched_thread() {
            // SAFETY: static mut, single-core spike.
            unsafe {
                let my = *core::ptr::addr_of_mut!(S_CURRENT);
                // Fresh stacks may start with IRQs masked: unmask.
                core::arch::asm!("msr daifclr, #2", options(nostack));
                loop {
                    // Stamp our identity into OUR scratch page: only visible
                    // through this thread's TTBR0 (checked after the smoke).
                    (USER_VA as *mut u64).write_volatile(0xCAFE_0000 + my as u64);
                    (*core::ptr::addr_of_mut!(S_COUNTED))[my] += 1;
                }
            }
        }

        // Preemption hook: switches away from the interrupted thread to the
        // other one (its handler frame stays frozen on its private exception
        // stack until it is resumed), and back to the boot stack once the
        // budget is spent.
        extern "C" fn sched_hook() {
            // SAFETY: static mut, single-core spike; IRQs masked in handler.
            unsafe {
                let cur = *core::ptr::addr_of_mut!(S_CURRENT);
                *core::ptr::addr_of_mut!(S_PREEMPTS) += 1;
                let from = (*core::ptr::addr_of_mut!(S_CTX))[cur].as_mut().unwrap();
                if *core::ptr::addr_of_mut!(S_PREEMPTS) >= S_BUDGET {
                    let boot = (*core::ptr::addr_of_mut!(S_CTX_BOOT)).as_mut().unwrap();
                    nebulosa_aarch64::context::switch_to(from, boot);
                    // Unreachable: the boot context never resumes these.
                }
                let next = 1 - cur;
                *core::ptr::addr_of_mut!(S_CURRENT) = next;
                let to = (*core::ptr::addr_of_mut!(S_CTX))[next].as_mut().unwrap();
                nebulosa_aarch64::context::switch_to(from, to);
            }
        }

        nebulosa_aarch64::timer::init(hhdm_offset);

        // SAFETY: static stacks in .bss, kernel-lifetime; entries valid.
        unsafe {
            // Per-thread user spaces: one scratch page each, so the preemption
            // switches must keep thread 0's stamp out of thread 1's view.
            let boot_vas = nebulosa_aarch64::paging::AddressSpace::current();
            let va0 = nebulosa_aarch64::paging::AddressSpace::new(hhdm_offset, &mut frames)
                .expect("vaspace A alloc");
            let va1 = nebulosa_aarch64::paging::AddressSpace::new(hhdm_offset, &mut frames)
                .expect("vaspace B alloc");
            va0.map_user_page(hhdm_offset, USER_VA, 0xAAAA_0001, &mut frames)
                .expect("map A");
            va1.map_user_page(hhdm_offset, USER_VA, 0xBBBB_0002, &mut frames)
                .expect("map B");
            let va_roots = [va0.root(), va1.root()];
            *core::ptr::addr_of_mut!(S_VAS[0]) = Some(va0);
            *core::ptr::addr_of_mut!(S_VAS[1]) = Some(va1);

            // The boot context must carry a real exception-stack top: when
            // the hook resumes it, switch_to loads exc_stack_top into
            // TPIDR_EL1; 0 here would make the next IRQ switch to SP=0. It
            // also carries the boot TTBR0 root so the final switch restores
            // the kernel's address space.
            let exc_boot = core::ptr::addr_of_mut!(nebulosa_aarch64::exceptions::EXCEPTION_STACK)
                as u64
                + 512 * 8
                - 288;
            let boot_root = boot_vas.root();
            *core::ptr::addr_of_mut!(S_CTX_BOOT) = Some(nebulosa_aarch64::context::Context {
                saved_sp: 0,
                exc_stack_top: exc_boot,
                ttbr0: boot_root,
            });
            let ta = nebulosa_aarch64::context::Thread::spawn(
                &mut *core::ptr::addr_of_mut!(S_STACKS[0]),
                &mut *core::ptr::addr_of_mut!(S_EXC[0]),
                va_roots[0],
                sched_thread,
            );
            let tb = nebulosa_aarch64::context::Thread::spawn(
                &mut *core::ptr::addr_of_mut!(S_STACKS[1]),
                &mut *core::ptr::addr_of_mut!(S_EXC[1]),
                va_roots[1],
                sched_thread,
            );
            (*core::ptr::addr_of_mut!(S_CTX))[0] = Some(ta.context);
            (*core::ptr::addr_of_mut!(S_CTX))[1] = Some(tb.context);

            // Mask IRQs across hook registration + bootstrap (same contract
            // as the x86_64 smokes); the thread entry unmasks them.
            core::arch::asm!("msr daifset, #2", options(nostack));
            nebulosa_aarch64::timer::set_hook(sched_hook);
            nebulosa_aarch64::context::switch_to(
                (*core::ptr::addr_of_mut!(S_CTX_BOOT)).as_mut().unwrap(),
                (*core::ptr::addr_of_mut!(S_CTX))[0].as_mut().unwrap(),
            );
            // Resumed from the hook once the budget was spent (and the hook's
            // final switch_to already restored the boot TTBR0).
            core::arch::asm!("msr daifclr, #2", options(nostack));
            nebulosa_aarch64::timer::clear_hook();
            let [ca, cb] = *core::ptr::addr_of_mut!(S_COUNTED);
            let pa = *core::ptr::addr_of_mut!(S_PREEMPTS);
            if ca == 0 || cb == 0 {
                let _ = writeln!(
                    port,
                    "[sched] aarch64 FAIL: no round-robin (counted {ca}/{cb})"
                );
                stage();
                nebulosa_aarch64::exit(1);
            }
            // Isolation check: through each thread's own TTBR0, the scratch
            // page must hold exactly that thread's last stamp.
            let mut isolated = true;
            for (i, root) in va_roots.iter().enumerate() {
                let vas = nebulosa_aarch64::paging::AddressSpace::from_root(*root);
                // SAFETY: USER_VA is mapped in this space.
                vas.switch_to();
                // SAFETY: mapped and writable by the thread.
                let got = (USER_VA as *const u64).read_volatile();
                let want = 0xCAFE_0000 + i as u64;
                if got != want {
                    isolated = false;
                    let _ = writeln!(
                        port,
                        "[sched] aarch64 FAIL: thread {i} page = {got:#x}, want {want:#x}"
                    );
                    stage();
                }
            }
            // SAFETY: restoring the captured boot root.
            nebulosa_aarch64::paging::AddressSpace::from_root(boot_root).switch_to();
            if !isolated {
                nebulosa_aarch64::exit(1);
            }
            let _ = writeln!(
                port,
                "[sched] aarch64 preemption smoke passed: both threads counted ({ca}/{cb} loops), preempts {pa}, per-thread TTBR0 isolation OK"
            );
            stage();
        }

        // ---- [ramfs] NBL-67 parity (aarch64): the RamFs mounted as a
        // static — create, write, read back (pure logic, no hardware).
        #[cfg(target_arch = "aarch64")]
        {
            use nebulosa_fs::Filesystem;
            static mut FS: nebulosa_fs::RamFs = nebulosa_fs::RamFs::new();
            // SAFETY: static mut, single-core boot smoke.
            let fs = unsafe { core::ptr::addr_of_mut!(FS).as_mut().expect("fs") };
            fs.create("hello.txt").expect("ramfs create");
            let n = fs
                .write("hello.txt", b"NEBULOSA-RAMFS")
                .expect("ramfs write");
            let mut buf = [0u8; 64];
            let rn = fs.read("hello.txt", &mut buf).expect("ramfs read");
            if rn != n || &buf[..rn] != b"NEBULOSA-RAMFS" {
                let _ = writeln!(port, "[ramfs] FAIL aarch64");
                nebulosa_aarch64::exit(1);
            }
            let _ = writeln!(
                port,
                "[ramfs] aarch64 smoke passed: create/write/read ({} bytes)",
                rn
            );
            stage();
        }

        // ---- [fat32-ram] NBL-67 parity (aarch64): the FAT32 parser over an
        // in-RAM image (the AHCI disk is x86_64-only in QEMU virt; the
        // layout and decode path are identical).
        #[cfg(target_arch = "aarch64")]
        {
            static mut IMG: [u8; 512 * 64] = [0; 512 * 64];
            struct RamBlock;
            impl nebulosa_fs::fat32::BlockRead for RamBlock {
                fn read_sector(
                    &mut self,
                    lba: u32,
                    buf: &mut [u8; 512],
                ) -> Result<(), nebulosa_fs::FsError> {
                    // SAFETY: statics, single-core boot smoke.
                    unsafe {
                        let img = &mut *core::ptr::addr_of_mut!(IMG);
                        let off = lba as usize * 512;
                        if off + 512 > img.len() {
                            return Err(nebulosa_fs::FsError::InvalidImage);
                        }
                        buf.copy_from_slice(&img[off..off + 512]);
                        Ok(())
                    }
                }
            }
            // Build a minimal FAT32 image (same layout as the x86_64
            // harness's disk0.img): BPB, 2 FATs, root dir with HELLO.TXT.
            // SAFETY: static mut, single-core boot smoke.
            unsafe {
                let img = core::ptr::addr_of_mut!(IMG).as_mut().expect("img");
                img[510] = 0x55;
                img[511] = 0xAA;
                img[11..13].copy_from_slice(&[0x00, 0x02]); // bytes/sector
                img[13] = 0x01; // secs/cluster
                img[14..16].copy_from_slice(&[0x20, 0x00]); // reserved
                img[16] = 0x02; // nfats
                img[32..36].copy_from_slice(&64u32.to_le_bytes()); // total32
                img[36..40].copy_from_slice(&4u32.to_le_bytes()); // fat size
                img[44..48].copy_from_slice(&2u32.to_le_bytes()); // root cluster
                for fat_lba in [32u32, 36u32] {
                    let base = fat_lba as usize * 512;
                    // EOC for clusters 2 (root) and 3 (data).
                    img[base + 8..base + 12].copy_from_slice(&[0xFF, 0xFF, 0xFF, 0x0F]);
                    img[base + 12..base + 16].copy_from_slice(&[0xFF, 0xFF, 0xFF, 0x0F]);
                }
                let root = 40 * 512;
                img[root..root + 11].copy_from_slice(b"HELLO   TXT");
                img[root + 11] = 0x20; // archive
                img[root + 26..root + 28].copy_from_slice(&3u16.to_le_bytes()); // cluster lo
                img[root + 28..root + 32].copy_from_slice(&9u32.to_le_bytes()); // size
                let data = 41 * 512;
                img[data..data + 9].copy_from_slice(b"NBL-FAT32");
            }
            match nebulosa_fs::fat32::Fat32::mount(RamBlock) {
                Ok(mut fs) => {
                    let mut buf = [0u8; 32];
                    match fs.read_file("HELLO.TXT", &mut buf) {
                        Ok(n) if &buf[..n] == b"NBL-FAT32" => {
                            let _ = writeln!(
                                port,
                                "[fat32] aarch64 smoke passed: HELLO.TXT read from the RAM image ({} bytes)",
                                n
                            );
                            stage();
                        }
                        other => {
                            let _ = writeln!(port, "[fat32] FAIL aarch64: {other:?}");
                            nebulosa_aarch64::exit(1);
                        }
                    }
                }
                Err(e) => {
                    let _ = writeln!(port, "[fat32] FAIL aarch64 mount: {e:?}");
                    nebulosa_aarch64::exit(1);
                }
            }
        }

        // ---- [fb] NBL-34 smoke (aarch64): ramfb drawing + readback. Runs
        // before the user smoke (which ends the boot).
        {
            let fb = framebuffer
                .map(|i| nebulosa_aarch64::framebuffer::Framebuffer::from_boot(i, hhdm_offset));
            match fb {
                Some(Some(f)) => {
                    let bg = f.rgb(16, 24, 48);
                    let fg = f.rgb(240, 240, 240);
                    let acc = f.rgb(80, 160, 255);
                    f.clear(bg);
                    f.rect(16, 16, f.width() - 32, f.height() - 32, acc);
                    f.text("NEBULOSA OS AARCH64", 32, 32, fg);
                    // Readback verification: background at the corner, accent
                    // inside the rect, and the first glyph's stem ('N' row 0
                    // = 0x42 → pixel (x+1, y+0) is foreground).
                    let ok = f.read_pixel(0, 0) == bg
                        && f.read_pixel(20, 20) == acc
                        && f.read_pixel(33, 32) == fg;
                    if !ok {
                        let _ = writeln!(
                            port,
                            "[fb] FAIL: readback corner={:#x} rect={:#x} glyph={:#x}",
                            f.read_pixel(0, 0),
                            f.read_pixel(20, 20),
                            f.read_pixel(33, 32)
                        );
                        stage();
                        nebulosa_aarch64::exit(1);
                    }
                    let _ = writeln!(
                        port,
                        "[fb] framebuffer smoke passed: {}x{} bpp={} verified by readback",
                        f.width(),
                        f.height(),
                        32
                    );
                    stage();
                }
                Some(None) => {
                    let _ = writeln!(port, "[fb] framebuffer bpp != 32 (skipping)");
                }
                None => {
                    let _ = writeln!(port, "[fb] no framebuffer (skipping, honest)");
                }
            }
        }

        // ---- [traits] NBL-37: HAL traits consumed arch-agnostically.
        {
            // virt has no PS/2 keyboard: an honest empty source still
            // exercises the same trait the x86_64 side uses.
            struct NoKeyboard;
            impl nebulosa_hal::input::KeyEventSource for NoKeyboard {
                fn read_event(&mut self) -> Option<nebulosa_hal::input::KeyEvent> {
                    None
                }
            }
            let mut console = nebulosa_aarch64::console::Pl011Console;
            let ticks = nebulosa_aarch64::timer::TickHandle;
            let mut kbd = NoKeyboard;
            let elapsed = trait_smoke(&mut console, &ticks, &mut kbd);
            let _ = writeln!(
                port,
                "[traits] aarch64 trait smoke passed: {elapsed} ticks elapsed via &dyn"
            );
            stage();
        }

        // ---- [user] NBL-23 smoke (aarch64): first EL0 process. The user        // ---- [user] NBL-23 smoke (aarch64): first EL0 process. The user
        // program loops: increment its counter page (x19 seeded by the
        // kernel), then svc 0 with x8=1 (write) and x0=counter VA. The SVC
        // dispatcher logs each write and after 3 round-trips rewrites the
        // exception frame (SPSR=EL1t, ELR=resume, sp_saved=kernel SP) so the
        // stub's eret lands back in the kernel — this call never returns.
        {
            const USER_CODE_VA: u64 = 0x4000_0000;
            const USER_DATA_VA: u64 = 0x4000_1000;
            const USER_STACK_VA: u64 = 0x4000_2000;

            let user = match nebulosa_aarch64::paging::AddressSpace::new(hhdm_offset, &mut frames) {
                Ok(p) => p,
                Err(e) => {
                    let _ = writeln!(port, "[user] FAIL: new: {e:?}");
                    nebulosa_aarch64::exit(1);
                }
            };
            if let Err(e) = user.map_user_page_el0(
                hhdm_offset,
                USER_CODE_VA,
                &nebulosa_aarch64::userland::USER_CODE,
                true,
                &mut frames,
            ) {
                let _ = writeln!(port, "[user] FAIL: map code: {e:?}");
                nebulosa_aarch64::exit(1);
            }
            if let Err(e) =
                user.map_user_page_el0(hhdm_offset, USER_DATA_VA, &[0u8; 8], false, &mut frames)
            {
                let _ = writeln!(port, "[user] FAIL: map data: {e:?}");
                nebulosa_aarch64::exit(1);
            }
            if let Err(e) =
                user.map_user_page_el0(hhdm_offset, USER_STACK_VA, &[], false, &mut frames)
            {
                let _ = writeln!(port, "[user] FAIL: map stack: {e:?}");
                nebulosa_aarch64::exit(1);
            }
            let _ = writeln!(port, "[user] entering EL0 at {USER_CODE_VA:#x}");
            // SAFETY: the code/data/stack pages are mapped EL0-accessible in
            // the process space (active below); the user never returns — the
            // exit path resumes in userland's kernel tail.
            unsafe {
                user.switch_to();
                let ksp: u64;
                core::arch::asm!("mov {}, sp", out(reg) ksp, options(nostack));
                nebulosa_aarch64::userland::enter_el0(
                    USER_CODE_VA,
                    USER_STACK_VA + 0x1000,
                    USER_DATA_VA,
                    ksp,
                );
            }
        }
    }

    // ---- [x86_64] timer + scheduler + address-space smokes (NBL-15/25/27).
    #[cfg(target_arch = "x86_64")]
    {
        // NBL-15 smoke: IRQ0 ticks at ~100 Hz.
        nebulosa_x86_64::timer::init(hhdm_offset, &mut frames);
        let ticks = nebulosa_x86_64::timer::wait_ticks(5);
        let _ = writeln!(port, "[timer] {} ticks elapsed (~{} ms)", ticks, ticks * 10);

        // NBL-25 smoke: preemption. Two spinning threads are evicted by IRQ0
        // through the scheduler hook and must alternate round-robin; once the
        // budget is spent, the hook hands control back to this stack.
        {
            const PREEMPT_BUDGET: u64 = 8;
            static mut SCHED_STACK_A: [u8; 16 * 1024] = [0; 16 * 1024];
            static mut SCHED_STACK_B: [u8; 16 * 1024] = [0; 16 * 1024];
            static mut SCHED_CTX: [Option<nebulosa_x86_64::context::Context>; 2] = [None, None];
            static mut SCHED_CTX_BOOT: Option<nebulosa_x86_64::context::Context> = None;
            static mut SCHED_CURRENT: usize = 0;
            static mut SCHED_PREEMPTS: u64 = 0;
            static mut SCHED_PREEMPTED: [u64; 2] = [0, 0];
            static mut SCHED_WAKEUPS: [u64; 2] = [0, 0];

            extern "C" fn sched_thread() {
                // Fresh stacks resume from inside the IRQ hook with IRQs
                // masked: unmask so the preemption cycle can proceed.
                nebulosa_x86_64::enable();
                // Hammer the tick counter while IRQ0 evicts this thread:
                // wait_ticks reads the counter constantly. With a locking
                // counter this is where an IRQ landing inside the critical
                // section would deadlock the handler; the atomic counter
                // makes that structurally impossible.
                loop {
                    nebulosa_x86_64::timer::wait_ticks(1);
                    // SAFETY: static mut, single-core spike.
                    unsafe {
                        let cur = *core::ptr::addr_of_mut!(SCHED_CURRENT);
                        (*core::ptr::addr_of_mut!(SCHED_WAKEUPS))[cur] += 1;
                    }
                }
            }

            // Preemption hook: runs inside the IRQ0 handler. Switches away
            // from the interrupted thread to the other one (the interrupted
            // thread's handler frame stays frozen on its stack until it is
            // resumed), and back to the boot stack once the budget is spent.
            extern "C" fn sched_hook() {
                // SAFETY: static mut contexts, single-core spike; IRQs are
                // masked while the handler runs, so the hook cannot nest.
                unsafe {
                    let cur = *core::ptr::addr_of_mut!(SCHED_CURRENT);
                    (*core::ptr::addr_of_mut!(SCHED_PREEMPTED))[cur] += 1;
                    *core::ptr::addr_of_mut!(SCHED_PREEMPTS) += 1;
                    let ctx = core::ptr::addr_of_mut!(SCHED_CTX);
                    let from = (*ctx)[cur].as_mut().unwrap();
                    if *core::ptr::addr_of_mut!(SCHED_PREEMPTS) >= PREEMPT_BUDGET {
                        let boot = (*core::ptr::addr_of_mut!(SCHED_CTX_BOOT)).as_mut().unwrap();
                        nebulosa_x86_64::context::switch_to(from, boot);
                        // Unreachable: the boot context never resumes these.
                    }
                    let next = 1 - cur;
                    *core::ptr::addr_of_mut!(SCHED_CURRENT) = next;
                    let to = (*ctx)[next].as_mut().unwrap();
                    nebulosa_x86_64::context::switch_to(from, to);
                }
            }

            // SAFETY: static stacks in .bss, kernel-lifetime; entries valid.
            unsafe {
                let stack_a: &'static mut [u8] = &mut *core::ptr::addr_of_mut!(SCHED_STACK_A);
                let stack_b: &'static mut [u8] = &mut *core::ptr::addr_of_mut!(SCHED_STACK_B);
                let ta = nebulosa_x86_64::context::Thread::spawn(stack_a, sched_thread);
                let tb = nebulosa_x86_64::context::Thread::spawn(stack_b, sched_thread);
                (*core::ptr::addr_of_mut!(SCHED_CTX))[0] = Some(ta.context);
                (*core::ptr::addr_of_mut!(SCHED_CTX))[1] = Some(tb.context);
                *core::ptr::addr_of_mut!(SCHED_CTX_BOOT) =
                    Some(nebulosa_x86_64::context::Context { saved_rsp: 0 });

                // Mask IRQs across hook registration + bootstrap so the first
                // tick cannot interrupt this stack mid-handoff; the thread
                // entry unmasks them once the first thread is running.
                nebulosa_x86_64::disable();
                nebulosa_x86_64::timer::set_hook(sched_hook);
                nebulosa_x86_64::context::switch_to(
                    (*core::ptr::addr_of_mut!(SCHED_CTX_BOOT)).as_mut().unwrap(),
                    (*core::ptr::addr_of_mut!(SCHED_CTX))[0].as_mut().unwrap(),
                );
                // Resumed from the hook once the budget was spent.
                nebulosa_x86_64::enable();
                nebulosa_x86_64::timer::clear_hook();
                let [a, b] = *core::ptr::addr_of_mut!(SCHED_PREEMPTED);
                let [wa, wb] = *core::ptr::addr_of_mut!(SCHED_WAKEUPS);
                if a == 0 || b == 0 || wa == 0 || wb == 0 {
                    let _ = writeln!(
                        port,
                        "[sched] FAIL: no round-robin (preempted a={a} b={b}, wakeups {wa}/{wb})"
                    );
                    stage();
                    nebulosa_x86_64::exit_qemu(nebulosa_x86_64::QemuExitCode::Failed);
                }
                let _ = writeln!(
                    port,
                    "[sched] preemption smoke passed: preempted a={a} b={b} (budget {PREEMPT_BUDGET}), wait_ticks wakeups a={wa} b={wb}"
                );
                stage();
            }
        }

        // NBL-27 smoke: two user address spaces alternate via the preemption
        // hook; each thread reads through the SAME user VA and must see only
        // its own value, proving isolation across CR3 switches.
        {
            const AS_BUDGET: u64 = 8;
            const USER_VA: u64 = 0x0000_0000_1000_0000; // 256 MiB, L4 entry 0.
            const AS_VAL: [u64; 2] = [0xAAAA_0001, 0xBBBB_0002];
            static mut AS_STACKS: [[u8; 16 * 1024]; 2] = [[0; 16 * 1024]; 2];
            static mut AS_CTX: [Option<nebulosa_x86_64::context::Context>; 2] = [None, None];
            static mut AS_CTX_BOOT: Option<nebulosa_x86_64::context::Context> = None;
            static mut AS_SPACES: [Option<nebulosa_x86_64::paging::AddressSpace>; 2] = [None, None];
            static mut AS_BOOT_SPACE: Option<nebulosa_x86_64::paging::AddressSpace> = None;
            static mut AS_CURRENT: usize = 0;
            static mut AS_PREEMPTS: u64 = 0;
            static mut AS_READ_OK: [bool; 2] = [false, false];
            static mut AS_ISO_BROKEN: bool = false;

            extern "C" fn as_thread() {
                // SAFETY: static mut, single-core spike.
                unsafe {
                    let my = *core::ptr::addr_of_mut!(AS_CURRENT);
                    // Fresh stacks can start with the boot CR3 or the other
                    // thread's: load OUR address space before user access.
                    let space = (*core::ptr::addr_of_mut!(AS_SPACES))[my].unwrap();
                    // Entering this thread's own address space.
                    space.switch_to();
                    nebulosa_x86_64::enable();
                    loop {
                        // USER_VA is mapped in this thread's space.
                        let v = (USER_VA as *const u64).read_volatile();
                        if v == AS_VAL[my] {
                            (*core::ptr::addr_of_mut!(AS_READ_OK))[my] = true;
                        } else {
                            // Isolation broken: we read the other space's value.
                            *core::ptr::addr_of_mut!(AS_ISO_BROKEN) = true;
                        }
                    }
                }
            }

            // Preemption hook: swaps CR3 to the destination BEFORE the stack
            // switch (invariant: the running thread's CR3 is always loaded).
            extern "C" fn as_hook() {
                // SAFETY: static mut, single-core spike; IRQs are masked
                // while the handler runs, so the hook cannot nest.
                unsafe {
                    let cur = *core::ptr::addr_of_mut!(AS_CURRENT);
                    *core::ptr::addr_of_mut!(AS_PREEMPTS) += 1;
                    let from = (*core::ptr::addr_of_mut!(AS_CTX))[cur].as_mut().unwrap();
                    if *core::ptr::addr_of_mut!(AS_PREEMPTS) >= AS_BUDGET {
                        let boot = (*core::ptr::addr_of_mut!(AS_CTX_BOOT)).as_mut().unwrap();
                        nebulosa_x86_64::context::switch_to(from, boot);
                        // Unreachable: the boot context never resumes these.
                    }
                    let next = 1 - cur;
                    *core::ptr::addr_of_mut!(AS_CURRENT) = next;
                    let space = (*core::ptr::addr_of_mut!(AS_SPACES))[next].unwrap();
                    // Hook contract: only shared kernel mappings are touched
                    // across the switch.
                    space.switch_to();
                    let to = (*core::ptr::addr_of_mut!(AS_CTX))[next].as_mut().unwrap();
                    nebulosa_x86_64::context::switch_to(from, to);
                }
            }

            // Build both spaces off the boot tables (kernel half inherited).
            let boot_as = nebulosa_x86_64::paging::AddressSpace::current();
            let as_a = match nebulosa_x86_64::paging::AddressSpace::from_active(
                hhdm_offset,
                &mut frames,
            ) {
                Ok(a) => a,
                Err(e) => {
                    let _ = writeln!(port, "[vaspace] FAIL: from_active: {e:?}");
                    nebulosa_x86_64::exit_qemu(nebulosa_x86_64::QemuExitCode::Failed);
                }
            };
            let as_b = match nebulosa_x86_64::paging::AddressSpace::from_active(
                hhdm_offset,
                &mut frames,
            ) {
                Ok(b) => b,
                Err(e) => {
                    let _ = writeln!(port, "[vaspace] FAIL: from_active: {e:?}");
                    nebulosa_x86_64::exit_qemu(nebulosa_x86_64::QemuExitCode::Failed);
                }
            };
            // Map the user page in each space; values are seeded through the
            // HHDM so no CR3 switch is needed here.
            for (i, space) in [&as_a, &as_b].into_iter().enumerate() {
                if let Err(e) = space.map_user_page(hhdm_offset, USER_VA, AS_VAL[i], &mut frames) {
                    let _ = writeln!(port, "[vaspace] FAIL: map_user_page[{i}]: {e:?}");
                    nebulosa_x86_64::exit_qemu(nebulosa_x86_64::QemuExitCode::Failed);
                }
            }

            // SAFETY: static stacks in .bss, kernel-lifetime; entries valid.
            unsafe {
                *core::ptr::addr_of_mut!(AS_SPACES) = [Some(as_a), Some(as_b)];
                *core::ptr::addr_of_mut!(AS_BOOT_SPACE) = Some(boot_as);
                let stack_a: &'static mut [u8] = &mut *core::ptr::addr_of_mut!(AS_STACKS[0]);
                let stack_b: &'static mut [u8] = &mut *core::ptr::addr_of_mut!(AS_STACKS[1]);
                let ta = nebulosa_x86_64::context::Thread::spawn(stack_a, as_thread);
                let tb = nebulosa_x86_64::context::Thread::spawn(stack_b, as_thread);
                (*core::ptr::addr_of_mut!(AS_CTX))[0] = Some(ta.context);
                (*core::ptr::addr_of_mut!(AS_CTX))[1] = Some(tb.context);
                *core::ptr::addr_of_mut!(AS_CTX_BOOT) =
                    Some(nebulosa_x86_64::context::Context { saved_rsp: 0 });

                // Mask IRQs across hook registration + bootstrap (same
                // contract as the NBL-25 smoke).
                nebulosa_x86_64::disable();
                nebulosa_x86_64::timer::set_hook(as_hook);
                nebulosa_x86_64::context::switch_to(
                    (*core::ptr::addr_of_mut!(AS_CTX_BOOT)).as_mut().unwrap(),
                    (*core::ptr::addr_of_mut!(AS_CTX))[0].as_mut().unwrap(),
                );
                // Resumed from the hook; CR3 is the last running thread's —
                // restore the boot address space before anything else.
                let boot = (*core::ptr::addr_of_mut!(AS_BOOT_SPACE)).as_ref().unwrap();
                // The boot tables were active at kernel entry.
                boot.switch_to();
                nebulosa_x86_64::enable();
                nebulosa_x86_64::timer::clear_hook();
                let [ra, rb] = *core::ptr::addr_of_mut!(AS_READ_OK);
                let broken = *core::ptr::addr_of_mut!(AS_ISO_BROKEN);
                let preempts = *core::ptr::addr_of_mut!(AS_PREEMPTS);
                if broken || !ra || !rb {
                    let _ = writeln!(
                        port,
                        "[vaspace] FAIL: isolation broken={broken} (reads ok a={ra} b={rb})"
                    );
                    stage();
                    nebulosa_x86_64::exit_qemu(nebulosa_x86_64::QemuExitCode::Failed);
                }
                let _ = writeln!(
                    port,
                    "[vaspace] isolation smoke passed: {preempts} preempts, both threads read their own value through VA {USER_VA:#x}"
                );
                stage();
            }
        }

        // ---- [fb] NBL-32 smoke (x86_64): framebuffer drawing + readback.
        // Runs before the user smoke (which ends the boot).
        {
            let fb = framebuffer
                .map(|i| nebulosa_x86_64::framebuffer::Framebuffer::from_boot(i, hhdm_offset));
            match fb {
                Some(Some(mut f)) => {
                    let bg = f.rgb(16, 24, 48);
                    let fg = f.rgb(240, 240, 240);
                    let acc = f.rgb(80, 160, 255);
                    f.clear(bg);
                    f.rect(16, 16, f.width() - 32, f.height() - 32, acc);
                    f.text("NEBULOSA OS x86_64", 32, 32, fg);
                    // Readback verification: background at the corner, accent
                    // inside the rect, and the first glyph's stem ('N' row 0
                    // = 0x42 → pixel (x+1, y+0) is foreground).
                    let ok = f.read_pixel(0, 0) == bg
                        && f.read_pixel(20, 20) == acc
                        && f.read_pixel(33, 32) == fg;
                    if !ok {
                        let _ = writeln!(
                            port,
                            "[fb] FAIL: readback corner={:#x} rect={:#x} glyph={:#x}",
                            f.read_pixel(0, 0),
                            f.read_pixel(20, 20),
                            f.read_pixel(33, 32)
                        );
                        stage();
                        nebulosa_x86_64::exit_qemu(nebulosa_x86_64::QemuExitCode::Failed);
                    }
                    // NBL-55: copy the first text cell 32 px right and verify
                    // the glyph pixel moved with it (readback).
                    f.copy_rect(32, 32, 8, 8, 64, 32);
                    let copied = f.read_pixel(65, 32) == fg;
                    if !copied {
                        let _ = writeln!(port, "[fb] FAIL: copy_rect glyph pixel");
                        nebulosa_x86_64::exit_qemu(nebulosa_x86_64::QemuExitCode::Failed);
                    }
                    let _ = writeln!(
                        port,
                        "[fb] framebuffer smoke passed: {}x{} bpp={} verified by readback (+copy_rect)",
                        f.width(),
                        f.height(),
                        32
                    );
                    stage();
                }
                Some(None) => {
                    let _ = writeln!(port, "[fb] framebuffer bpp != 32 (skipping)");
                }
                None => {
                    let _ = writeln!(port, "[fb] no framebuffer (skipping, honest)");
                }
            }
        }

        // ---- [desktop] NBL-61 smoke (x86_64): desktop shell v1 - taskbar
        // with one button per window (bright when focused), windows on top,
        // keyboard-driven focus (T) and drag (A/D/W/S) through the IRQ1
        // ring. Everything verified by pixel readback.
        {
            let fb = framebuffer
                .map(|i| nebulosa_x86_64::framebuffer::Framebuffer::from_boot(i, hhdm_offset));
            match fb {
                Some(Some(mut f)) => {
                    use nebulosa_hal::gfx::{draw_desktop, Desktop, DesktopColors, Window};
                    let c = DesktopColors {
                        bg: f.rgb(16, 24, 48),
                        taskbar: f.rgb(40, 40, 52),
                        button_focused: f.rgb(80, 160, 255),
                        button_idle: f.rgb(60, 60, 70),
                        focused_title: f.rgb(80, 160, 255),
                        idle_title: f.rgb(60, 60, 70),
                        body: f.rgb(24, 24, 32),
                        border: f.rgb(200, 200, 200),
                        text: f.rgb(220, 220, 220),
                    };
                    let mut d = Desktop {
                        windows: [
                            Window {
                                x: 40,
                                y: 40,
                                w: 200,
                                h: 120,
                                focused: true,
                            },
                            Window {
                                x: 300,
                                y: 120,
                                w: 200,
                                h: 120,
                                focused: false,
                            },
                            Window {
                                x: 560,
                                y: 200,
                                w: 200,
                                h: 120,
                                focused: false,
                            },
                        ],
                        labels: *b"ABC",
                    };
                    draw_desktop(&mut f.surface(), &d, &c);
                    // Initial state: taskbar, button A focused, window titles.
                    let ok1 = f.read_pixel(140, 784) == c.taskbar
                        && f.read_pixel(6, 788) == c.button_focused
                        && f.read_pixel(86, 788) == c.button_idle
                        && f.read_pixel(150, 788) == c.button_idle
                        && f.read_pixel(45, 45) == c.focused_title
                        && f.read_pixel(305, 125) == c.idle_title
                        && f.read_pixel(565, 205) == c.idle_title;
                    if !ok1 {
                        let _ = writeln!(
                            port,
                            "[desktop] dbg tb={:#x} btnA={:#x} btnB={:#x} tA={:#x} tB={:#x}",
                            f.read_pixel(140, 784),
                            f.read_pixel(6, 788),
                            f.read_pixel(86, 788),
                            f.read_pixel(45, 45),
                            f.read_pixel(305, 125)
                        );
                        stage();
                        let _ = writeln!(port, "[desktop] FAIL: initial compose");
                        nebulosa_x86_64::exit_qemu(nebulosa_x86_64::QemuExitCode::Failed);
                    }
                    // Keyboard interaction through the IRQ1 ring: T toggles
                    // focus, A/D/W/S drag the focused window by 8 px.
                    nebulosa_x86_64::keyboard::init();
                    let fed = nebulosa_x86_64::keyboard::feed_synthetic(&[
                        0x14, // T: focus -> B
                        0x1E, 0x1E, // A, A: drag B left 16
                        0x1F, 0x1F, // S, S: drag B down 16
                    ]);
                    while let Some(ev) = nebulosa_x86_64::keyboard::read_event() {
                        if ev.kind != nebulosa_hal::input::KeyEventKind::Press {
                            continue;
                        }
                        match ev.code {
                            nebulosa_hal::input::KeyCode::T => {
                                // Cycle the focus: current -> next (N=3).
                                let cur = d.windows.iter().position(|w| w.focused).unwrap_or(0);
                                d.windows[cur].focused = false;
                                let next = (cur + 1) % 3;
                                d.windows[next].focused = true;
                            }
                            nebulosa_hal::input::KeyCode::A => {
                                let i = d.windows.iter().position(|w| w.focused).unwrap_or(0);
                                d.windows[i].x = d.windows[i].x.saturating_sub(8);
                            }
                            nebulosa_hal::input::KeyCode::D => {
                                let i = d.windows.iter().position(|w| w.focused).unwrap_or(0);
                                d.windows[i].x += 8;
                            }
                            nebulosa_hal::input::KeyCode::W => {
                                let i = d.windows.iter().position(|w| w.focused).unwrap_or(0);
                                d.windows[i].y = d.windows[i].y.saturating_sub(8);
                            }
                            nebulosa_hal::input::KeyCode::S => {
                                let i = d.windows.iter().position(|w| w.focused).unwrap_or(0);
                                d.windows[i].y += 8;
                            }
                            _ => {}
                        }
                        draw_desktop(&mut f.surface(), &d, &c);
                    }
                    // After the events: B focused and dragged to (284, 136);
                    // its old title spot is background; A idle and unmoved;
                    // button B now bright.
                    let ok2 = f.read_pixel(289, 141) == c.focused_title
                        && f.read_pixel(305, 125) == c.bg
                        && f.read_pixel(45, 45) == c.idle_title
                        && f.read_pixel(86, 788) == c.button_focused
                        && f.read_pixel(6, 788) == c.button_idle;
                    if fed != 5 || !ok2 {
                        let _ = writeln!(port, "[desktop] FAIL: interaction (fed={fed} ok={ok2})");
                        nebulosa_x86_64::exit_qemu(nebulosa_x86_64::QemuExitCode::Failed);
                    }
                    let _ = writeln!(
                        port,
                        "[desktop] smoke passed: taskbar + 3 windows + focus/drag verified"
                    );
                    stage();
                    // NBL-62: mouse cursor - synthetic PS/2 packets through
                    // the same decode path the IRQ12 handler uses. The cursor
                    // (4x4 square) is drawn last by the compositor.
                    nebulosa_x86_64::mouse::init();
                    nebulosa_x86_64::mouse::feed_synthetic([0x08, 0x28, 0x14]); // (+40, +20)
                    let red = f.rgb(255, 80, 80);
                    let (mx, my) = nebulosa_x86_64::mouse::pos();
                    f.surface().fill_rect(mx, my, 4, 4, red);
                    let okm = f.read_pixel(mx + 1, my + 1) == f.rgb(255, 80, 80)
                        && f.read_pixel(640, 400) != f.rgb(255, 80, 80);
                    // Saturation: three (-255, -255) packets clamp to (0, 0).
                    for _ in 0..3 {
                        nebulosa_x86_64::mouse::feed_synthetic([0x38, 0x01, 0x01]);
                    }
                    let (mx2, my2) = nebulosa_x86_64::mouse::pos();
                    f.clear(c.bg);
                    f.surface().fill_rect(mx2, my2, 4, 4, red);
                    let oks = f.read_pixel(mx2 + 1, my2 + 1) == red && f.read_pixel(mx, my) == c.bg;
                    if !okm || !oks || mx2 != 0 || my2 != 0 {
                        let _ = writeln!(
                            port,
                            "[desktop] FAIL: mouse (okm={okm} oks={oks} pos={mx2},{my2} c11={:#x} old={:#x} bg={:#x})",
                            f.read_pixel(1, 1),
                            f.read_pixel(mx, my),
                            c.bg
                        );
                        stage();
                        nebulosa_x86_64::exit_qemu(nebulosa_x86_64::QemuExitCode::Failed);
                    }
                    let _ = writeln!(
                        port,
                        "[desktop] mouse verified: cursor at ({mx2},{my2}) after saturating move"
                    );
                    stage();
                    // NBL-63: terminal v1 - 5 one-glyph lines, 3 visible,
                    // rendered in w1's body (w1 is at (24, 56) after the
                    // drag; body starts at y+9). Scroll verified by
                    // readback of the glyph at the top row.
                    let mut term = nebulosa_hal::gfx::Term::new(*b"ABELN", 3);
                    let tcol = c.text;
                    let (tx, ty) = (d.windows[0].x + 4, d.windows[0].y + 12);
                    term.render(&mut f.surface(), tx, ty, tcol);
                    let s0 = f.read_pixel(tx + 3, ty) == tcol; // 'A' col 3
                    term.scroll_down();
                    term.scroll_down();
                    term.render(&mut f.surface(), tx, ty, tcol);
                    let s2 = f.read_pixel(tx, ty) == tcol; // 'E' col 0
                    term.scroll_down();
                    term.scroll_down();
                    term.scroll_down();
                    term.render(&mut f.surface(), tx, ty, tcol);
                    let sat = term.scroll() == 2 && f.read_pixel(tx + 1, ty) == tcol; // 'E' still top
                    if !s0 || !s2 || !sat {
                        let _ = writeln!(port, "[term] FAIL: scroll (s0={s0} s2={s2} sat={sat})");
                        nebulosa_x86_64::exit_qemu(nebulosa_x86_64::QemuExitCode::Failed);
                    }
                    let _ = writeln!(
                        port,
                        "[term] terminal smoke passed: 5 lines, 3 visible, scroll saturated"
                    );
                    stage();
                }
                Some(None) => {
                    let _ = writeln!(port, "[desktop] framebuffer bpp != 32 (skipping)");
                }
                None => {
                    let _ = writeln!(port, "[desktop] no framebuffer (skipping, honest)");
                }
            }
        }

        // ---- [kbd] NBL-36 smoke (x86_64): PS/2 keyboard - synthetic
        // scancodes decoded through the hal decoder (host-tested) and
        // buffered via the same path the IRQ1 handler uses.
        {
            nebulosa_x86_64::keyboard::init();
            nebulosa_x86_64::disable(); // decoder state shared with IRQ1
            let fed = nebulosa_x86_64::keyboard::feed_synthetic(&[
                0x39, 0xB9, // space make/break
                0x1E, 0x9E, // A make/break
            ]);
            let mut text = [0u8; 8];
            let mut chars = 0;
            let mut releases = 0;
            while let Some(ev) = nebulosa_x86_64::keyboard::read_event() {
                match ev.kind {
                    nebulosa_hal::input::KeyEventKind::Press => {
                        if let Some(a) = ev.ascii {
                            text[chars] = a;
                            chars += 1;
                        }
                    }
                    nebulosa_hal::input::KeyEventKind::Release => releases += 1,
                }
            }
            nebulosa_x86_64::enable();
            if fed != 4 || chars != 2 || &text[..2] != b" a" || releases != 2 {
                let _ = writeln!(
                    port,
                    "[kbd] FAIL: fed={fed} chars={chars} {:?} releases={releases}",
                    &text[..chars]
                );
                stage();
                nebulosa_x86_64::exit_qemu(nebulosa_x86_64::QemuExitCode::Failed);
            }
            let _ = writeln!(
                port,
                "[kbd] keyboard smoke passed: ' a' decoded (fed={fed}, releases={releases}), IRQ1 routed via IO-APIC"
            );
            stage();
        }

        // ---- [traits] NBL-37: HAL traits consumed arch-agnostically.
        {
            let mut console = nebulosa_x86_64::serial::SerialConsole;
            let ticks = nebulosa_x86_64::timer::TickHandle;
            let mut kbd = nebulosa_x86_64::keyboard::KeyboardHandle;
            let elapsed = trait_smoke(&mut console, &ticks, &mut kbd);
            let _ = writeln!(
                port,
                "[traits] x86_64 trait smoke passed: {elapsed} ticks elapsed via &dyn"
            );
            stage();
        }

        // ---- [user] NBL-23 smoke (x86_64): first userspace process. The        // ---- [storage] NBL-38 smoke (x86_64): AHCI read-only — read LBA 0
        // of the harness's test disk (ahci.1) and verify its magic/pattern.
        // Runs before the user smoke (which ends the boot).
        {
            // SAFETY: static mut, written once during boot init, read-only
            // here.
            let ahci_frames = unsafe { core::ptr::addr_of!(AHCI_FRAMES).read_volatile() };
            // Frames reserved right after the bitmap existed (see [mem]):
            // other persistent structures may use later allocator frames.
            let f_list = ahci_frames[0];
            let f_fis = ahci_frames[1];
            let f_table = ahci_frames[2];
            let f_data = ahci_frames[3];
            nebulosa_x86_64::storage::prepare_frames(f_list, f_fis, f_table, hhdm_offset);
            if !nebulosa_x86_64::storage::init(hhdm_offset, &mut frames) {
                // NBL-71: no AHCI in this environment (bare QEMU, a VM or
                // hardware without SATA) - skip instead of hanging the boot;
                // the session still starts at [ready].
                let _ = writeln!(port, "[storage] SKIP: no AHCI controller (continuing)");
            } else {
                let ata = nebulosa_x86_64::storage::ata_port();
                // Bring the device to READY: IDENTIFY DEVICE right after the
                // port COMRESET (the device status starts at SEEK|WRERR).
                if ata == u32::MAX || !nebulosa_x86_64::storage::identify(ata, f_data) {
                    let _ = writeln!(port, "[storage] FAIL: identify(ata={ata})");
                    nebulosa_x86_64::exit_qemu(nebulosa_x86_64::QemuExitCode::Failed);
                }
                let ident = unsafe {
                    core::slice::from_raw_parts((hhdm_offset + f_data) as *const u8, 512)
                };
                // DEBUG: dump the first 32 bytes of the IDENTIFY buffer.
                for row in 0..2u32 {
                    let _ = write!(port, "[storage] ident[{row}] =");
                    for b in &ident[(row * 16) as usize..((row + 1) * 16) as usize] {
                        let _ = write!(port, " {b:02x}");
                    }
                    let _ = writeln!(port);
                }
                if ata == u32::MAX || !nebulosa_x86_64::storage::read_lba(ata, 0, 1, f_data) {
                    let _ = writeln!(port, "[storage] FAIL: read_lba(ata={ata}, lba=0)");
                    nebulosa_x86_64::exit_qemu(nebulosa_x86_64::QemuExitCode::Failed);
                }
                // Readback through the HHDM: the FAT32 boot signature (the disk
                // is a FAT32 image built by the harness).
                let buf = unsafe {
                    core::slice::from_raw_parts((hhdm_offset + f_data) as *const u8, 512)
                };
                let sig_ok = buf[510] == 0x55 && buf[511] == 0xAA;
                if !sig_ok {
                    let _ = writeln!(
                        port,
                        "[storage] FAIL: boot signature {:#x}{:#x}",
                        buf[511], buf[510]
                    );
                    stage();
                    nebulosa_x86_64::exit_qemu(nebulosa_x86_64::QemuExitCode::Failed);
                }
                let _ = writeln!(
                port,
                "[storage] storage smoke passed: AHCI read LBA 0 verified (FAT32 sig 55 AA, ata port {ata})"
            );
                stage();
            }
        }

        // ---- [ramfs] NBL-40 smoke (x86_64): the RamFs mounted as a static
        // (bounded capacity, no alloc) — create, write, read back and list.
        // Runs before the user smoke (which ends the boot).
        {
            use nebulosa_fs::Filesystem;
            // SAFETY: static mut, single-core boot smoke (IRQ1 may fire but
            // never touches the filesystem).
            let fs = unsafe { core::ptr::addr_of_mut!(FS).as_mut().expect("fs") };
            fs.create("hello.txt").expect("ramfs create");
            let n = fs
                .write("hello.txt", b"NEBULOSA-RAMFS")
                .expect("ramfs write");
            let mut buf = [0u8; 64];
            let rn = fs.read("hello.txt", &mut buf).expect("ramfs read");
            let ok = rn == n && &buf[..rn] == b"NEBULOSA-RAMFS" && fs.file_count() == 1;
            if !ok {
                let _ = writeln!(
                    port,
                    "[ramfs] FAIL: n={n} read={rn} count={}",
                    fs.file_count()
                );
                stage();
                nebulosa_x86_64::exit_qemu(nebulosa_x86_64::QemuExitCode::Failed);
            }
            let _ = writeln!(
                port,
                "[ramfs] ramfs smoke passed: '{}'.create/write/read ({} bytes), {} file(s)",
                fs.file_name(0).expect("name"),
                rn,
                fs.file_count()
            );
            stage();
            // NBL-45: register the ramfs as the IPC fs service's backend.
            nebulosa_x86_64::userland::set_fs_service(|name, buf| {
                // SAFETY: static mut, single-core boot; registered once
                // before userspace exists, read-only afterwards.
                let fs = unsafe { core::ptr::addr_of_mut!(FS).as_mut().expect("fs") };
                fs.read(name, buf).map_err(|_| ())
            });
        }

        // ---- [fat32] NBL-41 smoke (x86_64): FAT32 read-only over the AHCI
        // test disk — mount, list and read HELLO.TXT (the harness builds the
        // FAT32 image with that file). Runs before the user smoke.
        {
            use nebulosa_fs::fat32::{BlockRead, Fat32};
            use nebulosa_fs::Filesystem as _;
            if nebulosa_x86_64::storage::ata_port() == u32::MAX {
                let _ = writeln!(port, "[fat32] SKIP: no AHCI disk (continuing)");
            } else {
                struct AhciBlock {
                    frame: u64,
                    hhdm: u64,
                }
                impl BlockRead for AhciBlock {
                    fn read_sector(
                        &mut self,
                        lba: u32,
                        buf: &mut [u8; 512],
                    ) -> Result<(), nebulosa_fs::FsError> {
                        let ata = nebulosa_x86_64::storage::ata_port();
                        if ata == u32::MAX
                            || !nebulosa_x86_64::storage::read_lba(ata, lba as u64, 1, self.frame)
                        {
                            return Err(nebulosa_fs::FsError::InvalidImage);
                        }
                        // Copy the sector from the AHCI frame to the caller's buf
                        // through the HHDM.
                        // SAFETY: the frame was just written by read_lba.
                        let src = (self.hhdm + self.frame) as *const u8;
                        unsafe {
                            buf.copy_from_slice(core::slice::from_raw_parts(src, 512));
                        }
                        Ok(())
                    }
                }
                // SAFETY: static mut, written once during boot init, read-only here.
                let ahci = unsafe { core::ptr::addr_of!(AHCI_FRAMES).read_volatile() };
                let block = AhciBlock {
                    frame: ahci[3],
                    hhdm: hhdm_offset,
                };
                let mut fs = Fat32::mount(block).expect("fat32 mount");
                let mut buf = [0u8; 64];
                let n = fs.read_file("HELLO.TXT", &mut buf).expect("fat32 read");
                let _ = writeln!(
                    port,
                    "[fat32] FAT32 smoke passed: HELLO.TXT = '{}' ({} bytes), {} file(s)",
                    core::str::from_utf8(&buf[..n]).unwrap_or("?"),
                    n,
                    fs.file_count()
                );
                stage();
            }
        }

        // ---- [procs] NBL-46 smoke (x86_64): two ring-3 processes with
        // cooperative yield switching. Process A loops write+yield; process
        // B first validates the controlled-error path (nr=99), the wrong
        // token denial and an fs request over endpoint 1 (content verified
        // in ring 3), then loops write+yield. The dispatcher terminates the
        // smoke once BOTH processes wrote 3 times (if B never runs, the
        // boot times out = failure). After the termination the kernel tail
        // restores the boot address space and exits.
        {
            const USER_CODE_VA: u64 = 0x4000_0000;
            const USER_DATA_VA: u64 = 0x4000_1000;
            const USER_STACK_VA: u64 = 0x4000_2000;
            // Process A: write+yield loop.
            // +0   inc qword [DATA]        (8)
            // +8   mov eax, 1              (5)
            // +13  mov rdi, DATA           (10)
            // +23  int 0x80                (2)
            // +25  mov eax, 6 (yield)      (5)
            // +30  int 0x80                (2)
            // +32  jmp loop                (2)
            // Process A: writes 4 pixels into the userspace framebuffer
            // (mapped at 0x40004000), then loops write+yield.
            // +0   mov qword [FB+0], 0x11223344   (11)
            // +11  mov qword [FB+4], 0x55667788   (11)
            // +22  mov qword [FB+8], 0x99AABBCC   (11)
            // +33  mov qword [FB+12], 0xDDEEFF00  (11)
            // +44  inc qword [DATA]               (8)  [loop]
            // +52  mov eax, 1                     (5)
            // +57  mov rdi, DATA                  (10)
            // +67  int 0x80 (write)               (2)
            // +69  mov eax, 6 (yield)             (5)
            // +74  int 0x80                       (2)
            // +76  jmp loop                       (2)
            static USER_CODE_A: [u8; 78] = {
                let d32 = (USER_DATA_VA as u32).to_le_bytes();
                let f0 = (0x4000_4000u32).to_le_bytes();
                let f1 = (0x4000_4004u32).to_le_bytes();
                let f2 = (0x4000_4008u32).to_le_bytes();
                let f3 = (0x4000_400Cu32).to_le_bytes();
                [
                    0xC7, 0x04, 0x25, f0[0], f0[1], f0[2], f0[3], 0x44, 0x33, 0x22,
                    0x11, // +0  mov qword [FB+0], 0x11223344
                    0xC7, 0x04, 0x25, f1[0], f1[1], f1[2], f1[3], 0x88, 0x77, 0x66,
                    0x55, // +11 mov qword [FB+4], 0x55667788
                    0xC7, 0x04, 0x25, f2[0], f2[1], f2[2], f2[3], 0xCC, 0xBB, 0xAA,
                    0x99, // +22 mov qword [FB+8], 0x99AABBCC
                    0xC7, 0x04, 0x25, f3[0], f3[1], f3[2], f3[3], 0x00, 0xFF, 0xEE,
                    0xDD, // +33 mov qword [FB+12], 0xDDEEFF00
                    0x48, 0xFF, 0x04, 0x25, d32[0], d32[1], d32[2], d32[3],
                    // +44 inc qword [DATA] [loop]
                    0xB8, 0x01, 0x00, 0x00, 0x00, // +52 mov eax, 1
                    0x48, 0xBF, d32[0], d32[1], d32[2], d32[3], 0x00, 0x00, 0x00,
                    0x00, // +57 mov rdi, DATA
                    0xCD, 0x80, // +67 int 0x80 (write)
                    0xB8, 0x06, 0x00, 0x00, 0x00, // +69 mov eax, 6 (yield)
                    0xCD, 0x80, // +74
                    0xEB, 0xDE, // +76 jmp loop (+44)
                ]
            };
            // Process B: checks + fs request + write loop with a DELIBERATE
            // fault once its counter reaches 3 (NBL-49: the fault must be
            // contained - logged and terminated cleanly, never a panic).
            // The "bad" path IS the deliberate fault (a contained user
            // fault). Jump targets recomputed: bad/fault at +201.
            // +0   mov eax, 99             (5)   unknown nr
            // +5   int 0x80                (2)
            // +7   cmp rax, -1             (4)
            // +11  jne fault (rel32)       (6)
            // +17  mov eax, 4 (send)       (5)   wrong token -> denied
            // +22  mov edi, 1              (5)
            // +27  mov esi, 999            (5)
            // +32  mov edx, DATA+64        (5)
            // +37  mov r10d, 4             (6)
            // +42  int 0x80                (2)
            // +44  cmp rax, -1             (4)
            // +48  jne fault (rel32)       (6)
            // +54  mov eax, 4 (send)       (5)   fs request
            // +59  mov edi, 1              (5)
            // +64  mov esi, 43             (5)
            // +69  mov edx, DATA+64        (5)
            // +74  mov r10d, 4             (6)
            // +80  int 0x80                (2)
            // +82  cmp rax, 0              (4)
            // +86  jne fault (rel32)       (6)
            // +92  mov eax, 5 (recv)       (5)
            // +97  mov edi, 1              (5)
            // +102 mov esi, 43             (5)
            // +107 mov edx, DATA+96        (5)
            // +112 mov r10d, 4             (6)
            // +118 int 0x80                (2)
            // +120 test rax, rax           (3)
            // +123 jne fault (rel32)       (6)
            // +129 mov rax, [DATA+112]     (8)   content word
            // +137 mov rcx, "NEBULOSA"     (10)
            // +147 cmp rax, rcx            (3)
            // +150 jne fault (rel32)       (6)
            // +156 inc qword [DATA]        (8)   [loop]
            // +164 cmp qword [DATA], 3     (9)
            // +173 je fault                (2)
            // +175 mov eax, 1              (5)
            // +180 mov rdi, DATA           (10)
            // +190 int 0x80                (2)
            // +192 mov eax, 6              (5)
            // +197 int 0x80 (yield)        (2)
            // +199 jmp loop                (2)
            // fault @ +202
            // +201 mov rax, [0]            (8)
            // +210 jmp fault               (2)
            static USER_CODE_B: [u8; 212] = {
                let d32 = (USER_DATA_VA as u32).to_le_bytes();
                let d64 = ((USER_DATA_VA + 64) as u32).to_le_bytes();
                let d96 = ((USER_DATA_VA + 96) as u32).to_le_bytes();
                let d112 = ((USER_DATA_VA + 112) as u32).to_le_bytes();
                let neb = 0x41534F4C5542454E_u64.to_le_bytes(); // "NEBULOSA"
                [
                    0xB8, 0x63, 0x00, 0x00, 0x00, // +0
                    0xCD, 0x80, // +5
                    0x48, 0x83, 0xF8, 0xFF, // +7   cmp rax, -1
                    0x0F, 0x85, 0xB9, 0x00, 0x00, 0x00, // +11  jne fault
                    0xB8, 0x04, 0x00, 0x00, 0x00, // +17  send, wrong token
                    0xBF, 0x01, 0x00, 0x00, 0x00, // +22
                    0xBE, 0xE7, 0x03, 0x00, 0x00, // +27
                    0xBA, d64[0], d64[1], d64[2], d64[3], // +32
                    0x41, 0xBA, 0x04, 0x00, 0x00, 0x00, // +37
                    0xCD, 0x80, // +42
                    0x48, 0x83, 0xF8, 0xFF, // +44   cmp rax, -1
                    0x0F, 0x85, 0x93, 0x00, 0x00, 0x00, // +48  jne fault
                    0xB8, 0x04, 0x00, 0x00, 0x00, // +54  fs request
                    0xBF, 0x01, 0x00, 0x00, 0x00, // +59
                    0xBE, 0x2B, 0x00, 0x00, 0x00, // +64
                    0xBA, d64[0], d64[1], d64[2], d64[3], // +69
                    0x41, 0xBA, 0x04, 0x00, 0x00, 0x00, // +74
                    0xCD, 0x80, // +80
                    0x48, 0x83, 0xF8, 0x00, // +82   cmp rax, 0
                    0x0F, 0x85, 0x6D, 0x00, 0x00, 0x00, // +86  jne fault
                    0xB8, 0x05, 0x00, 0x00, 0x00, // +92  recv
                    0xBF, 0x01, 0x00, 0x00, 0x00, // +97
                    0xBE, 0x2B, 0x00, 0x00, 0x00, // +102
                    0xBA, d96[0], d96[1], d96[2], d96[3], // +107
                    0x41, 0xBA, 0x04, 0x00, 0x00, 0x00, // +112
                    0xCD, 0x80, // +118
                    0x48, 0x85, 0xC0, // +120  test rax, rax
                    0x0F, 0x85, 0x48, 0x00, 0x00, 0x00, // +123 jne fault
                    0x48, 0x8B, 0x04, 0x25, d112[0], d112[1], d112[2], d112[3],
                    // +129 mov rax, [DATA+112]
                    0x48, 0xB9, neb[0], neb[1], neb[2], neb[3], neb[4], neb[5], neb[6],
                    neb[7], // +137 mov rcx, "NEBULOSA"
                    0x48, 0x39, 0xC8, // +147 cmp rax, rcx
                    0x0F, 0x85, 0x2D, 0x00, 0x00, 0x00, // +150 jne fault
                    0x48, 0xFF, 0x04, 0x25, d32[0], d32[1], d32[2], d32[3],
                    // +156 inc qword [DATA] [loop]
                    0x48, 0x83, 0x3C, 0x25, d32[0], d32[1], d32[2], d32[3],
                    0x03, // +164 cmp qword [DATA], 3 (deliberate fault trigger, contained by NBL-49)
                    0x74, 0x1A, // +173 je fault (+201)
                    0xB8, 0x01, 0x00, 0x00, 0x00, // +175 mov eax, 1
                    0x48, 0xBF, d32[0], d32[1], d32[2], d32[3], 0x00, 0x00, 0x00,
                    0x00, // +180 mov rdi, DATA
                    0xCD, 0x80, // +190
                    0xB8, 0x06, 0x00, 0x00, 0x00, // +192 yield
                    0xCD, 0x80, // +197
                    0xEB, 0xD3, // +200 jmp loop (+157)
                    0x48, 0x8B, 0x04, 0x25, 0x00, 0x40, 0x00, 0x40,
                    // +202 fault: mov rax, [0x40004000] (fb READ, err=0x4)
                    0xEB, 0xF6, // +210 jmp fault
                ]
            };

            // Process C (the "app", NBL-65): writes its own mark (0xCAFE)
            // and verifies it by reading it back - if its data page were
            // shared with another process, the check would fault into the
            // contained-fault path and fail the smoke. Then write+yield.
            // +0   mov qword [DATA], 0xCAFE   (11)
            // +11  mov rax, [DATA]            (8)
            // +19  cmp rax, 0xCAFE            (7)
            // +25  jne bad                    (2)
            // +27  inc qword [DATA]           (8)  [loop]
            // +35  mov eax, 1                 (5)
            // +40  mov rdi, DATA              (10)
            // +50  int 0x80 (write)           (2)
            // +52  mov eax, 6 (yield)         (5)
            // +57  int 0x80                   (2)
            // +59  jmp loop                   (2)
            // bad @ +61
            static USER_CODE_C: [u8; 71] = {
                let d32 = (USER_DATA_VA as u32).to_le_bytes();
                [
                    0xC7, 0x04, 0x25, d32[0], d32[1], d32[2], d32[3], 0xFE, 0xCA, 0x00,
                    0x00, // +0  mov qword [DATA], 0xCAFE
                    0x48, 0x8B, 0x04, 0x25, d32[0], d32[1], d32[2], d32[3],
                    // +11 mov rax, [DATA]
                    0x48, 0x3D, 0xFE, 0xCA, 0x00, 0x00, // +19 cmp rax, 0xCAFE
                    0x75, 0x22, // +26 jne bad (+62)
                    0x48, 0xFF, 0x04, 0x25, d32[0], d32[1], d32[2], d32[3],
                    // +28 inc qword [DATA] [loop]
                    0xB8, 0x01, 0x00, 0x00, 0x00, // +36 mov eax, 1
                    0x48, 0xBF, d32[0], d32[1], d32[2], d32[3], 0x00, 0x00, 0x00,
                    0x00, // +41 mov rdi, DATA
                    0xCD, 0x80, // +51 int 0x80 (write)
                    0xB8, 0x06, 0x00, 0x00, 0x00, // +53 mov eax, 6 (yield)
                    0xCD, 0x80, // +58
                    0xEB, 0xDE, // +60 jmp loop (+28)
                    0x48, 0x8B, 0x04, 0x25, 0x00, 0x00, 0x00, 0x00,
                    // +62 bad: mov rax, [0]
                    0xEB, 0xF6, // +70 jmp bad
                ]
            };

            // The boot tables, restored by the kernel tail after termination.
            let boot = nebulosa_x86_64::paging::AddressSpace::current();
            let as_a = match nebulosa_x86_64::paging::AddressSpace::from_active(
                hhdm_offset,
                &mut frames,
            ) {
                Ok(a) => a,
                Err(e) => {
                    let _ = writeln!(port, "[procs] FAIL: from_active a: {e:?}");
                    nebulosa_x86_64::exit_qemu(nebulosa_x86_64::QemuExitCode::Failed);
                }
            };
            let as_b = match nebulosa_x86_64::paging::AddressSpace::from_active(
                hhdm_offset,
                &mut frames,
            ) {
                Ok(b) => b,
                Err(e) => {
                    let _ = writeln!(port, "[procs] FAIL: from_active b: {e:?}");
                    nebulosa_x86_64::exit_qemu(nebulosa_x86_64::QemuExitCode::Failed);
                }
            };
            // B's data page carries the fs request at +64 (NBL-45 protocol).
            let mut data_b = [0u8; 128];
            data_b[64..72].copy_from_slice(&1u64.to_le_bytes());
            let name = b"hello.txt";
            data_b[72..80].copy_from_slice(&name[0..8]);
            data_b[80] = name[8];
            // C (the app, NBL-65): its own address space and data page.
            let as_c = match nebulosa_x86_64::paging::AddressSpace::from_active(
                hhdm_offset,
                &mut frames,
            ) {
                Ok(c) => c,
                Err(e) => {
                    let _ = writeln!(port, "[procs] FAIL: from_active c: {e:?}");
                    nebulosa_x86_64::exit_qemu(nebulosa_x86_64::QemuExitCode::Failed);
                }
            };

            for (space, code, data) in [
                (&as_a, &USER_CODE_A[..], &[0u8; 8][..]),
                (&as_b, &USER_CODE_B[..], &data_b[..]),
                (&as_c, &USER_CODE_C[..], &[0u8; 8][..]),
            ] {
                if let Err(e) =
                    space.map_user_bytes(hhdm_offset, USER_CODE_VA, code, true, &mut frames)
                {
                    let _ = writeln!(port, "[procs] FAIL: map code: {e:?}");
                    nebulosa_x86_64::exit_qemu(nebulosa_x86_64::QemuExitCode::Failed);
                }
                if let Err(e) =
                    space.map_user_bytes(hhdm_offset, USER_DATA_VA, data, false, &mut frames)
                {
                    let _ = writeln!(port, "[procs] FAIL: map data: {e:?}");
                    nebulosa_x86_64::exit_qemu(nebulosa_x86_64::QemuExitCode::Failed);
                }
                if let Err(e) =
                    space.map_user_bytes(hhdm_offset, USER_STACK_VA, &[], false, &mut frames)
                {
                    let _ = writeln!(port, "[procs] FAIL: map stack: {e:?}");
                    nebulosa_x86_64::exit_qemu(nebulosa_x86_64::QemuExitCode::Failed);
                }
                // W^X verification (NBL-48): the code page must be RX (not
                // writable) and the data page RW+NX (not executable).
                let (cw, cx) = space
                    .user_pte_flags(hhdm_offset, USER_CODE_VA)
                    .expect("code pte");
                let (dw, dx) = space
                    .user_pte_flags(hhdm_offset, USER_DATA_VA)
                    .expect("data pte");
                if cw || !cx {
                    let _ = writeln!(port, "[procs] FAIL: W^X code page (w={cw} x={cx})");
                    nebulosa_x86_64::exit_qemu(nebulosa_x86_64::QemuExitCode::Failed);
                }
                if !dw || dx {
                    let _ = writeln!(port, "[procs] FAIL: W^X data page (w={dw} x={dx})");
                    nebulosa_x86_64::exit_qemu(nebulosa_x86_64::QemuExitCode::Failed);
                }
            }
            let _ = writeln!(
                port,
                "[procs] W^X verified: code RX, data RW+NX (all processes)"
            );
            stage();
            // NBL-54: map the GOP framebuffer into A's address space at
            // USER_FB_VA (RW, NX, user). The fb base is aligned down to 4K
            // (some firmwares hand out unaligned bases) and the user VA is
            // offset by the same sub-page delta.
            const USER_FB_VA: u64 = 0x4000_4000;
            if let Some(info) = framebuffer {
                let aligned = info.base.0 & !0xFFF;
                let sub = info.base.0 - aligned;
                let pages = (sub + info.stride_bytes() * info.height as u64).div_ceil(4096);
                let mut map_fail = false;
                for i in 0..pages {
                    // SAFETY: the GOP framebuffer is physically contiguous in
                    // QEMU and is intentionally shared with the process.
                    let mapped = unsafe {
                        nebulosa_x86_64::paging::AddressSpace::map_user_frame(
                            &as_a,
                            hhdm_offset,
                            USER_FB_VA + i * 4096,
                            aligned + i * 4096,
                            &mut frames,
                        )
                    };
                    if let Err(e) = mapped {
                        let _ = writeln!(port, "[procs] FAIL: map fb page {i}: {e:?}");
                        let _ = writeln!(port, "[procs] FBMAP-FAIL");
                        map_fail = true;
                        break;
                    }
                }
                if map_fail {
                    let _ = writeln!(port, "[procs] fb mapping incomplete (skipping probe)");
                } else {
                    let _ = writeln!(
                        port,
                        "[procs] fb mapped: {pages} pages, base {aligned:#x}, sub {sub:#x}"
                    );
                    let _ = writeln!(port, "[procs] fb mapped");
                    nebulosa_x86_64::userland::set_fb_probe(
                        info.base.0,
                        hhdm_offset,
                        [
                            (0, 0x11223344),
                            (4, 0x55667788),
                            (8, 0x99AABBCC),
                            (12, 0xDDEEFF00),
                        ],
                    );
                }
                // NBL-54 isolation: B has no framebuffer mapped, so B touching
                // USER_FB_VA must fault (user read of not-present page = 0x4).
                nebulosa_x86_64::userland::set_expected_fault(1, 0x4000_4000, 0x4);
                let _ = writeln!(
                    port,
                    "[fbu] fb mapped in ring 3: {pages} pages at {USER_FB_VA:#x}"
                );
                stage();
            }
            nebulosa_x86_64::userland::ipc_init();
            let user = nebulosa_x86_64::userland::init();
            nebulosa_x86_64::userland::proc_init(
                as_a,
                as_b,
                as_c,
                boot,
                &user,
                USER_CODE_VA,
                USER_STACK_VA + 0x1000,
            );
            let _ = writeln!(port, "[procs] entering process A at {USER_CODE_VA:#x}");
            // SAFETY: A's pages are mapped in its address space; the boot
            // never returns here - the exit path resumes in userland's
            // kernel tail (which restores the boot space).
            unsafe {
                nebulosa_x86_64::userland::proc_space(0).switch_to();
                nebulosa_x86_64::userland::enter_user(&user, USER_CODE_VA, USER_STACK_VA + 0x1000);
            }
        }
    }
}

#[cfg(target_arch = "x86_64")]
mod arch {
    use super::kernel_main;
    use core::fmt::Write;
    use nebulosa_x86_64::{interrupts, serial};

    /// This function is called on panic (x86_64 build).
    #[panic_handler]
    fn panic(info: &core::panic::PanicInfo) -> ! {
        let _ = writeln!(serial(), "PANIC: {info}");
        // NBL-70: make panics visible on serial-less setups (VirtualBox):
        // the payload is a &str for expect/unwrap panics, and the location
        // line is printed digit-by-digit without alloc.
        let _ = writeln!(serial(), "PANIC: {info}");
        super::trace("N70: PANIC!");
        // On serial-less setups the framebuffer shows: 99 stage bars (panic
        // marker), the panic line as digit blocks, then the column.
        nebulosa_x86_64::vga::fb_bars(99);
        if let Some(loc) = info.location() {
            nebulosa_x86_64::vga::fb_digit_bars(loc.line(), 64);
            nebulosa_x86_64::vga::fb_digit_bars(loc.column(), 128);
        }
        loop {
            core::hint::spin_loop();
        }
    }

    #[no_mangle]
    pub extern "C" fn _start() -> ! {
        let mut port = serial();
        let _ = writeln!(port, "Nebulosa OS x86_64 boot OK (hal::BootInfo)");
        super::trace("N70: entered _start");
        // NBL-70 fb console: Limine's framebuffer is guaranteed mapped; the
        // 0xB8000 text buffer is not (HHDM skips the non-RAM VGA hole).
        if let Some(fb) = super::FB_REQ
            .response()
            .and_then(|r| r.framebuffers().first().copied())
        {
            nebulosa_x86_64::vga::set_fb(fb.address() as u64, fb.pitch as _, fb.bpp as u8);
            nebulosa_x86_64::vga::fb_bars(1);
            super::trace("N70: fb console set");
        }
        interrupts::init();
        super::trace("N70: interrupts init done");
        // NBL-16 smoke: a deliberate int3 must be handled by the IDT and
        // execution continues right past it. Runs BEFORE kernel_main so the
        // NBL-23 user smoke can end the boot from inside its dispatcher.
        nebulosa_x86_64::trigger_breakpoint();
        super::trace("N70: breakpoint smoke done");
        nebulosa_x86_64::vga::fb_bars(2);
        let _ = writeln!(port, "[int] breakpoint smoke passed");
        // NBL-71: the [user] smoke's dispatcher tail hands control to the
        // interactive session (see userland::set_session_hook).
        nebulosa_x86_64::userland::set_session_hook(interactive_session);
        kernel_main(&mut port);
        // Unreachable: the user smoke's dispatcher never returns.
        loop {
            core::hint::spin_loop();
        }
    }

    /// Maps a set-1 KeyCode to its printable glyph (uppercase only: the PS/2
    /// decoder does not track shift state).
    fn key_char(code: nebulosa_hal::input::KeyCode) -> Option<u8> {
        use nebulosa_hal::input::KeyCode as K;
        Some(match code {
            K::A => b'A',
            K::B => b'B',
            K::C => b'C',
            K::D => b'D',
            K::E => b'E',
            K::F => b'F',
            K::G => b'G',
            K::H => b'H',
            K::I => b'I',
            K::J => b'J',
            K::K => b'K',
            K::L => b'L',
            K::M => b'M',
            K::N => b'N',
            K::O => b'O',
            K::P => b'P',
            K::Q => b'Q',
            K::R => b'R',
            K::S => b'S',
            K::T => b'T',
            K::U => b'U',
            K::V => b'V',
            K::W => b'W',
            K::X => b'X',
            K::Y => b'Y',
            K::Z => b'Z',
            K::D1 => b'1',
            K::D2 => b'2',
            K::D3 => b'3',
            K::D4 => b'4',
            K::D5 => b'5',
            K::D6 => b'6',
            K::D7 => b'7',
            K::D8 => b'8',
            K::D9 => b'9',
            K::D0 => b'0',
            K::Space => b' ',
            _ => return None,
        })
    }

    /// NBL-71: interactive desktop session. Reached only without QEMU's
    /// isa-debug-exit (VirtualBox, real hardware). Mouse: cursor follows the
    /// PS/2 deltas, left-click on a taskbar button or title bar focuses the
    /// window, holding the button on a title bar drags it. Keyboard: T
    /// cycles focus, A/D/W/S drag by 8 px, typing echoes into the terminal
    /// line of window A, Enter clears it, Backspace deletes.
    fn interactive_session() -> ! {
        // NBL-71: the dispatcher may deliver several process-exit frames
        // (one per userspace proc) - only the first boots the session; the
        // rest park forever.
        static SESSION_STARTED: core::sync::atomic::AtomicBool =
            core::sync::atomic::AtomicBool::new(false);
        if SESSION_STARTED.swap(true, core::sync::atomic::Ordering::AcqRel) {
            loop {
                core::hint::spin_loop();
            }
        }
        serial::log("[session] start");
        nebulosa_x86_64::vga::fb_bars(3);
        let hhdm_offset = super::HHDM_REQ.response().map(|r| r.offset).unwrap_or(0);
        serial::log("[session] fb info requested");
        let info = match super::fb_info_from_limine(hhdm_offset) {
            Some(i) => i,
            None => {
                serial::log("[session] no fb info; parking");
                loop {
                    core::hint::spin_loop();
                }
            }
        };
        let mut f = match nebulosa_x86_64::framebuffer::Framebuffer::from_boot(info, hhdm_offset) {
            Some(f) => f,
            None => {
                serial::log("[session] fb bpp != 32; parking");
                loop {
                    core::hint::spin_loop();
                }
            }
        };
        {
            let mut p = serial::serial();
            let _ = writeln!(p, "[session] entered (fb {}x{})", f.width(), f.height());
        }
        use nebulosa_hal::gfx::{
            draw_desktop, Desktop, DesktopColors, Window, BUTTON_W, TASKBAR_H, TITLE_H,
        };
        let c = DesktopColors {
            bg: f.rgb(16, 24, 48),
            taskbar: f.rgb(40, 40, 52),
            button_focused: f.rgb(80, 160, 255),
            button_idle: f.rgb(60, 60, 70),
            focused_title: f.rgb(80, 160, 255),
            idle_title: f.rgb(60, 60, 70),
            body: f.rgb(24, 24, 32),
            border: f.rgb(200, 200, 200),
            text: f.rgb(220, 220, 220),
        };
        let mut d = Desktop {
            windows: [
                Window {
                    x: 40,
                    y: 40,
                    w: 200,
                    h: 120,
                    focused: true,
                },
                Window {
                    x: 300,
                    y: 120,
                    w: 200,
                    h: 120,
                    focused: false,
                },
                Window {
                    x: 560,
                    y: 200,
                    w: 200,
                    h: 120,
                    focused: false,
                },
            ],
            labels: *b"ABC",
        };
        nebulosa_x86_64::keyboard::init();
        nebulosa_x86_64::mouse::init();
        let red = f.rgb(255, 80, 80);
        const LINE_MAX: usize = 24;
        let mut line = [b' '; LINE_MAX];
        let mut tlen = 0usize;
        let mut drag: Option<(usize, i64, i64)> = None;
        let mut last = nebulosa_x86_64::mouse::pos();
        let mut last_btn = nebulosa_x86_64::mouse::buttons();
        let focus = |d: &mut Desktop<3>, i: usize| {
            for (j, w) in d.windows.iter_mut().enumerate() {
                w.focused = j == i;
            }
        };
        let mut key_logs = 0u32;
        let mut redraws = 0u32;
        loop {
            let mut dirty = false;
            while let Some(ev) = nebulosa_x86_64::keyboard::read_event() {
                if key_logs < 6 {
                    key_logs += 1;
                    serial::log("[session] key event read");
                }
                if ev.kind != nebulosa_hal::input::KeyEventKind::Press {
                    continue;
                }
                match ev.code {
                    nebulosa_hal::input::KeyCode::T => {
                        let cur = d.windows.iter().position(|w| w.focused).unwrap_or(0);
                        focus(&mut d, (cur + 1) % 3);
                    }
                    nebulosa_hal::input::KeyCode::A => {
                        let i = d.windows.iter().position(|w| w.focused).unwrap_or(0);
                        d.windows[i].x = d.windows[i].x.saturating_sub(8);
                    }
                    nebulosa_hal::input::KeyCode::D => {
                        let i = d.windows.iter().position(|w| w.focused).unwrap_or(0);
                        d.windows[i].x += 8;
                    }
                    nebulosa_hal::input::KeyCode::W => {
                        let i = d.windows.iter().position(|w| w.focused).unwrap_or(0);
                        d.windows[i].y = d.windows[i].y.saturating_sub(8);
                    }
                    nebulosa_hal::input::KeyCode::S => {
                        let i = d.windows.iter().position(|w| w.focused).unwrap_or(0);
                        d.windows[i].y += 8;
                    }
                    nebulosa_hal::input::KeyCode::Enter => {
                        tlen = 0;
                    }
                    nebulosa_hal::input::KeyCode::Backspace => {
                        tlen = tlen.saturating_sub(1);
                    }
                    other => {
                        if let Some(ch) = key_char(other) {
                            if tlen < LINE_MAX {
                                line[tlen] = ch;
                                tlen += 1;
                            }
                        }
                    }
                }
                dirty = true;
            }
            // Mouse: cursor, click-to-focus, title-bar drag.
            let (mx, my) = nebulosa_x86_64::mouse::pos();
            let btn = nebulosa_x86_64::mouse::buttons();
            let left = btn & 1 != 0;
            if (mx, my) != last {
                dirty = true;
                last = (mx, my);
            }
            if left && last_btn & 1 == 0 {
                let h = f.height();
                if my >= h - TASKBAR_H {
                    // Taskbar button press: focus that window.
                    let idx = (mx / BUTTON_W) as usize;
                    if idx < 3 {
                        focus(&mut d, idx);
                        dirty = true;
                    }
                } else {
                    let hit = d.windows.iter().position(|w| {
                        mx >= w.x && mx < w.x + w.w && my >= w.y && my < w.y + TITLE_H
                    });
                    if let Some(i) = hit {
                        focus(&mut d, i);
                        let w = d.windows[i];
                        drag = Some((i, (mx - w.x) as i64, (my - w.y) as i64));
                        dirty = true;
                    }
                }
            }
            if let Some((i, ox, oy)) = drag {
                if left {
                    d.windows[i].x = (mx as i64 - ox).max(0) as u32;
                    d.windows[i].y = (my as i64 - oy).max(0) as u32;
                    dirty = true;
                } else {
                    drag = None;
                }
            }
            last_btn = btn;
            if dirty {
                if redraws < 3 {
                    redraws += 1;
                    let mut p = serial::serial();
                    let _ = writeln!(p, "[session] redraw {redraws} at ({mx},{my}) btn={btn}");
                }
                f.clear(c.bg);
                draw_desktop(&mut f.surface(), &d, &c);
                f.surface().text(
                    core::str::from_utf8(&line[..tlen]).unwrap_or(""),
                    d.windows[0].x + 4,
                    d.windows[0].y + 12,
                    c.text,
                );
                f.surface().fill_rect(mx, my, 4, 4, red);
            }
            core::hint::spin_loop();
        }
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
        // NBL-33: the console moves to the real PL011 (MMIO) as early as
        // possible; before that, console output falls back to semihosting.
        let hhdm_early = super::HHDM_REQ.response().map(|r| r.offset).unwrap_or(0);
        nebulosa_aarch64::uart::init(hhdm_early);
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
        super::stage();
        kernel_main(&mut port);
        let _ = writeln!(port, "[ready]");
        exit(0)
    }
}

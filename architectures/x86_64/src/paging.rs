//! x86_64 paging (NBL-19): adopt the bootloader's page tables (CR3) via
//! `OffsetPageTable` with the HHDM offset, and provide a verified
//! map/write/read/unmap smoke over the hal frame allocator.

use core::fmt::Write;
use hal::frame::{FrameAllocError, PhysicalFrameAllocator};
use x86_64::registers::control::Cr3;
use x86_64::structures::paging::{
    FrameAllocator, FrameDeallocator, Mapper, OffsetPageTable, Page, PageTable, PageTableFlags,
    PhysFrame, Size4KiB,
};
use x86_64::VirtAddr;

/// Target VA for the mapping smoke: outside Limine's kernel/HHDM ranges.
const SMOKE_VA: u64 = 0xffff_9000_0000_0000;
/// Pattern written through the new mapping.
pub const SMOKE_PATTERN: u64 = 0x4E42_4C53; // "SLBN"

/// Errors from the mapping smoke.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PagingError {
    FrameExhausted,
    FrameReturn(FrameAllocError),
    MapFailed,
    PatternMismatch { wrote: u64, read: u64 },
}

/// Adopts the active page tables (CR3) using the HHDM offset to reach the
/// table pages. SAFETY contract of `OffsetPageTable::new` upheld: CR3's L4 is
/// the live table and HHDM covers all physical memory.
///
/// # Safety
/// `hhdm` must be the real higher-half direct-map offset and cover CR3's L4.
pub unsafe fn adopt_tables(hhdm: u64) -> OffsetPageTable<'static> {
    let (l4_frame, _) = Cr3::read();
    let l4_vaddr = hhdm + l4_frame.start_address().as_u64();
    let l4 = &mut *(l4_vaddr as *mut PageTable);
    OffsetPageTable::new(l4, x86_64::VirtAddr::new(hhdm))
}

/// Adapter implementing the x86_64 crate's frame allocator trait over the
/// hal bitmap.
struct FrameSource<'a>(&'a mut dyn PhysicalFrameAllocator);

// SAFETY: the hal FrameBitmap only hands out frames from the usable map and
// never the same frame twice while allocated — the trait's contract.
unsafe impl FrameAllocator<Size4KiB> for FrameSource<'_> {
    fn allocate_frame(&mut self) -> Option<PhysFrame<Size4KiB>> {
        self.0.alloc_frame().map(|a| {
            PhysFrame::from_start_address(x86_64::PhysAddr::new(a.as_u64()))
                .expect("bitmap frames are 4 KiB aligned")
        })
    }
}

// The unmap path (mapper.unmap) hands the frame back through this trait;
// route it to the hal bitmap so freed frames are reusable.
impl x86_64::structures::paging::FrameDeallocator<Size4KiB> for FrameSource<'_> {
    unsafe fn deallocate_frame(&mut self, frame: PhysFrame<Size4KiB>) {
        let _ = self
            .0
            .free_frame(hal::boot::PhysAddr(frame.start_address().as_u64()));
    }
}

/// Maps `frame`'s physical page at `vaddr` with W^X flags (RW, no-execute),
/// returning a flush handle consumer. Internal to the smoke.
fn map_at(
    mapper: &mut OffsetPageTable<'static>,
    vaddr: u64,
    frame: x86_64::PhysAddr,
    src: &mut FrameSource<'_>,
) -> Result<(), PagingError> {
    let page = Page::<Size4KiB>::containing_address(VirtAddr::new(vaddr));
    let phys = PhysFrame::from_start_address(frame).expect("4 KiB aligned frame");
    let flags = PageTableFlags::PRESENT | PageTableFlags::WRITABLE | PageTableFlags::NO_EXECUTE;
    // SAFETY: the frame comes from the hal allocator (exclusively ours) and
    // the target VA is outside every Limine mapping.
    let flush = unsafe { mapper.map_to(page, phys, flags, src) };
    match flush {
        Ok(f) => {
            f.flush();
            Ok(())
        }
        Err(_) => Err(PagingError::MapFailed),
    }
}

/// Unmaps the smoke page and returns the frame to the allocator.
fn unmap_at(
    mapper: &mut OffsetPageTable<'static>,
    vaddr: u64,
    src: &mut FrameSource<'_>,
) -> Result<(), PagingError> {
    let page = Page::<Size4KiB>::containing_address(VirtAddr::new(vaddr));
    // We mapped this page ourselves in map_at; unmap is a safe call.
    let (unmapped, flush) = mapper.unmap(page).map_err(|_| PagingError::MapFailed)?;
    flush.flush();
    // SAFETY: the frame was allocated by us and just unmapped.
    unsafe { src.deallocate_frame(unmapped) };
    Ok(())
}

/// NBL-19 smoke: map a fresh frame (W^X), write a pattern through the new
/// VA, read it back, unmap and free. Returns the VA and the verified value.
pub fn map_and_verify(
    hhdm: u64,
    alloc: &mut dyn PhysicalFrameAllocator,
) -> Result<(u64, u64), PagingError> {
    let mut src = FrameSource(alloc);
    // SAFETY: hhdm is the boot-provided direct-map offset (BootInfo).
    let mut mapper = unsafe { adopt_tables(hhdm) };

    let frame = src
        .allocate_frame()
        .ok_or(PagingError::FrameExhausted)?
        .start_address();
    map_at(&mut mapper, SMOKE_VA, frame, &mut src)?;

    // Write the pattern through the new mapping.
    let va = VirtAddr::new(SMOKE_VA);
    // SAFETY: the VA was just mapped W|R by map_at.
    unsafe {
        (va.as_u64() as *mut u64).write_volatile(SMOKE_PATTERN);
    }
    // SAFETY: same mapping, read back immediately.
    let read = unsafe { (va.as_u64() as *const u64).read_volatile() };
    unmap_at(&mut mapper, SMOKE_VA, &mut src)?;

    if read == SMOKE_PATTERN {
        Ok((SMOKE_VA, read))
    } else {
        Err(PagingError::PatternMismatch {
            wrote: SMOKE_PATTERN,
            read,
        })
    }
}

/// Logs a paging error through the serial console (smoke diagnostics).
pub fn log_error<W: Write>(port: &mut W, e: &PagingError) {
    let _ = writeln!(port, "[paging] FAIL: {e:?}");
}

//! x86_64 paging (NBL-19): adopt the bootloader's page tables (CR3) via
//! `OffsetPageTable` with the HHDM offset, and provide a verified
//! map/write/read/unmap smoke over the hal frame allocator.

use core::fmt::Write;
use hal::frame::{FrameAllocError, PhysicalFrameAllocator};
use x86_64::registers::control::{Cr3, Cr3Flags};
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

/// NBL-31: maps a fixed physical 4 KiB MMIO page at `va` (kernel half) with
/// PRESENT|WRITABLE|NO_CACHE|NO_EXECUTE — device MMIO must not be cached and
/// must never be executed. Intermediate tables come from `alloc`; mapping the
/// active (boot) tables requires no CR3 switch.
pub fn map_kernel_mmio(
    hhdm: u64,
    va: u64,
    phys: u64,
    alloc: &mut dyn PhysicalFrameAllocator,
) -> Result<(), PagingError> {
    // SAFETY: adopt_tables gives a mapper over the active boot tables; the
    // target VA is a kernel-half slot untouched by Limine's mappings.
    let mut mapper = unsafe { adopt_tables(hhdm) };
    let mut src = FrameSource(alloc);
    let page = Page::<Size4KiB>::containing_address(VirtAddr::new(va));
    let frame = PhysFrame::from_start_address(x86_64::PhysAddr::new(phys))
        .map_err(|_| PagingError::MapFailed)?;
    let flags = PageTableFlags::PRESENT
        | PageTableFlags::WRITABLE
        | PageTableFlags::NO_CACHE
        | PageTableFlags::NO_EXECUTE;
    // SAFETY: the MMIO page is a fixed device region; the VA has no prior
    // mapping in this slot.
    let flush = unsafe { mapper.map_to(page, frame, flags, &mut src) };
    flush.map_err(|_| PagingError::MapFailed)?.flush();
    Ok(())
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

/// A user address space (NBL-27): its own L4 table cloned from the active
/// one, so the kernel's upper-half entries (kernel image, HHDM direct map)
/// are inherited verbatim and stay valid after a CR3 switch. User mappings
/// live in the low half (L4 entries 0..256, empty at creation).
#[derive(Clone, Copy)]
pub struct AddressSpace {
    l4_frame: PhysFrame<Size4KiB>,
}

impl AddressSpace {
    /// Captures the currently loaded address space.
    pub fn current() -> Self {
        Self {
            l4_frame: Cr3::read().0,
        }
    }

    /// Creates a fresh address space by cloning the active L4 (kernel half
    /// inherited, user half empty). Does NOT switch to it.
    pub fn from_active(
        hhdm: u64,
        alloc: &mut dyn PhysicalFrameAllocator,
    ) -> Result<Self, PagingError> {
        let mut src = FrameSource(alloc);
        let frame = src.allocate_frame().ok_or(PagingError::FrameExhausted)?;
        // SAFETY: hhdm covers all physical RAM; both L4s are 4 KiB frames.
        unsafe {
            let (cur, _) = Cr3::read();
            let from = (hhdm + cur.start_address().as_u64()) as *const PageTable;
            let to = (hhdm + frame.start_address().as_u64()) as *mut PageTable;
            core::ptr::copy_nonoverlapping(from, to, 1);
        }
        Ok(Self { l4_frame: frame })
    }

    /// Mapper over this address space's L4 - valid regardless of which CR3 is
    /// currently loaded, because tables are reached through the HHDM.
    fn mapper(&self, hhdm: u64) -> OffsetPageTable<'static> {
        // SAFETY: hhdm covers the frame; this L4 is exclusively owned.
        unsafe {
            let p = (hhdm + self.l4_frame.start_address().as_u64()) as *mut PageTable;
            OffsetPageTable::new(&mut *p, VirtAddr::new(hhdm))
        }
    }

    /// Leaf PTE flags of the 4 KiB page at `va`: (writable, executable).
    /// `None` if any level is unmapped. Used by the W^X verification (NBL-48).
    pub fn user_pte_flags(&self, hhdm: u64, va: u64) -> Option<(bool, bool)> {
        // SAFETY: hhdm covers every table of this space; read-only walk over
        // page tables exclusively owned by this address space.
        unsafe {
            let mut table = (hhdm + self.l4_frame.start_address().as_u64()) as *const PageTable;
            for shift in [39u64, 30, 21] {
                let t = &*table;
                let e = &t[((va >> shift) & 0x1FF) as usize];
                if !e.flags().contains(PageTableFlags::PRESENT) {
                    return None;
                }
                table = (hhdm + e.addr().as_u64()) as *const PageTable;
            }
            let t = &*table;
            let e = &t[((va >> 12) & 0x1FF) as usize];
            if !e.flags().contains(PageTableFlags::PRESENT) {
                return None;
            }
            let f = e.flags();
            Some((
                f.contains(PageTableFlags::WRITABLE),
                !f.contains(PageTableFlags::NO_EXECUTE),
            ))
        }
    }

    /// Maps one 4 KiB user page (W^X, user-accessible) holding `value` at
    /// `va`. Intermediate tables and the data frame come from `alloc`; the
    /// value is seeded through the HHDM so no CR3 switch is required.
    pub fn map_user_page(
        &self,
        hhdm: u64,
        va: u64,
        value: u64,
        alloc: &mut dyn PhysicalFrameAllocator,
    ) -> Result<(), PagingError> {
        let mut src = FrameSource(alloc);
        let frame = src.allocate_frame().ok_or(PagingError::FrameExhausted)?;
        // SAFETY: hhdm covers the freshly allocated frame.
        unsafe {
            ((hhdm + frame.start_address().as_u64()) as *mut u64).write_volatile(value);
        }
        // SAFETY: the frame is exclusively ours; the user VA has no prior
        // mapping (the inherited kernel L4 has an empty user half).
        unsafe {
            let mut mapper = self.mapper(hhdm);
            let page = Page::<Size4KiB>::containing_address(VirtAddr::new(va));
            let flags = PageTableFlags::PRESENT
                | PageTableFlags::WRITABLE
                | PageTableFlags::USER_ACCESSIBLE
                | PageTableFlags::NO_EXECUTE;
            mapper
                .map_to(page, frame, flags, &mut src)
                .map_err(|_| PagingError::MapFailed)?
                .flush();
        }
        Ok(())
    }

    /// Maps an EXISTING physical frame at user `va` (RW, NX,
    /// user-accessible) — NBL-54: the userspace framebuffer. The frame is
    /// shared: the kernel keeps its own mapping (HHDM) and reads back what
    /// the process writes.
    ///
    /// # Safety
    /// `phys` must be a valid, 4 KiB-aligned physical frame the caller owns
    /// the right to share with userspace (e.g. the GOP framebuffer).
    pub unsafe fn map_user_frame(
        &self,
        hhdm: u64,
        va: u64,
        phys: u64,
        alloc: &mut dyn PhysicalFrameAllocator,
    ) -> Result<(), PagingError> {
        let mut src = FrameSource(alloc);
        // SAFETY: per the contract above; the frame is 4 KiB-aligned.
        unsafe {
            let frame = PhysFrame::<Size4KiB>::from_start_address(x86_64::PhysAddr::new(phys))
                .map_err(|_| PagingError::MapFailed)?;
            let mut mapper = self.mapper(hhdm);
            let page = Page::<Size4KiB>::containing_address(VirtAddr::new(va));
            let flags = PageTableFlags::PRESENT
                | PageTableFlags::WRITABLE
                | PageTableFlags::USER_ACCESSIBLE
                | PageTableFlags::NO_EXECUTE;
            mapper
                .map_to(page, frame, flags, &mut src)
                .map_err(|_| PagingError::MapFailed)?
                .flush();
        }
        Ok(())
    }

    /// Maps one 4 KiB user page at `va` holding `bytes` (zero-padded to the
    /// page; the frame is zeroed first so the spike has deterministic content
    /// beyond `bytes`). W^X policy by `exec`: true → read-only + executable
    /// (user code); false → writable + no-execute (user data/stack).
    pub fn map_user_bytes(
        &self,
        hhdm: u64,
        va: u64,
        bytes: &[u8],
        exec: bool,
        alloc: &mut dyn PhysicalFrameAllocator,
    ) -> Result<(), PagingError> {
        let mut src = FrameSource(alloc);
        let frame = src.allocate_frame().ok_or(PagingError::FrameExhausted)?;
        // SAFETY: hhdm covers the freshly allocated frame; it is zeroed then
        // filled with `bytes` before any mapping exists.
        unsafe {
            let p = (hhdm + frame.start_address().as_u64()) as *mut u8;
            core::ptr::write_bytes(p, 0, 4096);
            core::ptr::copy_nonoverlapping(bytes.as_ptr(), p, bytes.len().min(4096));
        }
        // SAFETY: the frame is exclusively ours; the user VA has no prior
        // mapping (the inherited kernel L4 has an empty user half).
        unsafe {
            let mut mapper = self.mapper(hhdm);
            let page = Page::<Size4KiB>::containing_address(VirtAddr::new(va));
            let mut flags = PageTableFlags::PRESENT | PageTableFlags::USER_ACCESSIBLE;
            if exec {
                // Read-only + executable for ring 3 (W^X: no writable exec).
            } else {
                flags |= PageTableFlags::WRITABLE | PageTableFlags::NO_EXECUTE;
            }
            mapper
                .map_to(page, frame, flags, &mut src)
                .map_err(|_| PagingError::MapFailed)?
                .flush();
        }
        Ok(())
    }

    /// Loads this address space (CR3 write; non-global TLB entries flushed).
    ///
    /// # Safety
    /// Code running across the switch must only touch kernel-half mappings
    /// (shared by every space): the scheduler hook and thread entries satisfy
    /// this — the boot CR3 is restored before touching anything else.
    pub unsafe fn switch_to(&self) {
        // SAFETY: the L4 frame is exclusively owned; the write flushes the
        // non-global TLB as required by an address-space switch.
        unsafe { Cr3::write(self.l4_frame, Cr3Flags::empty()) };
    }
}

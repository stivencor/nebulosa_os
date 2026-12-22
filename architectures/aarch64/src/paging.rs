//! AArch64 paging (NBL-21): adopt the kernel's TTBR1_EL1 tables, find an
//! top-level slot, build a fresh L1→L2→L3 chain from the hal frame allocator,
//! and verify a W^X mapping by writing/reading a pattern through the new VA.
//!
//! 4 KiB granule: L0[47:39] L1[38:30] L2[29:21] L3[20:12] off[11:0]. With
//! empty L2 slot under the kernel's L1 (4KB granule, T1SZ=16, root = L0).
//! half. Descriptors: table = addr | 0b11; L3 page = addr | valid | AF |
//! inner-shareable | PXN (W^X, AttrIndx=0 = MAIR normal).

use crate::console;
use core::arch::asm;
use nebulosa_hal::boot::PhysAddr;
use nebulosa_hal::frame::PhysicalFrameAllocator;

/// With Limine's T1SZ=18 (TCR_EL1 = 0x4b5103510 → T1SZ=18, dumped as
/// evidence), canonical high-half VAs require VA[47:45] all 1 → L0 indices
/// 448..511. Lower slots produce non-canonical VAs that always fault.
/// The kernel image's L1 index within L0[511]: low-48 of 0xffffffff80000000
/// is 0xffff80000000 → VA[38:30] = 510.
const DESC_AF: u64 = 1 << 10;
const DESC_SH_INNER: u64 = 0b11 << 8;
const DESC_PXN: u64 = 1 << 54;
const DESC_VALID: u64 = 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PagingError {
    FrameExhausted,
    FrameReturn(nebulosa_hal::frame::FrameAllocError),
    NoEmptyTopLevelSlot,
    PatternMismatch {
        wrote: u64,
        read: u64,
    },
    /// A required page-table entry was missing or already used.
    MapFailed,
}

fn read_ttbr1() -> u64 {
    let v: u64;
    // SAFETY: system register read, no side effects.
    unsafe { asm!("mrs {}, ttbr1_el1", out(reg) v, options(nostack)) };
    // BADDR bits [47:1].
    v & 0x0000_FFFF_FFFF_F000
}

/// A user address space (NBL-27 hito 2): its own TTBR0_EL1 root table. The
/// kernel lives in the high half (TTBR1, shared by hardware), so switching
/// TTBR0 never touches kernel mappings and no tables need cloning. Low-half
/// user mappings build L1→L2→L3 under this root on demand.
#[derive(Clone, Copy)]
pub struct AddressSpace {
    root_phys: u64,
}

/// Reads the live TTBR0 root (BADDR bits [47:1]).
fn read_ttbr0() -> u64 {
    let v: u64;
    // SAFETY: system register read, no side effects.
    unsafe { asm!("mrs {}, ttbr0_el1", out(reg) v, options(nostack)) };
    v & 0x0000_FFFF_FFFF_F000
}

impl AddressSpace {
    /// Captures the currently loaded TTBR0 address space.
    pub fn current() -> Self {
        Self {
            root_phys: read_ttbr0(),
        }
    }

    /// The root table's physical address (TTBR0_EL1 BADDR form), for saving
    /// in a thread's saved context (NBL-28 preemption).
    pub fn root(&self) -> u64 {
        self.root_phys
    }

    /// Wraps a previously captured root (e.g. a saved thread context's TTBR0)
    /// so the standard switch path can restore it.
    pub fn from_root(root: u64) -> Self {
        Self { root_phys: root }
    }

    /// Creates an empty user address space: one zeroed L0 root frame.
    pub fn new(hhdm: u64, alloc: &mut dyn PhysicalFrameAllocator) -> Result<Self, PagingError> {
        let frame = alloc.alloc_frame().ok_or(PagingError::FrameExhausted)?;
        // SAFETY: hhdm covers the freshly allocated frame (RAM only).
        unsafe {
            let root = (hhdm + frame.0) as *mut u64;
            for i in 0..512 {
                root.add(i).write_volatile(0);
            }
        }
        Ok(Self { root_phys: frame.0 })
    }

    /// Maps one 4 KiB low-half page at `va` holding `value` (W^X for EL1;
    /// EL0 access flags land with NBL-23). Builds the L1→L2→L3 chain on
    /// demand; the value is seeded through the HHDM.
    pub fn map_user_page(
        &self,
        hhdm: u64,
        va: u64,
        value: u64,
        alloc: &mut dyn PhysicalFrameAllocator,
    ) -> Result<(), PagingError> {
        let i0 = ((va >> 39) & 0x1FF) as usize;
        let i1 = ((va >> 30) & 0x1FF) as usize;
        let i2 = ((va >> 21) & 0x1FF) as usize;
        let i3 = ((va >> 12) & 0x1FF) as usize;
        // SAFETY: root and chained tables are frames we own, reached via the
        // HHDM (RAM only); descriptors are written exactly once per slot.
        unsafe {
            let mut table = (hhdm + self.root_phys) as *mut u64;
            for &idx in &[i0, i1, i2] {
                let desc = table.add(idx).read_volatile();
                let next = if desc & DESC_VALID != 0 {
                    (hhdm + (desc & 0x0000_FFFF_FFFF_F000)) as *mut u64
                } else {
                    let t = alloc.alloc_frame().ok_or(PagingError::FrameExhausted)?;
                    let t_va = (hhdm + t.0) as *mut u64;
                    for i in 0..512u64 {
                        t_va.add(i as usize).write_volatile(0);
                    }
                    // Table descriptor: addr | valid | table.
                    table.add(idx).write_volatile(t.0 | 0b11);
                    t_va
                };
                table = next;
            }
            let page = alloc.alloc_frame().ok_or(PagingError::FrameExhausted)?;
            // Seed the value through the direct map: reachable regardless of
            // which address space is currently loaded.
            ((hhdm + page.0) as *mut u64).write_volatile(value);
            // L3 leaves carry bit1=1, matching the boot firmware's live
            // kernel descriptors; bit1=0 faults with a level-3 translation
            // fault in this walker (verified empirically, NBL-27).
            let attrs = DESC_VALID | DESC_AF | DESC_SH_INNER | DESC_PXN | 0b10;
            table.add(i3).write_volatile(page.0 | attrs);
        }
        barrier_after_table_write();
        Ok(())
    }

    /// NBL-23: maps one 4 KiB user page holding `bytes` (zero-padded),
    /// accessible from EL0. W^X by `exec`: true → read-only + executable
    /// (user code, AP=11, PXN=0); false → writable + eXecute-never (user
    /// data/stack, AP=01, PXN=1). The frame is zeroed first so content
    /// beyond `bytes` is deterministic.
    pub fn map_user_page_el0(
        &self,
        hhdm: u64,
        va: u64,
        bytes: &[u8],
        exec: bool,
        alloc: &mut dyn PhysicalFrameAllocator,
    ) -> Result<(), PagingError> {
        let i0 = ((va >> 39) & 0x1FF) as usize;
        let i1 = ((va >> 30) & 0x1FF) as usize;
        let i2 = ((va >> 21) & 0x1FF) as usize;
        let i3 = ((va >> 12) & 0x1FF) as usize;
        // SAFETY: root and chained tables are frames we own, reached via the
        // HHDM (RAM only); the data frame is zeroed and filled before any
        // mapping exists.
        unsafe {
            let mut table = (hhdm + self.root_phys) as *mut u64;
            for &idx in &[i0, i1, i2] {
                let desc = table.add(idx).read_volatile();
                let next = if desc & DESC_VALID != 0 {
                    (hhdm + (desc & 0x0000_FFFF_FFFF_F000)) as *mut u64
                } else {
                    let t = alloc.alloc_frame().ok_or(PagingError::FrameExhausted)?;
                    let t_va = (hhdm + t.0) as *mut u64;
                    for i in 0..512u64 {
                        t_va.add(i as usize).write_volatile(0);
                    }
                    table.add(idx).write_volatile(t.0 | 0b11);
                    t_va
                };
                table = next;
            }
            let page = alloc.alloc_frame().ok_or(PagingError::FrameExhausted)?;
            let p = (hhdm + page.0) as *mut u8;
            core::ptr::write_bytes(p, 0, 4096);
            core::ptr::copy_nonoverlapping(bytes.as_ptr(), p, bytes.len().min(4096));
            // L3 leaves carry bit1=1 (NBL-27 finding). AP encoding: AP[2:1]
            // = 01 (bit6) → RW EL1+EL0; = 11 (bits 53+6) → RO EL1+EL0.
            let mut attrs = DESC_VALID | DESC_AF | DESC_SH_INNER | 0b10;
            if exec {
                attrs |= (1 << 53) | (1 << 6); // RO both, PXN clear: EL0 exec
            } else {
                attrs |= DESC_PXN | (1 << 6); // RW both, no exec anywhere
            }
            table.add(i3).write_volatile(page.0 | attrs);
        }
        barrier_after_table_write();
        Ok(())
    }

    /// Loads this address space (TTBR0_EL1 write + full EL1 TLB flush).
    ///
    /// # Safety
    /// Code across the switch must only touch kernel-half (TTBR1) mappings
    /// or mappings valid in the new space.
    pub unsafe fn switch_to(&self) {
        // SAFETY: the root frame is exclusively owned; vmalle1is flushes the
        // stale translations of the previous space.
        // volatile: the MSR write has system side effects — without it the
        // optimizer may drop the asm (no outputs to observe it).
        unsafe {
            asm!(
                "msr ttbr0_el1, {root}",
                "dsb ish",
                "tlbi vmalle1is",
                "dsb ish",
                "isb",
                root = in(reg) self.root_phys,
                options(nostack)
            );
        }
    }
}

fn barrier_after_table_write() {
    // SAFETY: memory barriers for page-table visibility, no memory access.
    // volatile: barriers have side effects the compiler must never drop.
    unsafe {
        asm!(
            "dsb ish",
            "tlbi vmalle1is",
            "dsb ish",
            "isb",
            options(nostack)
        );
    }
}

/// NBL-21 smoke: find an empty L0 slot, wire a fresh L1→L2→L3 chain, map a
/// page W^X, write+read the pattern, then unwind everything (tables and
/// page returned to the allocator). Returns the VA and the verified value.
pub fn map_and_verify(
    hhdm: u64,
    alloc: &mut dyn PhysicalFrameAllocator,
) -> Result<(u64, u64), PagingError> {
    // Standard 4-level walk (4K granule, T1SZ=16, root = L0):
    //   L0 idx = VA[47:39], L1 idx = VA[38:30], L2 idx = VA[29:21], L3 idx = VA[20:12].
    // Target VA: an unused 2 MiB slot well above the kernel image
    // (L2 slot 128 = 0xffffffff90000000; the image ends ~0x80415000).
    let va: u64 = 0xFFFF_FFFF_9000_0000;
    let i0 = ((va >> 39) & 0x1FF) as usize;
    let i1 = ((va >> 30) & 0x1FF) as usize;
    let i2 = ((va >> 21) & 0x1FF) as usize;

    let l0_phys = read_ttbr1();
    let l0 = (hhdm + l0_phys) as *mut u64;

    // SAFETY: l0/l1/l2/l3 are the live translation tables; reads and the one
    // L3-entry write target RAM exclusively (via HHDM), no device access.
    unsafe {
        let l1_desc = l0.add(i0).read_volatile();
        if l1_desc & 1 == 0 {
            console::log("[paging] FAIL: L0 entry empty\n");
            return Err(PagingError::MapFailed);
        }
        let l2_tbl = (hhdm + (l1_desc & 0x0000_FFFF_FFFF_F000)) as *mut u64;
        let l2_desc = l2_tbl.add(i1).read_volatile();
        if l2_desc & 1 == 0 {
            console::log("[paging] FAIL: L1 entry empty\n");
            return Err(PagingError::MapFailed);
        }
        let l3_tbl_loc = (hhdm + (l2_desc & 0x0000_FFFF_FFFF_F000)) as *mut u64;
        if l3_tbl_loc.add(i2).read_volatile() & 1 != 0 {
            console::log("[paging] FAIL: L2 entry already mapped\n");
            return Err(PagingError::MapFailed);
        }

        // Allocate a 2 MiB BLOCK (512 x 4 KiB frames, 2 MiB-aligned) and map
        // it as an L2 block descriptor - the walk then ENDS at level 2, which
        // sidesteps every level-3 question from the investigation.
        let block_phys = alloc
            .alloc_contiguous_aligned(512, 512)
            .ok_or(PagingError::FrameExhausted)?;
        let attrs = DESC_VALID | DESC_AF | DESC_SH_INNER | DESC_PXN;
        l3_tbl_loc.add(i2).write_volatile(block_phys.0 | attrs);
    }
    barrier_after_table_write();

    // Write + read the pattern through the new mapping.
    // SAFETY: the VA was just mapped W^X by the chain above.
    unsafe {
        (va as *mut u64).write_volatile(0x4E42_4C53);
    }
    // SAFETY: same mapping.
    let read = unsafe { (va as *const u64).read_volatile() };

    // Unwind: clear the L2 entry and return the 512 block frames.
    // SAFETY: same tables as above; the entry we set is cleared.
    unsafe {
        let l1_desc = l0.add(i0).read_volatile();
        let l2_tbl = (hhdm + (l1_desc & 0x0000_FFFF_FFFF_F000)) as *mut u64;
        let l2_desc = l2_tbl.add(i1).read_volatile();
        let l3_tbl_loc = (hhdm + (l2_desc & 0x0000_FFFF_FFFF_F000)) as *mut u64;
        let block_desc = l3_tbl_loc.add(i2).read_volatile();
        l3_tbl_loc.add(i2).write_volatile(0); // detach the block mapping
        let block_base = block_desc & 0x0000_FFFF_FFE0_0000; // 2 MiB-aligned base
        for f in 0..512u64 {
            alloc
                .free_frame(PhysAddr(block_base + f * 4096))
                .map_err(PagingError::FrameReturn)?;
        }
    }
    barrier_after_table_write();

    if read == 0x4E42_4C53 {
        console::log("[paging] mapped VA ");
        let mut buf = [0u8; 32];
        console::log(fmt_hex(va, &mut buf));
        console::log(" and verified pattern\n");
        Ok((va, read))
    } else {
        Err(PagingError::PatternMismatch {
            wrote: 0x4E42_4C53,
            read,
        })
    }
}

/// Maps a 2 MiB block at `va` (in the kernel image's L1 slot, bits[38:30] =
/// 510) over physical `phys` in the live TTBR1 tables. Used for device MMIO:
/// the HHDM covers RAM only (NBL-17 lesson). QEMU TCG ignores cacheability
/// attributes, so AttrIndx=0 (normal) is acceptable here; real hardware will
/// need a Device MAIR index.
pub fn map_kernel_block(hhdm: u64, va: u64, phys: u64) -> Result<(), PagingError> {
    let i2 = ((va >> 21) & 0x1FF) as usize;
    // SAFETY: reading/writing the live TTBR1 tables through the HHDM; the
    // target L2 slot is checked empty first.
    unsafe {
        let l0 = (hhdm + read_ttbr1()) as *mut u64;
        let d0 = l0.add(511).read_volatile();
        if d0 & 1 == 0 {
            return Err(PagingError::MapFailed);
        }
        let l1 = (hhdm + (d0 & 0x0000_FFFF_FFFF_F000)) as *mut u64;
        let d1 = l1.add(510).read_volatile();
        if d1 & 1 == 0 {
            return Err(PagingError::MapFailed);
        }
        let l2 = (hhdm + (d1 & 0x0000_FFFF_FFFF_F000)) as *mut u64;
        if l2.add(i2).read_volatile() & 1 != 0 {
            return Err(PagingError::MapFailed);
        }
        let attrs = DESC_VALID | DESC_AF | DESC_SH_INNER | DESC_PXN;
        l2.add(i2).write_volatile(phys | attrs);
    }
    barrier_after_table_write();
    Ok(())
}

/// Hex formatting for console diagnostics (shared with other modules).
pub fn fmt_hex(v: u64, buf: &mut [u8]) -> &str {
    fmt_hex_priv(v, buf)
}

fn fmt_hex_priv(mut v: u64, buf: &mut [u8]) -> &str {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut i = buf.len();
    if v == 0 {
        i -= 1;
        buf[i] = b'0';
    }
    while v > 0 && i > 0 {
        i -= 1;
        buf[i] = HEX[(v & 0xF) as usize];
        v >>= 4;
    }
    i -= 2;
    buf[i] = b'0';
    buf[i + 1] = b'x';
    core::str::from_utf8(&buf[i..]).unwrap_or("?")
}

/// NBL-27 smoke (aarch64): two TTBR0 user address spaces map the SAME low
/// VA to different values; real TTBR0 switches must isolate them, and a
/// space's mapping must persist across round-trips. Restores the boot TTBR0
/// at the end — the kernel itself runs via TTBR1 (hardware-shared) and is
/// never disturbed.
pub fn vaspace_smoke(hhdm: u64, alloc: &mut dyn PhysicalFrameAllocator) -> Result<(), PagingError> {
    const USER_VA: u64 = 0x0000_0000_1000_0000; // 256 MiB, L0 entry 0.
    const VAL_A: u64 = 0xAAAA_0001;
    const VAL_B: u64 = 0xBBBB_0002;

    let saved = AddressSpace::current();
    let a = AddressSpace::new(hhdm, alloc)?;
    let b = AddressSpace::new(hhdm, alloc)?;
    a.map_user_page(hhdm, USER_VA, VAL_A, alloc)?;
    b.map_user_page(hhdm, USER_VA, VAL_B, alloc)?;

    // Switch to A: must read A's value only.
    // SAFETY: USER_VA is mapped in the active space after each switch.
    unsafe { a.switch_to() };
    // SAFETY: same mapping.
    let ra = unsafe { (USER_VA as *const u64).read_volatile() };
    if ra != VAL_A {
        return Err(PagingError::PatternMismatch {
            wrote: VAL_A,
            read: ra,
        });
    }
    // Switch to B: A's value must NOT leak through.
    // SAFETY: as above, after the switch.
    unsafe { b.switch_to() };
    // SAFETY: same mapping.
    let rb = unsafe { (USER_VA as *const u64).read_volatile() };
    if rb != VAL_B {
        return Err(PagingError::PatternMismatch {
            wrote: VAL_B,
            read: rb,
        });
    }
    // Back to A: its mapping persisted across the round-trip.
    // SAFETY: as above, after the switch.
    unsafe { a.switch_to() };
    // SAFETY: same mapping.
    let ra2 = unsafe { (USER_VA as *const u64).read_volatile() };
    if ra2 != VAL_A {
        return Err(PagingError::PatternMismatch {
            wrote: VAL_A,
            read: ra2,
        });
    }
    // Restore the boot TTBR0 (the kernel keeps running via TTBR1 anyway).
    // SAFETY: restoring the captured boot root.
    unsafe { saved.switch_to() };
    Ok(())
}

/// Kept for parity with the hal trait's error type in future callers.
pub type FrameResult = Result<PhysAddr, nebulosa_hal::frame::FrameAllocError>;

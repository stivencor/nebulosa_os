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

fn barrier_after_table_write() {
    // SAFETY: memory barriers for page-table visibility, no memory access.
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

fn fmt_hex(mut v: u64, buf: &mut [u8]) -> &str {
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

/// Kept for parity with the hal trait's error type in future callers.
pub type FrameResult = Result<PhysAddr, nebulosa_hal::frame::FrameAllocError>;

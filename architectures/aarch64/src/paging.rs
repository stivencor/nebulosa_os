//! AArch64 paging (NBL-21): adopt Limine's TTBR1_EL1 tables, find an empty
//! top-level slot, build a fresh L1→L2→L3 chain from the hal frame allocator,
//! and verify a W^X mapping by writing/reading a pattern through the new VA.
//!
//! 4 KiB granule: L0[47:39] L1[38:30] L2[29:21] L3[20:12] off[11:0]. With
//! T1SZ=16 the root is L0 and only indices 256..511 are in the TTBR1 (high)
//! half. Descriptors: table = addr | 0b11; L3 page = addr | valid | AF |
//! inner-shareable | PXN (W^X, AttrIndx=0 = MAIR normal).

use crate::console;
use core::arch::asm;
use nebulosa_hal::boot::PhysAddr;
use nebulosa_hal::frame::PhysicalFrameAllocator;

/// With Limine's T1SZ=18 (TCR_EL1 = 0x4b5103510 → T1SZ=18, dumped as
/// evidence), canonical high-half VAs require VA[47:45] all 1 → L0 indices
/// 448..511. Lower slots produce non-canonical VAs that always fault.
const KERNEL_L0_INDEX: usize = 511;
/// The kernel image's L1 index within L0[511]: low-48 of 0xffffffff80000000
/// is 0xffff80000000 → VA[38:30] = 510.
const KERNEL_L1_INDEX: usize = 510;
const DESC_TABLE: u64 = 0b11;
const DESC_AF: u64 = 1 << 10;
const DESC_SH_INNER: u64 = 0b11 << 8;
const DESC_PXN: u64 = 1 << 54;
const DESC_VALID: u64 = 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PagingError {
    FrameExhausted,
    FrameReturn(nebulosa_hal::frame::FrameAllocError),
    NoEmptyTopLevelSlot,
    PatternMismatch { wrote: u64, read: u64 },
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
    // Adopt the kernel's L0 ? L1 chain: L0[KERNEL_L0_INDEX] holds the kernel
    // image's L1 table, and L1[KERNEL_L1_INDEX] its L2 table. New mappings
    // hang off an empty L2 slot ? safest, because those tables demonstrably
    // back the running kernel.
    let l0_phys = read_ttbr1();
    let l0 = (hhdm + l0_phys) as *mut u64;
    // SAFETY: l0 is the live L0 table; reads have no side effects.
    let l1_phys = unsafe { l0.add(KERNEL_L0_INDEX).read_volatile() } & 0x0000_FFFF_FFFF_F000;
    if l1_phys == 0 {
        return Err(PagingError::NoEmptyTopLevelSlot);
    }
    let l1 = (hhdm + l1_phys) as *mut u64;
    // SAFETY: l1 is a live table page; reads have no side effects.
    let l2_phys = unsafe { l1.add(KERNEL_L1_INDEX).read_volatile() } & 0x0000_FFFF_FFFF_F000;
    if l2_phys == 0 {
        return Err(PagingError::NoEmptyTopLevelSlot);
    }
    let l2 = (hhdm + l2_phys) as *mut u64;

    // EVIDENCE DUMP: root table is 16KB (2048 entries, TG1=16K decoded from
    // TCR). Dump non-zero entries and the granule bits for the record.
    let mut dbuf = [0u8; 32];
    let mut tcr: u64 = 0;
    // SAFETY: system register read, no side effects.
    unsafe { asm!("mrs {}, tcr_el1", out(reg) tcr, options(nostack)) };
    console::log("[paging] TCR TG1=");
    console::log(fmt_hex((tcr >> 30) & 3, &mut dbuf));
    console::log(" T1SZ=");
    console::log(fmt_hex((tcr >> 16) & 0x3F, &mut dbuf));
    console::log("\n");
    for i in 0..2048 {
        // SAFETY: root table reads, no side effects.
        let e = unsafe { l2.add(i).read_volatile() };
        if e != 0 {
            console::log("[paging] root[");
            console::log(fmt_hex(i as u64, &mut dbuf));
            console::log("] = ");
            console::log(fmt_hex(e, &mut dbuf));
            console::log("\n");
        }
    }

    // 1. Find an empty L2 slot (each covers 2 MiB of VA space). Scan from a
    // HIGH index: the kernel's own sections occupy the low slots (evidence:
    // slot 1 = 0xffffffff80200000 was already mapped).
    let mut slot: Option<usize> = None;
    for i in (64..512).rev() {
        // SAFETY: l2 is a live table page; reads have no side effects.
        unsafe {
            if l2.add(i).read_volatile() == 0 {
                slot = Some(i);
                break;
            }
        }
    }
    let Some(k) = slot else {
        return Err(PagingError::NoEmptyTopLevelSlot);
    };

    // 2. Allocate L3 table and the target page frame.
    let l3_phys = alloc.alloc_frame().ok_or(PagingError::FrameExhausted)?;
    let page_phys = alloc.alloc_frame().ok_or(PagingError::FrameExhausted)?;

    // 3. Wire: L2[k] ? L3 ? page (W^X, AF, inner-shareable).
    // SAFETY: freshly allocated frames, exclusively ours until unwound.
    unsafe {
        l2.add(k).write_volatile(l3_phys.0 | DESC_TABLE);
        let l3 = (hhdm + l3_phys.0) as *mut u64;
        l3.write_volatile(page_phys.0 | DESC_VALID | DESC_AF | DESC_SH_INNER | DESC_PXN);
    }
    barrier_after_table_write();

    // 4. VA for L2 slot k (kernel image base + k * 2 MiB).
    let va = 0xFFFFFFFF80000000u64.wrapping_add((k as u64) << 21);

    // 5. Write + read the pattern through the new mapping.
    // SAFETY: the VA was just mapped W^X by the chain above.
    unsafe {
        (va as *mut u64).write_volatile(0x4E42_4C53);
    }
    // SAFETY: same mapping.
    let read = unsafe { (va as *const u64).read_volatile() };

    // 6. Unwind: zero the L2 slot, return every frame, TLBI.
    // SAFETY: frames we allocated above.
    unsafe {
        l2.add(k).write_volatile(0);
        barrier_after_table_write();
    }
    for f in [page_phys, l3_phys] {
        alloc.free_frame(f).map_err(PagingError::FrameReturn)?;
    }

    if read == 0x4E42_4C53 {
        console::log("[paging] mapped VA ");
        let mut buf = [0u8; 32];
        console::log(fmt_hex(va, &mut buf));
        console::log(" (L2 slot ");
        console::log(fmt_hex(k as u64, &mut buf));
        console::log(") and verified pattern\n");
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

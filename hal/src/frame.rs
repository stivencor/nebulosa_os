//! Physical frame allocator (ADR-0004): a bitmap over 4 KiB frames spanning
//! the usable regions of `hal::boot::BootInfo`.
//!
//! Representation is inverted on purpose: **bit = 1 means FREE, bit = 0
//! means used or reserved**. Holes (non-usable regions inside the span) and
//! bits beyond `frames` stay 0 forever, so `alloc` can never hand them out
//! and `free` on them is a typed error (`NotAllocated`) instead of silently
//! corrupting the map. The caller owns the bitmap storage (the boot glue
//! carves it from memory in Fase 5).

use crate::boot::{MemoryRegion, MemoryRegionType, PhysAddr};

/// Frame size managed by this allocator.
pub const FRAME_SIZE: u64 = 4096;

/// Arch-agnostic frame source used by the paging implementations (the
/// arch crates adapt this to their mapper's frame-allocator trait).
pub trait PhysicalFrameAllocator {
    /// Allocates the next free frame, if any.
    fn alloc_frame(&mut self) -> Option<PhysAddr>;
    /// Returns a previously allocated frame to the free set.
    fn free_frame(&mut self, addr: PhysAddr) -> Result<(), FrameAllocError>;
    /// Allocates `count` consecutive free frames aligned to `align_frames`,
    /// if a run exists (for block/large-page mappings).
    fn alloc_contiguous_aligned(&mut self, count: u64, align_frames: u64) -> Option<PhysAddr>;
}

impl PhysicalFrameAllocator for FrameBitmap<'_> {
    fn alloc_frame(&mut self) -> Option<PhysAddr> {
        self.alloc()
    }

    fn free_frame(&mut self, addr: PhysAddr) -> Result<(), FrameAllocError> {
        self.free(addr)
    }

    fn alloc_contiguous_aligned(&mut self, count: u64, align_frames: u64) -> Option<PhysAddr> {
        FrameBitmap::alloc_contiguous_aligned(self, count, align_frames)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FrameAllocError {
    /// Free request for a frame that is not currently allocated.
    NotAllocated,
    /// Free request for a frame outside the managed span.
    OutOfRange(PhysAddr),
    /// Free request whose address is not frame-aligned.
    Unaligned(PhysAddr),
    /// No usable memory in the boot map.
    NoUsableMemory,
    /// reserve_range called with the reserved-range tracker full.
    TooManyReservedRanges,
    /// The bitmap buffer is too small for the managed span.
    BitmapTooSmall {
        needed_words: usize,
        got_words: usize,
    },
    /// reserve_range with `start > end`.
    InvalidRange,
}

pub struct FrameBitmap<'a> {
    bitmap: &'a mut [u64],
    /// Boot map kept for ownership checks in `free` (bit=0 is ambiguous:
    /// it means "used" OR "reserved hole" — only the regions disambiguate).
    regions: &'a [MemoryRegion],
    base: PhysAddr,
    frames: u64,
    /// Frames reserved by the boot map (holes) — never allocatable.
    reserved: u64,
    /// Frames handed out to the caller (does not include holes/overflow).
    allocated: u64,
    /// Ranges reserved via `reserve_range` (bit=0 alone cannot distinguish
    /// "reserved" from "caller-allocated"). Cap documented; the kernel carve
    /// uses exactly one.
    reserved_ranges: [Option<(u64, u64)>; 4],
}

/// Words needed to manage the usable span of `regions`.
pub fn required_words(regions: &[MemoryRegion]) -> Result<usize, FrameAllocError> {
    let (_, frames) = span_of(regions)?;
    Ok(frames.div_ceil(64) as usize)
}

/// Address span `[base, base + frames * FRAME_SIZE)` managed for `regions`.
fn span_of(regions: &[MemoryRegion]) -> Result<(PhysAddr, u64), FrameAllocError> {
    let mut min: Option<u64> = None;
    let mut max: Option<u64> = None;
    for r in regions
        .iter()
        .filter(|r| r.kind == MemoryRegionType::Usable)
    {
        min = Some(min.map_or(r.start.0, |m: u64| m.min(r.start.0)));
        max = Some(max.map_or(r.end().0, |m: u64| m.max(r.end().0)));
    }
    let (Some(min), Some(max)) = (min, max) else {
        return Err(FrameAllocError::NoUsableMemory);
    };
    let frames = (max - min) / FRAME_SIZE;
    if frames == 0 {
        return Err(FrameAllocError::NoUsableMemory);
    }
    Ok((PhysAddr(min), frames))
}

impl<'a> FrameBitmap<'a> {
    /// Builds the allocator over the usable regions of the boot map.
    pub fn new(
        regions: &'a [MemoryRegion],
        bitmap: &'a mut [u64],
    ) -> Result<Self, FrameAllocError> {
        let (base, frames) = span_of(regions)?;
        let needed_words = frames.div_ceil(64) as usize;
        if bitmap.len() < needed_words {
            return Err(FrameAllocError::BitmapTooSmall {
                needed_words,
                got_words: bitmap.len(),
            });
        }

        for w in bitmap.iter_mut() {
            *w = 0;
        }
        let mut this = Self {
            bitmap,
            regions,
            base,
            frames,
            reserved: 0,
            allocated: 0,
            reserved_ranges: [None; 4],
        };
        // Usable frames start free (bit = 1). Holes and overflow bits stay 0.
        for r in regions
            .iter()
            .filter(|r| r.kind == MemoryRegionType::Usable)
        {
            let start = r.start.0.max(base.0);
            let end = r.end().0.min(base.0 + frames * FRAME_SIZE);
            if end > start {
                this.mark_range(start, end);
            }
        }
        // The null frame (physical page 0) is never usable: it overlaps
        // firmware structures on aarch64 and null dereferences everywhere.
        if base.0 < 0x1000 {
            this.mark_range(base.0, 0x1000);
        }
        this.reserved = frames - this.count_free_in_span();
        Ok(this)
    }

    /// Marks `[start, end)` as free (bit = 1) without touching counters.
    fn mark_range(&mut self, start: u64, end: u64) {
        let first = (start - self.base.0) / FRAME_SIZE;
        let last = (end - self.base.0).div_ceil(FRAME_SIZE); // exclusive
        let last = last.min(self.frames);
        for idx in first..last {
            let (wi, bit) = ((idx / 64) as usize, idx % 64);
            if wi >= self.bitmap.len() {
                break;
            }
            self.bitmap[wi] |= 1 << bit;
        }
    }

    /// Counts free bits (1) among real frames (ignoring overflow bits).
    fn count_free_in_span(&self) -> u64 {
        let mut n = 0u64;
        for (wi, w) in self.bitmap.iter().enumerate() {
            for bit in 0..64u32 {
                let idx = wi as u64 * 64 + bit as u64;
                if idx >= self.frames {
                    return n;
                }
                if (w >> bit) & 1 == 1 {
                    n += 1;
                }
            }
        }
        n
    }

    /// Allocates the first free frame, if any.
    pub fn alloc(&mut self) -> Option<PhysAddr> {
        for (wi, w) in self.bitmap.iter_mut().enumerate() {
            if *w != 0 {
                let bit = (*w).trailing_zeros();
                let idx = wi as u64 * 64 + bit as u64;
                if idx >= self.frames {
                    return None; // only overflow bits remain in this word
                }
                *w &= !(1 << bit);
                self.allocated += 1;
                return Some(PhysAddr(self.base.0 + idx * FRAME_SIZE));
            }
        }
        None
    }

    /// Allocates `count` consecutive free frames, if a run exists.
    pub fn alloc_contiguous(&mut self, count: u64) -> Option<PhysAddr> {
        self.alloc_contiguous_aligned(count, 1)
    }

    /// Allocates `count` consecutive free frames starting at an index that is
    /// a multiple of `align_frames` (for block/large-page alignments), if a
    /// run exists. First-fit over aligned candidate starts.
    pub fn alloc_contiguous_aligned(&mut self, count: u64, align_frames: u64) -> Option<PhysAddr> {
        if count == 0 || align_frames == 0 || count > self.free_frames() {
            return None;
        }
        let is_free = |idx: u64| -> bool {
            let (wi, bit) = ((idx / 64) as usize, idx % 64);
            (self.bitmap[wi] >> bit) & 1 == 1
        };
        let mut s = 0u64;
        while s + count <= self.frames {
            if !s.is_multiple_of(align_frames) {
                s += 1;
                continue;
            }
            // Check the run; on a blocked frame, resume past it.
            let mut ok = true;
            let mut i = s;
            while i < s + count {
                if !is_free(i) {
                    ok = false;
                    s = i + 1;
                    break;
                }
                i += 1;
            }
            if ok {
                for i in s..s + count {
                    let (wi, bit) = ((i / 64) as usize, i % 64);
                    self.bitmap[wi] &= !(1 << bit);
                }
                self.allocated += count;
                return Some(PhysAddr(self.base.0 + s * FRAME_SIZE));
            }
        }
        None
    }

    /// Marks `[start, end)` as caller-allocated (e.g. the bitmap storage
    /// carved from a usable region before the allocator existed). Errors on
    /// unaligned/invalid ranges, frames outside the span, outside usable
    /// regions, or frames that are not free.
    pub fn reserve_range(&mut self, start: PhysAddr, end: PhysAddr) -> Result<(), FrameAllocError> {
        if start.0 > end.0 {
            return Err(FrameAllocError::InvalidRange);
        }
        if !start.0.is_multiple_of(FRAME_SIZE) || !end.0.is_multiple_of(FRAME_SIZE) {
            return Err(FrameAllocError::Unaligned(start));
        }
        if start.0 < self.base.0 {
            return Err(FrameAllocError::OutOfRange(start));
        }
        let last_idx = (end.0 - self.base.0) / FRAME_SIZE;
        if last_idx > self.frames {
            return Err(FrameAllocError::OutOfRange(end));
        }
        for idx in ((start.0 - self.base.0) / FRAME_SIZE)..last_idx {
            let addr = PhysAddr(self.base.0 + idx * FRAME_SIZE);
            let (wi, bit) = ((idx / 64) as usize, idx % 64);
            let usable = self
                .regions
                .iter()
                .any(|r| r.kind == MemoryRegionType::Usable && r.contains(addr));
            if !usable {
                return Err(FrameAllocError::NotAllocated);
            }
            if self.bitmap[wi] & (1 << bit) == 0 {
                return Err(FrameAllocError::NotAllocated);
            }
        }
        let count = (end.0 - start.0) / FRAME_SIZE;
        for idx in ((start.0 - self.base.0) / FRAME_SIZE)..last_idx {
            let (wi, bit) = ((idx / 64) as usize, idx % 64);
            self.bitmap[wi] &= !(1 << bit);
        }
        self.allocated += count;
        let slot = self
            .reserved_ranges
            .iter_mut()
            .find(|s| s.is_none())
            .ok_or(FrameAllocError::TooManyReservedRanges)?;
        *slot = Some((start.0, end.0));
        Ok(())
    }

    /// Frees a previously allocated frame.
    pub fn free(&mut self, addr: PhysAddr) -> Result<(), FrameAllocError> {
        if !addr.0.is_multiple_of(FRAME_SIZE) {
            return Err(FrameAllocError::Unaligned(addr));
        }
        if addr.0 < self.base.0 {
            return Err(FrameAllocError::OutOfRange(addr));
        }
        let idx = (addr.0 - self.base.0) / FRAME_SIZE;
        if idx >= self.frames {
            return Err(FrameAllocError::OutOfRange(addr));
        }
        let (wi, bit) = ((idx / 64) as usize, idx % 64);
        // Only frames inside a usable region can be caller-allocated; holes
        // (bit 0 but not usable) must never be freed.
        let usable = self
            .regions
            .iter()
            .any(|r| r.kind == MemoryRegionType::Usable && r.contains(addr));
        if !usable {
            return Err(FrameAllocError::NotAllocated);
        }
        // Frames reserved via reserve_range are kernel-owned forever.
        if self
            .reserved_ranges
            .iter()
            .any(|s| matches!(s, Some((s, e)) if addr.0 >= *s && addr.0 < *e))
        {
            return Err(FrameAllocError::NotAllocated);
        }
        // Bit already 1 = free: never allocated by the caller.
        if self.bitmap[wi] & (1 << bit) != 0 {
            return Err(FrameAllocError::NotAllocated);
        }
        self.bitmap[wi] |= 1 << bit;
        self.allocated -= 1;
        Ok(())
    }

    pub fn total_frames(&self) -> u64 {
        self.frames
    }

    pub fn allocated_frames(&self) -> u64 {
        self.allocated
    }

    pub fn free_frames(&self) -> u64 {
        self.frames - self.reserved - self.allocated
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const USABLE: MemoryRegionType = MemoryRegionType::Usable;
    const RESERVED: MemoryRegionType = MemoryRegionType::Reserved;

    fn region(start: u64, len: u64, kind: MemoryRegionType) -> MemoryRegion {
        MemoryRegion {
            start: PhysAddr(start),
            len,
            kind,
        }
    }

    #[test]
    fn alloc_and_free_roundtrip() {
        let regions = [region(0x1000, 0x3000, USABLE)];
        let mut buf = [0u64; 1];
        let mut alloc = FrameBitmap::new(&regions, &mut buf).unwrap();
        assert_eq!(alloc.total_frames(), 3);

        let f0 = alloc.alloc().unwrap();
        assert_eq!(f0, PhysAddr(0x1000));
        assert_eq!(alloc.allocated_frames(), 1);
        assert_eq!(alloc.free_frames(), 2);

        alloc.free(f0).unwrap();
        assert_eq!(alloc.allocated_frames(), 0);
        // Freed frame is handed out again (first-fit).
        assert_eq!(alloc.alloc().unwrap(), PhysAddr(0x1000));
    }

    #[test]
    fn double_free_is_error() {
        let regions = [region(0x1000, 0x1000, USABLE)];
        let mut buf = [0u64; 1];
        let mut alloc = FrameBitmap::new(&regions, &mut buf).unwrap();
        let f = alloc.alloc().unwrap();
        alloc.free(f).unwrap();
        assert_eq!(alloc.free(f), Err(FrameAllocError::NotAllocated));
    }

    #[test]
    fn unaligned_free_is_error() {
        let regions = [region(0x1000, 0x2000, USABLE)];
        let mut buf = [0u64; 1];
        let mut alloc = FrameBitmap::new(&regions, &mut buf).unwrap();
        assert_eq!(
            alloc.free(PhysAddr(0x1801)),
            Err(FrameAllocError::Unaligned(PhysAddr(0x1801)))
        );
    }

    #[test]
    fn out_of_range_free_is_error() {
        let regions = [region(0x1000, 0x2000, USABLE)];
        let mut buf = [0u64; 1];
        let mut alloc = FrameBitmap::new(&regions, &mut buf).unwrap();
        assert_eq!(
            alloc.free(PhysAddr(0x9000)),
            Err(FrameAllocError::OutOfRange(PhysAddr(0x9000)))
        );
        assert_eq!(
            alloc.free(PhysAddr(0x0)),
            Err(FrameAllocError::OutOfRange(PhysAddr(0x0)))
        );
    }

    #[test]
    fn holes_are_never_allocated() {
        // usable | reserved hole | usable
        let regions = [
            region(0x1000, 0x2000, USABLE),
            region(0x3000, 0x2000, RESERVED),
            region(0x5000, 0x2000, USABLE),
        ];
        let mut buf = [0u64; 1];
        let mut alloc = FrameBitmap::new(&regions, &mut buf).unwrap();
        assert_eq!(alloc.total_frames(), 6);
        // The hole is pre-marked: 2 usable + 2 hole + 2 usable = 4 free.
        assert_eq!(alloc.free_frames(), 4);

        assert_eq!(alloc.alloc().unwrap(), PhysAddr(0x1000));
        assert_eq!(alloc.alloc().unwrap(), PhysAddr(0x2000));
        // Skips the hole.
        assert_eq!(alloc.alloc().unwrap(), PhysAddr(0x5000));
        assert_eq!(alloc.alloc().unwrap(), PhysAddr(0x6000));
        assert!(alloc.alloc().is_none());
        // Freeing a hole address is an error (never allocated by caller).
        assert_eq!(
            alloc.free(PhysAddr(0x3000)),
            Err(FrameAllocError::NotAllocated)
        );
    }

    #[test]
    fn contiguous_respects_holes_and_exhausts() {
        let regions = [
            region(0x1000, 0x2000, USABLE),
            region(0x3000, 0x2000, RESERVED),
            region(0x5000, 0x2000, USABLE),
        ];
        let mut buf = [0u64; 1];
        let mut alloc = FrameBitmap::new(&regions, &mut buf).unwrap();

        // A 2-frame run fits in the first usable region.
        assert_eq!(alloc.alloc_contiguous(2).unwrap(), PhysAddr(0x1000));
        // The next 2-frame run cannot cross the hole: lands after it.
        assert_eq!(alloc.alloc_contiguous(2).unwrap(), PhysAddr(0x5000));
        // Nothing left: only hole frames remain.
        assert!(alloc.alloc_contiguous(1).is_none());
        assert!(alloc.alloc().is_none());
    }

    #[test]
    fn exhaustion_returns_none() {
        let regions = [region(0x1000, 0x2000, USABLE)];
        let mut buf = [0u64; 1];
        let mut alloc = FrameBitmap::new(&regions, &mut buf).unwrap();
        assert!(alloc.alloc().is_some());
        assert!(alloc.alloc().is_some());
        assert!(alloc.alloc().is_none());
        assert_eq!(alloc.allocated_frames(), 2);
        assert_eq!(alloc.free_frames(), 0);
    }

    #[test]
    fn overflow_bits_are_preallocated() {
        // 1 frame → 1 word with 63 overflow bits that must never be handed out.
        let regions = [region(0x1000, 0x1000, USABLE)];
        let mut buf = [0u64; 1];
        let mut alloc = FrameBitmap::new(&regions, &mut buf).unwrap();
        assert_eq!(alloc.total_frames(), 1);
        assert_eq!(alloc.alloc().unwrap(), PhysAddr(0x1000));
        assert!(alloc.alloc().is_none());
        // Freeing an overflow-bit "frame" is out of range.
        assert_eq!(
            alloc.free(PhysAddr(0x1000 + 64 * FRAME_SIZE)),
            Err(FrameAllocError::OutOfRange(PhysAddr(
                0x1000 + 64 * FRAME_SIZE
            )))
        );
    }

    #[test]
    fn bitmap_too_small_is_error() {
        // 2 frames need 1 word, but ask for a 0-word buffer.
        let regions = [region(0x1000, 0x2000, USABLE)];
        let mut buf: [u64; 0] = [];
        assert!(matches!(
            FrameBitmap::new(&regions, &mut buf),
            Err(FrameAllocError::BitmapTooSmall {
                needed_words: 1,
                got_words: 0
            })
        ));
    }

    #[test]
    fn empty_map_is_error() {
        let regions = [region(0x1000, 0x2000, RESERVED)];
        let mut buf = [0u64; 1];
        assert!(matches!(
            FrameBitmap::new(&regions, &mut buf),
            Err(FrameAllocError::NoUsableMemory)
        ));
    }

    #[test]
    fn alloc_contiguous_aligned_skips_to_alignment() {
        // 1025 frames; frame 0 burned. The first 512-frame ALIGNED run starts
        // at frame 512 (a multiple of 512). The region base is 2 MiB-aligned
        // so the returned physical address is 2 MiB-aligned too.
        let regions = [region(0x200000, 1025 * FRAME_SIZE, USABLE)];
        let mut buf = [0u64; 32];
        let mut alloc = FrameBitmap::new(&regions, &mut buf).unwrap();
        // Burn frame 0 so index 0 can't serve an aligned 512-run.
        assert!(alloc.alloc().is_some());
        // 512-frame aligned run: physical address must be 2 MiB-aligned.
        let base = alloc
            .alloc_contiguous_aligned(512, 512)
            .expect("aligned run available");
        assert_eq!(base.0 % (512 * FRAME_SIZE), 0);
    }

    #[test]
    fn multi_word_bitmap_is_supported() {
        // 130 frames → 3 words; exhaust via alloc and check the last frame.
        let regions = [region(0x1000, 130 * FRAME_SIZE, USABLE)];
        let mut buf = [0u64; 3];
        let mut alloc = FrameBitmap::new(&regions, &mut buf).unwrap();
        for _ in 0..130 {
            assert!(alloc.alloc().is_some());
        }
        assert!(alloc.alloc().is_none());
        // Last frame address: base + 129 * 4096.
        alloc.free(PhysAddr(0x1000 + 129 * FRAME_SIZE)).unwrap();
        assert_eq!(alloc.alloc().unwrap(), PhysAddr(0x1000 + 129 * FRAME_SIZE));
    }

    #[test]
    fn reserved_range_is_never_allocated_and_counts() {
        // 4 frames; reserve the last 2 for kernel data.
        let regions = [region(0x1000, 4 * FRAME_SIZE, USABLE)];
        let mut buf = [0u64; 1];
        let mut alloc = FrameBitmap::new(&regions, &mut buf).unwrap();
        alloc
            .reserve_range(PhysAddr(0x2000), PhysAddr(0x4000))
            .unwrap();
        assert_eq!(alloc.allocated_frames(), 2);
        assert_eq!(alloc.free_frames(), 2);
        // alloc skips the reserved frames.
        assert_eq!(alloc.alloc().unwrap(), PhysAddr(0x1000));
        // Frame 3 (0x4000) is after the reserved range and still free.
        assert_eq!(alloc.alloc().unwrap(), PhysAddr(0x4000));
        assert!(alloc.alloc().is_none());
        // Double reserve is an error (frames no longer free).
        assert_eq!(
            alloc.reserve_range(PhysAddr(0x2000), PhysAddr(0x4000)),
            Err(FrameAllocError::NotAllocated)
        );
        // Freeing a reserved frame is an error (caller never owned it).
        assert_eq!(
            alloc.free(PhysAddr(0x2000)),
            Err(FrameAllocError::NotAllocated)
        );
    }

    #[test]
    fn reserve_range_validates_input() {
        // usable | hole | usable → the hole sits INSIDE the managed span.
        let regions = [
            region(0x1000, 0x2000, USABLE),
            region(0x3000, 0x1000, RESERVED),
            region(0x4000, 0x1000, USABLE),
        ];
        let mut buf = [0u64; 1];
        let mut alloc = FrameBitmap::new(&regions, &mut buf).unwrap();
        // Inverted order.
        assert_eq!(
            alloc.reserve_range(PhysAddr(0x2000), PhysAddr(0x1000)),
            Err(FrameAllocError::InvalidRange)
        );
        // Unaligned.
        assert_eq!(
            alloc.reserve_range(PhysAddr(0x1800), PhysAddr(0x2000)),
            Err(FrameAllocError::Unaligned(PhysAddr(0x1800)))
        );
        // Outside the span (span = 0x1000..0x5000).
        assert_eq!(
            alloc.reserve_range(PhysAddr(0x5000), PhysAddr(0x6000)),
            Err(FrameAllocError::OutOfRange(PhysAddr(0x6000)))
        );
        // Over a hole (inside the span, but not usable).
        assert_eq!(
            alloc.reserve_range(PhysAddr(0x3000), PhysAddr(0x4000)),
            Err(FrameAllocError::NotAllocated)
        );
    }

    #[test]
    fn required_words_matches_bitmap_needs() {
        let one_frame = [region(0x1000, FRAME_SIZE, USABLE)];
        assert_eq!(required_words(&one_frame), Ok(1));
        let sixty_five = [region(0x1000, 65 * FRAME_SIZE, USABLE)];
        assert_eq!(required_words(&sixty_five), Ok(2));
        let no_usable = [region(0x1000, FRAME_SIZE, RESERVED)];
        assert_eq!(
            required_words(&no_usable),
            Err(FrameAllocError::NoUsableMemory)
        );
    }
}

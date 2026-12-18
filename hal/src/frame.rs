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
    /// The bitmap buffer is too small for the managed span.
    BitmapTooSmall {
        needed_words: usize,
        got_words: usize,
    },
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
}

impl<'a> FrameBitmap<'a> {
    /// Builds the allocator over the usable regions of the boot map.
    pub fn new(
        regions: &'a [MemoryRegion],
        bitmap: &'a mut [u64],
    ) -> Result<Self, FrameAllocError> {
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

        let base = PhysAddr(min);
        let frames = (max - min) / FRAME_SIZE;
        if frames == 0 {
            return Err(FrameAllocError::NoUsableMemory);
        }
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
        if count == 0 || count > self.free_frames() {
            return None;
        }
        let mut run = 0u64;
        for idx in 0..self.frames {
            let (wi, bit) = ((idx / 64) as usize, idx % 64);
            if (self.bitmap[wi] >> bit) & 1 == 0 {
                run = 0;
                continue;
            }
            run += 1;
            if run == count {
                let start_idx = idx + 1 - count;
                for i in start_idx..=idx {
                    let (wi, bit) = ((i / 64) as usize, i % 64);
                    self.bitmap[wi] &= !(1 << bit);
                }
                self.allocated += count;
                return Some(PhysAddr(self.base.0 + start_idx * FRAME_SIZE));
            }
        }
        None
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
}

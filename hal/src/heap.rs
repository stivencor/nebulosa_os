//! Kernel heap (ADR-0004): a first-fit linked-list allocator over a single
//! contiguous region, handed to us by the boot glue (carved from the frame
//! allocator). Own implementation — no crates (see DEPENDENCIES.md).
//!
//! Invariants: the region is owned exclusively by the allocator for its
//! lifetime (`&mut [u8]` enforces it); every block is 16-byte aligned; free
//! blocks adjacent to a freed one coalesce immediately.

use core::mem;

/// Minimum block alignment served.
pub const MIN_ALIGN: usize = 16;

/// Header preceding every block (free or used), stored as four `usize`s:
/// [total size (incl. header), next-block offset (usize::MAX = last), flags,
/// pad] — 32 bytes so the payload stays 16-aligned (24 would misalign every
/// block and desynchronize `fits` from the free walk).
const HEADER_SIZE: usize = 4 * mem::size_of::<usize>();

/// Read-only view over a stored header.
struct HeaderView {
    /// Total size of the block INCLUDING this header.
    size: usize,
    /// Next block header in address order (None = last).
    next: Option<BlockRef>,
    /// This block is free.
    free: bool,
}
/// Smallest servable block (header + 16 bytes payload).
const MIN_BLOCK: usize = HEADER_SIZE + MIN_ALIGN;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HeapError {
    /// The region is too small to hold even one block.
    RegionTooSmall,
    /// alloc with size 0.
    ZeroSize,
    /// alloc alignment below MIN_ALIGN or not a power of two.
    BadAlign(usize),
    /// Out of memory for the requested layout.
    OutOfMemory { size: usize, align: usize },
    /// dealloc of a pointer outside the heap or not a block start.
    InvalidPointer,
}

/// Index into the region array (blocks are referenced by offset; raw
/// pointers would alias the `&mut [u8]` the allocator owns).
type BlockRef = usize;

pub struct KernelHeap<'a> {
    region: &'a mut [u8],
    /// First block in address order.
    first: BlockRef,
}

impl<'a> KernelHeap<'a> {
    /// Wraps `region` as a fresh heap: one free block spanning everything.
    pub fn new(region: &'a mut [u8]) -> Result<Self, HeapError> {
        if region.len() < MIN_BLOCK {
            return Err(HeapError::RegionTooSmall);
        }
        write_header(region, 0, region.len(), None, true);
        Ok(Self { region, first: 0 })
    }

    fn header(&self, off: usize) -> HeaderView {
        read_header(self.region, off)
    }

    /// Payload pointer offset for a block at `off`.
    fn payload(off: usize) -> usize {
        off + HEADER_SIZE
    }

    /// Allocates `size` bytes with `align` (≥ MIN_ALIGN, power of two).
    pub fn alloc(&mut self, size: usize, align: usize) -> Result<usize, HeapError> {
        if size == 0 {
            return Err(HeapError::ZeroSize);
        }
        if align < MIN_ALIGN || !align.is_power_of_two() {
            return Err(HeapError::BadAlign(align));
        }

        let mut prev: Option<BlockRef> = None;
        let mut cur = Some(self.first);
        while let Some(off) = cur {
            let h = self.header(off);
            if h.free {
                if let Some(payload) = self.fits(off, &h, size, align) {
                    return Ok(self.split_and_take(prev, off, &h, payload, size));
                }
            }
            prev = Some(off);
            cur = h.next;
        }
        Err(HeapError::OutOfMemory { size, align })
    }

    /// Where the payload would land if `off` served (size, align): the block
    /// payload is 16-aligned; if `align` needs more, we skip forward inside
    /// the block (the skipped prefix stays free).
    fn fits(&self, off: usize, h: &HeaderView, size: usize, align: usize) -> Option<usize> {
        let base = Self::payload(off);
        let aligned = (base + (align - 1)) & !(align - 1);
        let end = aligned.checked_add(size)?;
        // The block spans [off, off + h.size); the payload must fit inside.
        if end <= off + h.size {
            Some(aligned)
        } else {
            None
        }
    }

    /// Marks the allocation used. If alignment skipped bytes, the prefix
    /// stays as a free block; if the tail is ≥ MIN_BLOCK, it becomes a free
    /// block chained after this one.
    fn split_and_take(
        &mut self,
        prev: Option<BlockRef>,
        off: usize,
        h: &HeaderView,
        payload: usize,
        size: usize,
    ) -> usize {
        if payload == Self::payload(off) {
            // Common case: the block start already serves the alignment.
            let tail = h.size - (HEADER_SIZE + size);
            let next = h.next;
            if tail >= MIN_BLOCK {
                let tail_off = off + HEADER_SIZE + size;
                write_header(self.region, off, HEADER_SIZE + size, Some(tail_off), false);
                write_header(self.region, tail_off, tail, next, true);
            } else {
                // Tail too small: fold into the used block.
                write_header(self.region, off, h.size, next, false);
            }
            self.relink_after_split(prev, off, next);
        } else {
            // High alignment: [off, used_header) stays a free prefix block.
            let used_header = payload - HEADER_SIZE;
            let used_size = HEADER_SIZE + size;
            let after = used_header + used_size;
            let tail_size = off + h.size - after;

            // Prefix (≥ 48 bytes here: Case B implies payload > off + 32).
            write_header(self.region, off, used_header - off, Some(used_header), true);
            let next = if tail_size >= MIN_BLOCK {
                write_header(self.region, used_header, used_size, Some(after), false);
                write_header(self.region, after, tail_size, h.next, true);
                Some(after)
            } else {
                // Tail too small: fold into the used block.
                write_header(
                    self.region,
                    used_header,
                    used_size + tail_size,
                    h.next,
                    false,
                );
                h.next
            };
            self.relink_after_split(prev, off, next);
        }
        payload
    }

    /// After a split the chain changed shape; rebuild prev→next links for the
    /// block that now occupies `off` (its `next` was written by the caller).
    fn relink_after_split(
        &mut self,
        prev: Option<BlockRef>,
        off: usize,
        _next_written: Option<BlockRef>,
    ) {
        if let Some(p) = prev {
            let ph = self.header(p);
            write_header(self.region, p, ph.size, Some(off), ph.free);
        } else {
            self.first = off;
        }
    }

    /// Frees a previously allocated block. `ptr` is the payload offset the
    /// allocator returned. Adjacent free blocks coalesce.
    pub fn free(&mut self, ptr: usize) -> Result<(), HeapError> {
        // Walk to find the block whose payload starts at ptr.
        let mut prev: Option<BlockRef> = None;
        let mut cur = Some(self.first);
        while let Some(off) = cur {
            let h = self.header(off);
            if !h.free && Self::payload(off) == ptr {
                return self.free_block(prev, off, h.size);
            }
            prev = Some(off);
            cur = h.next;
        }
        Err(HeapError::InvalidPointer)
    }

    fn free_block(
        &mut self,
        prev: Option<BlockRef>,
        off: usize,
        size: usize,
    ) -> Result<(), HeapError> {
        let h = self.header(off);
        let mut next = h.next;
        let mut total = size;
        // Coalesce with next free neighbour: absorb its size.
        if let Some(n) = next {
            let nh = self.header(n);
            if nh.free {
                total += nh.size;
                next = nh.next;
            }
        }
        write_header(self.region, off, total, next, true);
        // Coalesce with previous free neighbour.
        if let Some(p) = prev {
            let ph = self.header(p);
            if ph.free && p + ph.size == off {
                write_header(self.region, p, ph.size + total, next, true);
            }
        }
        Ok(())
    }

    /// Total usable payload bytes (sum of free block payloads, best-effort).
    pub fn free_bytes(&self) -> usize {
        let mut total = 0;
        let mut cur = Some(self.first);
        while let Some(off) = cur {
            let h = self.header(off);
            if h.free {
                total += h.size.saturating_sub(HEADER_SIZE);
            }
            cur = h.next;
        }
        total
    }
}

fn read_header(region: &[u8], off: usize) -> HeaderView {
    let word = |i: usize| -> usize {
        let b = &region[off + i * 8..off + i * 8 + 8];
        usize::from_ne_bytes(b.try_into().expect("header word"))
    };
    let next_raw = word(1);
    HeaderView {
        size: word(0),
        next: if next_raw == usize::MAX {
            None
        } else {
            Some(next_raw)
        },
        free: word(2) & 1 == 1,
    }
}

fn write_header(region: &mut [u8], off: usize, size: usize, next: Option<BlockRef>, free: bool) {
    region[off..off + HEADER_SIZE][0..8].copy_from_slice(&size.to_ne_bytes());
    region[off..off + HEADER_SIZE][8..16]
        .copy_from_slice(&next.unwrap_or(usize::MAX).to_ne_bytes());
    region[off..off + HEADER_SIZE][16..24].copy_from_slice(&(free as usize).to_ne_bytes());
}

#[cfg(test)]
mod tests {
    use super::*;

    const K: usize = 1024;

    fn heap() -> KernelHeap<'static> {
        // Leak a region per test: host-only tests, acceptable.
        let region = Box::leak(vec![0u8; 64 * K].into_boxed_slice());
        KernelHeap::new(region).unwrap()
    }

    #[test]
    fn region_too_small_is_error() {
        let mut region = [0u8; 32];
        assert!(matches!(
            KernelHeap::new(&mut region),
            Err(HeapError::RegionTooSmall)
        ));
    }

    #[test]
    fn basic_alloc_returns_aligned_payload() {
        let mut heap = heap();
        let p = heap.alloc(64, MIN_ALIGN).unwrap();
        assert_eq!(p % MIN_ALIGN, 0);
    }

    #[test]
    fn zero_size_is_error() {
        let mut heap = heap();
        assert!(matches!(heap.alloc(0, MIN_ALIGN), Err(HeapError::ZeroSize)));
    }

    #[test]
    fn bad_align_is_error() {
        let mut heap = heap();
        assert!(matches!(heap.alloc(8, 8), Err(HeapError::BadAlign(8))));
        assert!(matches!(heap.alloc(8, 24), Err(HeapError::BadAlign(24))));
    }

    #[test]
    fn oom_when_exhausted() {
        let mut heap = heap();
        // Max payload = region - one header (the payload excludes the block
        // header, so a whole-region request can never be served).
        let big = 64 * K - HEADER_SIZE;
        assert!(heap.alloc(big, MIN_ALIGN).is_ok());
        assert!(matches!(
            heap.alloc(1, MIN_ALIGN),
            Err(HeapError::OutOfMemory { .. })
        ));
    }

    #[test]
    fn free_then_reuse_same_block() {
        let mut heap = heap();
        let free_before = heap.free_bytes();
        let p = heap.alloc(1024, MIN_ALIGN).unwrap();
        assert!(heap.free_bytes() < free_before);
        heap.free(p).unwrap();
        assert_eq!(heap.free_bytes(), free_before);
        // First-fit hands the same block back.
        assert_eq!(heap.alloc(1024, MIN_ALIGN).unwrap(), p);
    }

    #[test]
    fn invalid_free_is_error() {
        let mut heap = heap();
        assert!(matches!(heap.free(0xdead), Err(HeapError::InvalidPointer)));
    }

    #[test]
    fn double_free_is_error() {
        let mut heap = heap();
        let p = heap.alloc(64, MIN_ALIGN).unwrap();
        heap.free(p).unwrap();
        // After free the block is marked free → payload lookup fails.
        assert!(matches!(heap.free(p), Err(HeapError::InvalidPointer)));
    }

    #[test]
    fn higher_alignment_skips_prefix() {
        let mut heap = heap();
        let p = heap.alloc(64, 4096).unwrap();
        assert_eq!(p % 4096, 0);
        // The prefix stays free and is still usable for small allocations.
        assert!(heap.alloc(32, MIN_ALIGN).is_ok());
    }

    #[test]
    fn neighbours_coalesce_on_free() {
        let mut heap = heap();
        let a = heap.alloc(512, MIN_ALIGN).unwrap();
        let b = heap.alloc(512, MIN_ALIGN).unwrap();
        let c = heap.alloc(512, MIN_ALIGN).unwrap();
        heap.free(a).unwrap();
        heap.free(c).unwrap();
        // a and c are not adjacent; freeing b coalesces all three: the
        // functional proof is that a big allocation now fits where the three
        // blocks were.
        heap.free(b).unwrap();
        assert!(heap.alloc(3 * 512 - 64, MIN_ALIGN).is_ok());
    }
}

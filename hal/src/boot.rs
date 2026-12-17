//! Arch-agnostic boot handoff contract (NBL-4, ADR-0002).
//!
//! The kernel consumes this `BootInfo` — never the boot provider's types.
//! The boot glue (kernel crate) translates Limine responses into these
//! types, so the boot provider can be replaced without touching the kernel.

/// Physical address (identity-mapped view of RAM and devices).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PhysAddr(pub u64);

impl PhysAddr {
    pub const fn as_u64(self) -> u64 {
        self.0
    }
}

/// Virtual address in the kernel's higher-half mapping.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VirtAddr(pub u64);

impl VirtAddr {
    pub const fn as_u64(self) -> u64 {
        self.0
    }
}

/// Byte order of a pixel inside the framebuffer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PixelFormat {
    /// Red in the lowest byte.
    Rgb,
    /// Blue in the lowest byte.
    Bgr,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MemoryRegionType {
    Usable,
    Reserved,
    AcpiReclaimable,
    AcpiNvs,
    BadMemory,
    BootloaderReclaimable,
    KernelAndModules,
    Framebuffer,
    /// Provider-specific reserved mapping (treated as Reserved).
    MappedReserved,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MemoryRegion {
    pub start: PhysAddr,
    pub len: u64,
    pub kind: MemoryRegionType,
}

impl MemoryRegion {
    /// Zero-length placeholder used to pre-allocate region buffers.
    pub const EMPTY: MemoryRegion = MemoryRegion {
        start: PhysAddr(0),
        len: 0,
        kind: MemoryRegionType::Reserved,
    };

    pub const fn end(&self) -> PhysAddr {
        PhysAddr(self.start.0 + self.len)
    }

    pub fn contains(&self, addr: PhysAddr) -> bool {
        addr.0 >= self.start.0 && addr.0 < self.start.0.saturating_add(self.len)
    }
}

/// Linear framebuffer handed over by the boot path.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FramebufferInfo {
    pub base: PhysAddr,
    pub width: u32,
    pub height: u32,
    /// Pixels per scanline (not bytes).
    pub stride_px: u32,
    pub bpp: u8,
    pub format: PixelFormat,
}

impl FramebufferInfo {
    /// Bytes per scanline.
    pub const fn stride_bytes(&self) -> u64 {
        self.stride_px as u64 * (self.bpp as u64 / 8)
    }
}

/// Boot handoff contract: what the kernel is allowed to know about the
/// machine, expressed only in Nebulosa types.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BootInfo<'a> {
    /// Higher-half direct map offset: `virt = phys + hhdm_offset`.
    pub hhdm_offset: u64,
    pub memory_regions: &'a [MemoryRegion],
    pub framebuffer: Option<FramebufferInfo>,
}

impl BootInfo<'_> {
    /// Regions the kernel may allocate physical frames from.
    pub fn usable_regions(&self) -> impl Iterator<Item = &MemoryRegion> + '_ {
        self.memory_regions
            .iter()
            .filter(|r| r.kind == MemoryRegionType::Usable)
    }

    /// Total usable physical memory in bytes.
    pub fn total_usable_bytes(&self) -> u64 {
        self.usable_regions().map(|r| r.len).sum()
    }

    /// The region containing `addr`, if any.
    pub fn region_containing(&self, addr: PhysAddr) -> Option<&MemoryRegion> {
        self.memory_regions.iter().find(|r| r.contains(addr))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Synthetic map: usable RAM, a reserved hole, and a framebuffer.
    fn synthetic_regions() -> [MemoryRegion; 4] {
        [
            MemoryRegion {
                start: PhysAddr(0x1000),
                len: 0x100_000,
                kind: MemoryRegionType::Usable,
            },
            MemoryRegion {
                start: PhysAddr(0x101_000),
                len: 0x10_000,
                kind: MemoryRegionType::Reserved,
            },
            MemoryRegion {
                start: PhysAddr(0x200_000),
                len: 0x1_000,
                kind: MemoryRegionType::Usable,
            },
            MemoryRegion {
                start: PhysAddr(0xfd00_0000),
                len: 0x1000,
                kind: MemoryRegionType::Framebuffer,
            },
        ]
    }

    #[test]
    fn usable_regions_filters_by_kind() {
        let regions = synthetic_regions();
        let boot = BootInfo {
            hhdm_offset: 0xffff_8000_0000_0000,
            memory_regions: &regions,
            framebuffer: None,
        };
        assert_eq!(boot.usable_regions().count(), 2);
        assert_eq!(boot.total_usable_bytes(), 0x100_000 + 0x1_000);
    }

    #[test]
    fn region_containing_hits_misses_and_edges() {
        let regions = synthetic_regions();
        let boot = BootInfo {
            hhdm_offset: 0,
            memory_regions: &regions,
            framebuffer: None,
        };
        // Start (inclusive) and last byte (end is exclusive).
        assert_eq!(
            boot.region_containing(PhysAddr(0x1000)).unwrap().kind,
            MemoryRegionType::Usable
        );
        assert_eq!(
            boot.region_containing(PhysAddr(0x100_fff)).unwrap().len,
            0x100_000
        );
        // End is exclusive: first byte of the reserved hole.
        assert_eq!(
            boot.region_containing(PhysAddr(0x101_000)).unwrap().kind,
            MemoryRegionType::Reserved
        );
        // Below all regions.
        assert!(boot.region_containing(PhysAddr(0)).is_none());
    }

    #[test]
    fn empty_map_is_safe() {
        let boot: BootInfo<'_> = BootInfo {
            hhdm_offset: 0,
            memory_regions: &[],
            framebuffer: None,
        };
        assert_eq!(boot.usable_regions().count(), 0);
        assert_eq!(boot.total_usable_bytes(), 0);
        assert!(boot.region_containing(PhysAddr(0x1000)).is_none());
    }

    #[test]
    fn region_end_and_contains_beyond_end() {
        let r = MemoryRegion {
            start: PhysAddr(0x1000),
            len: 0x1000,
            kind: MemoryRegionType::Usable,
        };
        assert_eq!(r.end(), PhysAddr(0x2000));
        assert!(r.contains(PhysAddr(0x1fff)));
        assert!(!r.contains(PhysAddr(0x2000)));
    }

    #[test]
    fn framebuffer_stride_in_bytes() {
        let fb = FramebufferInfo {
            base: PhysAddr(0xfd00_0000),
            width: 1280,
            height: 800,
            stride_px: 1280,
            bpp: 32,
            format: PixelFormat::Bgr,
        };
        assert_eq!(fb.stride_bytes(), 1280 * 4);
    }
}

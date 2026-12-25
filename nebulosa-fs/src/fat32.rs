//! FAT32 read-only parser (NBL-41): pure logic over a `BlockRead` sector
//! source — no register access, host-testable, fuzz-safe.
//!
//! Fuzz-safety rules: every array index is bounds-checked, cluster chains
//! are bounded by the BPB's total cluster count, no unwraps on disk data —
//! corrupt images produce `FsError`, never panics.
//!
//! Spike scope: 512-byte sectors, read-only, 8.3 names (LFN entries are
//! skipped), root directory only (no subdirectories).

use crate::{Filesystem, FsError};

/// A sector source (in-memory disk for tests, AHCI in the kernel).
pub trait BlockRead {
    fn read_sector(&mut self, lba: u32, buf: &mut [u8; 512]) -> Result<(), FsError>;
}

/// Parsed BPB values the parser needs.
#[derive(Debug, Clone, Copy)]
struct Bpb {
    secs_per_cluster: u32,
    reserved: u32,
    nfats: u32,
    fat_sectors: u32,
    total_sectors: u32,
    root_cluster: u32,
}

/// A cached root-directory entry.
#[derive(Debug, Clone, Copy)]
pub struct DirEntry {
    pub name: [u8; 12], // 8.3 padded
    pub name_len: usize,
    pub cluster: u32,
    pub size: u32,
}

impl DirEntry {
    pub fn name(&self) -> &str {
        core::str::from_utf8(&self.name[..self.name_len]).unwrap_or("?")
    }
}

/// Maximum root entries cached (bounded spike).
pub const MAX_ENTRIES: usize = 32;

const EOC_MIN: u32 = 0x0FFF_FFF8;
const ATTR_LFN: u8 = 0x0F;
const ATTR_VOLUME: u8 = 0x08;
const MAX_NAME_83: usize = 12;

/// FAT32 read-only filesystem.
pub struct Fat32<B: BlockRead> {
    block: B,
    bpb: Bpb,
    entries: [Option<DirEntry>; MAX_ENTRIES],
    count: usize,
}

impl<B: BlockRead> Fat32<B> {
    /// Reads and validates the BPB (boot sector), then caches the root
    /// directory entries. Returns `FsError` on any malformed input.
    pub fn mount(mut block: B) -> Result<Self, FsError> {
        let mut sec = [0u8; 512];
        block.read_sector(0, &mut sec)?;

        let rd16 = |o: usize| u16::from_le_bytes([sec[o], sec[o + 1]]);
        let rd32 = |o: usize| u32::from_le_bytes([sec[o], sec[o + 1], sec[o + 2], sec[o + 3]]);

        // Boot signature: mutations of it are the fuzz canary.
        if sec[510] != 0x55 || sec[511] != 0xAA {
            return Err(FsError::InvalidImage);
        }
        if rd16(11) != 512 {
            return Err(FsError::InvalidImage);
        }
        let secs_per_cluster = sec[13] as u32;
        let reserved = rd16(14) as u32;
        let nfats = sec[16] as u32;
        let total_sectors = u32::from(rd16(19)).max(rd32(32));
        let fat_sectors = u32::from(rd16(22)).max(rd32(36));
        let root_cluster = rd32(44);

        if secs_per_cluster == 0
            || !secs_per_cluster.is_power_of_two()
            || reserved == 0
            || nfats == 0
            || fat_sectors == 0
            || total_sectors == 0
            || root_cluster < 2
        {
            return Err(FsError::InvalidImage);
        }
        let bpb = Bpb {
            secs_per_cluster,
            reserved,
            nfats,
            fat_sectors,
            total_sectors,
            root_cluster,
        };

        let mut fs = Self {
            block,
            bpb,
            entries: [None; MAX_ENTRIES],
            count: 0,
        };
        fs.cache_root()?;
        Ok(fs)
    }

    fn cluster_lba(&self, cluster: u32) -> u32 {
        let data_start = self.bpb.reserved + self.bpb.nfats * self.bpb.fat_sectors;
        data_start + (cluster - 2) * self.bpb.secs_per_cluster
    }

    /// Reads the FAT entry for `cluster` (32-bit; upper 4 bits masked).
    fn fat_entry(&mut self, cluster: u32) -> Result<u32, FsError> {
        let offset = cluster * 4;
        let lba = self.bpb.reserved + offset / 512;
        let idx = (offset % 512) as usize;
        let mut sec = [0u8; 512];
        self.block.read_sector(lba, &mut sec)?;
        Ok(u32::from_le_bytes([sec[idx], sec[idx + 1], sec[idx + 2], sec[idx + 3]]) & 0x0FFF_FFFF)
    }

    /// Reads the cluster chain into `buf`; returns bytes copied. Bounded by
    /// the BPB total cluster count (fuzz-safe against circular chains).
    fn read_chain(&mut self, start: u32, buf: &mut [u8]) -> Result<usize, FsError> {
        let max_clusters = (self.bpb.total_sectors
            - (self.bpb.reserved + self.bpb.nfats * self.bpb.fat_sectors))
            / self.bpb.secs_per_cluster;
        let mut cluster = start;
        let mut copied = 0usize;
        let mut sec = [0u8; 512];
        for _ in 0..=max_clusters {
            let base_lba = self.cluster_lba(cluster);
            for off in 0..self.bpb.secs_per_cluster {
                self.block.read_sector(base_lba + off, &mut sec)?;
                let take = (buf.len() - copied).min(512);
                buf[copied..copied + take].copy_from_slice(&sec[..take]);
                copied += take;
                if copied == buf.len() {
                    return Ok(copied);
                }
            }
            let next = self.fat_entry(cluster)?;
            if !(2..EOC_MIN).contains(&next) {
                break;
            }
            cluster = next;
        }
        Ok(copied)
    }

    /// Walks the root directory cluster chain and caches 8.3 entries.
    fn cache_root(&mut self) -> Result<(), FsError> {
        let mut dir = [0u8; 512];
        let max_clusters = (self.bpb.total_sectors
            - (self.bpb.reserved + self.bpb.nfats * self.bpb.fat_sectors))
            / self.bpb.secs_per_cluster;
        let mut cluster = self.bpb.root_cluster;
        for _ in 0..=max_clusters {
            let base_lba = self.cluster_lba(cluster);
            for off in 0..self.bpb.secs_per_cluster {
                self.block.read_sector(base_lba + off, &mut dir)?;
                for e in 0..16u32 {
                    let base = (e * 32) as usize;
                    let first = dir[base];
                    if first == 0x00 {
                        return Ok(()); // end of directory
                    }
                    if first == 0xE5 {
                        continue; // deleted
                    }
                    let attr = dir[base + 11];
                    if attr == ATTR_LFN || attr & ATTR_VOLUME != 0 {
                        continue; // LFN / volume label
                    }
                    if self.count >= MAX_ENTRIES {
                        return Ok(()); // cache full: bounded spike
                    }
                    // 8.3 name: bytes 0-7 + 8-10, spaces trimmed.
                    let mut name = [0u8; MAX_NAME_83];
                    let mut nl = 0usize;
                    for k in 0..8 {
                        if dir[base + k] != b' ' {
                            name[nl] = dir[base + k];
                            nl += 1;
                        }
                    }
                    if dir[base + 8] != b' ' {
                        name[nl] = b'.';
                        nl += 1;
                        for k in 8..11 {
                            if dir[base + k] != b' ' {
                                name[nl] = dir[base + k];
                                nl += 1;
                            }
                        }
                    }
                    let cluster_lo = u32::from(dir[base + 26]) | (u32::from(dir[base + 27]) << 8);
                    let cluster_hi = u32::from(dir[base + 20]) | (u32::from(dir[base + 21]) << 8);
                    let size = u32::from_le_bytes([
                        dir[base + 28],
                        dir[base + 29],
                        dir[base + 30],
                        dir[base + 31],
                    ]);
                    self.entries[self.count] = Some(DirEntry {
                        name,
                        name_len: nl,
                        cluster: (cluster_hi << 16) | cluster_lo,
                        size,
                    });
                    self.count += 1;
                }
            }
            let next = self.fat_entry(cluster)?;
            if !(2..EOC_MIN).contains(&next) {
                return Ok(());
            }
            cluster = next;
        }
        Ok(())
    }

    fn find(&self, name: &str) -> Option<(u32, u32)> {
        (0..self.count).find_map(|i| {
            let e = self.entries[i].as_ref()?;
            (e.name() == name).then_some((e.cluster, e.size))
        })
    }
}

impl<B: BlockRead> Filesystem for Fat32<B> {
    fn create(&mut self, _name: &str) -> Result<(), FsError> {
        Err(FsError::ReadOnly)
    }

    fn write(&mut self, _name: &str, _data: &[u8]) -> Result<usize, FsError> {
        Err(FsError::ReadOnly)
    }

    /// Sector I/O requires `&mut self` (BlockRead): routed through
    /// `read_file`, the `&mut` entry point of this backend.
    fn read(&self, _name: &str, _buf: &mut [u8]) -> Result<usize, FsError> {
        Err(FsError::ReadOnly)
    }

    fn file_count(&self) -> usize {
        self.count
    }

    fn file_name(&self, idx: usize) -> Option<&str> {
        if idx < self.count {
            Some(self.entries[idx].as_ref()?.name())
        } else {
            None
        }
    }
}

impl<B: BlockRead> Fat32<B> {
    /// Read-only read entry point with sector I/O (&mut self): the trait's
    /// `read` returns ReadOnly (sector I/O needs &mut self).
    pub fn read_file(&mut self, name: &str, buf: &mut [u8]) -> Result<usize, FsError> {
        let (cluster, size) = self.find(name).ok_or(FsError::NotFound)?;
        let n = self.read_chain(cluster, buf)?;
        Ok(n.min(size as usize))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// In-memory disk for host tests: 2048 sectors of 512 bytes.
    struct MemBlock {
        sectors: Vec<[u8; 512]>,
    }

    impl MemBlock {
        fn new() -> Self {
            Self {
                sectors: vec![[0u8; 512]; 2048],
            }
        }
    }

    impl BlockRead for MemBlock {
        fn read_sector(&mut self, lba: u32, buf: &mut [u8; 512]) -> Result<(), FsError> {
            let idx = lba as usize;
            if idx >= self.sectors.len() {
                return Err(FsError::InvalidImage);
            }
            *buf = self.sectors[idx];
            Ok(())
        }
    }

    /// Builds a minimal valid FAT32 image: 32 reserved sectors, 2 FATs of 4
    /// sectors, data at sector 40. Cluster 2 = root dir with HELLO.TXT
    /// (cluster 3, 9 bytes: "NBL-FAT32").
    fn build_image() -> MemBlock {
        let mut d = MemBlock::new();
        let mut wr = |lba: u32, off: usize, bytes: &[u8]| {
            d.sectors[lba as usize][off..off + bytes.len()].copy_from_slice(bytes);
        };
        // BPB (sector 0).
        wr(0, 510, &[0x55, 0xAA]);
        wr(0, 11, &[0x00, 0x02]); // bytes/sector = 512
        wr(0, 13, &[0x01]); // secs/cluster = 1
        wr(0, 14, &[0x20, 0x00]); // reserved = 32
        wr(0, 16, &[0x02]); // nfats = 2
        wr(0, 17, &[0x00, 0x00]); // root entries = 0 (FAT32)
        wr(0, 19, &[0x00, 0x00]); // total16 = 0
        wr(0, 21, &[0xF8]); // media
        wr(0, 22, &[0x00, 0x00]); // fat16 size = 0
        wr(0, 32, &[0x00, 0x08, 0x00, 0x00]); // total32 = 2048
        wr(0, 36, &[0x04, 0x00, 0x00, 0x00]); // fat32 size = 4
        wr(0, 44, &[0x02, 0x00, 0x00, 0x00]); // root cluster = 2
                                              // FATs at sectors 32 and 36: clusters 2 and 3 = EOC.
        for fat in [32u32, 36u32] {
            wr(fat, 8, &[0xFF, 0xFF, 0xFF, 0x0F]); // cluster 2 EOC
            wr(fat, 12, &[0xFF, 0xFF, 0xFF, 0x0F]); // cluster 3 EOC
        }
        // Root dir (cluster 2 = sector 40): one 8.3 entry HELLO.TXT.
        wr(40, 0, b"HELLO   TXT");
        wr(40, 11, &[0x20]); // attr: archive
        wr(40, 20, &[0x00, 0x00]); // first cluster high
        wr(40, 26, &[0x03, 0x00]); // first cluster low = 3
        wr(40, 28, &[0x09, 0x00, 0x00, 0x00]); // size = 9
                                               // Data (cluster 3 = sector 41): "NBL-FAT32".
        wr(41, 0, b"NBL-FAT32");
        d
    }

    #[test]
    fn mount_and_read_file() {
        let mut fs = Fat32::mount(build_image()).expect("mount");
        assert_eq!(fs.file_count(), 1);
        assert_eq!(fs.file_name(0), Some("HELLO.TXT"));
        let mut buf = [0u8; 64];
        let n = fs.read_file("HELLO.TXT", &mut buf).expect("read");
        assert_eq!(n, 9);
        assert_eq!(&buf[..9], b"NBL-FAT32");
    }

    #[test]
    fn read_missing_is_not_found() {
        let mut fs = Fat32::mount(build_image()).expect("mount");
        let mut buf = [0u8; 8];
        assert_eq!(fs.read_file("NOPE.TXT", &mut buf), Err(FsError::NotFound));
    }

    #[test]
    fn read_only_backend() {
        let mut fs = Fat32::mount(build_image()).expect("mount");
        assert_eq!(fs.create("x"), Err(FsError::ReadOnly));
        assert_eq!(fs.write("HELLO.TXT", b"x"), Err(FsError::ReadOnly));
        assert_eq!(fs.read("HELLO.TXT", &mut []), Err(FsError::ReadOnly));
    }

    #[test]
    fn bad_signature_rejected() {
        let mut d = build_image();
        d.sectors[0][510] = 0x00;
        assert!(Fat32::mount(d).is_err());
    }

    #[test]
    fn bad_bpb_rejected() {
        let mut d = build_image();
        d.sectors[0][13] = 0; // secs/cluster = 0
        assert!(Fat32::mount(d).is_err());
    }

    #[test]
    fn zero_root_cluster_rejected() {
        let mut d = build_image();
        d.sectors[0][44] = 0;
        assert!(Fat32::mount(d).is_err());
    }

    /// Deterministic xorshift PRNG for the fuzz loop (no crates).
    struct Rng(u64);

    impl Rng {
        fn next(&mut self) -> u64 {
            let mut x = self.0;
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            self.0 = x;
            x
        }
    }

    #[test]
    fn fuzz_mutations_never_panic() {
        // 200 deterministic mutations of a valid image: the parser must
        // return Ok or FsError, never panic (NBL-41 fuzz criterion).
        let mut rng = Rng(0x4E42_4C21);
        for _ in 0..200 {
            let mut d = build_image();
            let flips = 1 + (rng.next() as usize % 64);
            for _ in 0..flips {
                let sector = (rng.next() as usize) % d.sectors.len();
                let byte = (rng.next() as usize) % 512;
                d.sectors[sector][byte] ^= (rng.next() as u8) | 1;
            }
            if let Ok(mut fs) = Fat32::mount(d) {
                let mut buf = [0u8; 512];
                for i in 0..fs.file_count() {
                    let mut name_buf = [0u8; 12];
                    if let Some(name) = fs.file_name(i) {
                        name_buf[..name.len()].copy_from_slice(name.as_bytes());
                    }
                    if let Ok(name) = core::str::from_utf8(&name_buf) {
                        let _ = fs.read_file(name, &mut buf);
                    }
                }
            }
        }
    }
}

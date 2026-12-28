//! Filesystem layer for Nebulosa OS (NBL-40): the `Filesystem` trait plus a
//! bounded in-memory `RamFs`, both as pure logic — no register access, host
//! testable. Drivers (AHCI block device, FAT32 parser) implement the trait
//! on top of their own storage in later tasks.
//!
//! NBL-51: this crate is pure logic — `unsafe` is forbidden here outright
//! (SECURITY_STRATEGY.md unsafe policy).
//!
//! The spike uses fixed-capacity storage (16 files, 4 KiB each, 32-byte
//! names) and a flat namespace (no directories) — no `alloc` required, so
//! the kernel can instantiate it as a static without a global allocator.
//! Capacity bounds are documented constants, not implementation accidents.

#![cfg_attr(not(test), no_std)]
#![deny(unsafe_code)]

pub mod fat32;

/// Maximum number of files in the RamFs.
pub const MAX_FILES: usize = 16;
/// Maximum length of a file name (bytes, excluding the NUL).
pub const MAX_NAME: usize = 32;
/// Maximum size of a file's content (bytes).
pub const MAX_FILE_SIZE: usize = 4096;

/// Filesystem operation errors.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FsError {
    /// The backend is read-only (FAT32 spike).
    ReadOnly,
    /// The disk image is malformed (boot signature, BPB fields).
    InvalidImage,
    /// The named file does not exist.
    NotFound,
    /// A file with that name already exists.
    FileExists,
    /// The name exceeds `MAX_NAME` bytes.
    NameTooLong,
    /// Empty name or path separators (no directories in the spike).
    InvalidPath,
    /// The filesystem has no free file slots.
    Full,
    /// The data exceeds `MAX_FILE_SIZE`.
    NoSpace,
}

/// Filesystem operations shared by every backend (RamFs now, FAT32 later).
pub trait Filesystem {
    /// Creates an empty file. Errors with `FileExists` if it exists.
    fn create(&mut self, name: &str) -> Result<(), FsError>;
    /// Replaces the file's content with `data`; returns the bytes stored
    /// (may be less than `data.len()` if the file capacity is exceeded).
    fn write(&mut self, name: &str, data: &[u8]) -> Result<usize, FsError>;
    /// Reads up to `buf.len()` bytes from the file; returns the bytes read.
    fn read(&self, name: &str, buf: &mut [u8]) -> Result<usize, FsError>;
    /// Number of files present.
    fn file_count(&self) -> usize;
    /// Name of the file at slot `idx` (None beyond the count).
    fn file_name(&self, idx: usize) -> Option<&str>;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct FileEntry {
    name: [u8; MAX_NAME],
    name_len: usize,
    data: [u8; MAX_FILE_SIZE],
    len: usize,
}

impl FileEntry {
    const fn empty() -> Self {
        Self {
            name: [0; MAX_NAME],
            name_len: 0,
            data: [0; MAX_FILE_SIZE],
            len: 0,
        }
    }

    fn name(&self) -> &str {
        // SAFETY-free: names are stored from validated &str inputs (UTF-8
        // preserved byte-for-byte), so the slice is valid UTF-8.
        core::str::from_utf8(&self.name[..self.name_len]).unwrap_or("?")
    }
}

/// Bounded in-memory filesystem.
pub struct RamFs {
    files: [FileEntry; MAX_FILES],
    count: usize,
}

impl RamFs {
    pub const fn new() -> Self {
        Self {
            files: [FileEntry::empty(); MAX_FILES],
            count: 0,
        }
    }

    fn find(&self, name: &str) -> Option<usize> {
        (0..self.count).find(|&i| self.files[i].name() == name)
    }
}

impl Default for RamFs {
    fn default() -> Self {
        Self::new()
    }
}

impl Filesystem for RamFs {
    fn create(&mut self, name: &str) -> Result<(), FsError> {
        validate_name(name)?;
        if self.find(name).is_some() {
            return Err(FsError::FileExists);
        }
        if self.count >= MAX_FILES {
            return Err(FsError::Full);
        }
        let slot = &mut self.files[self.count];
        slot.name_len = name.len();
        slot.name[..name.len()].copy_from_slice(name.as_bytes());
        slot.len = 0;
        self.count += 1;
        Ok(())
    }

    fn write(&mut self, name: &str, data: &[u8]) -> Result<usize, FsError> {
        validate_name(name)?;
        let idx = self.find(name).ok_or(FsError::NotFound)?;
        let n = data.len().min(MAX_FILE_SIZE);
        let slot = &mut self.files[idx];
        slot.data[..n].copy_from_slice(&data[..n]);
        slot.len = n;
        Ok(n)
    }

    fn read(&self, name: &str, buf: &mut [u8]) -> Result<usize, FsError> {
        let idx = self.find(name).ok_or(FsError::NotFound)?;
        let slot = &self.files[idx];
        let n = slot.len.min(buf.len());
        buf[..n].copy_from_slice(&slot.data[..n]);
        Ok(n)
    }

    fn file_count(&self) -> usize {
        self.count
    }

    fn file_name(&self, idx: usize) -> Option<&str> {
        if idx < self.count {
            Some(self.files[idx].name())
        } else {
            None
        }
    }
}

/// Names must be non-empty, fit `MAX_NAME`, and contain no path separators
/// (the spike filesystem is flat).
fn validate_name(name: &str) -> Result<(), FsError> {
    if name.is_empty() {
        return Err(FsError::InvalidPath);
    }
    if name.len() > MAX_NAME {
        return Err(FsError::NameTooLong);
    }
    if name.bytes().any(|b| b == b'/') {
        return Err(FsError::InvalidPath);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn create_write_read_roundtrip() {
        let mut fs = RamFs::new();
        fs.create("hello.txt").expect("create");
        let n = fs.write("hello.txt", b"NEBULOSA-RAMFS").expect("write");
        assert_eq!(n, 14);
        let mut buf = [0u8; 64];
        let n = fs.read("hello.txt", &mut buf).expect("read");
        assert_eq!(n, 14);
        assert_eq!(&buf[..14], b"NEBULOSA-RAMFS");
    }

    #[test]
    fn read_missing_is_not_found() {
        let fs = RamFs::new();
        let mut buf = [0u8; 8];
        assert_eq!(fs.read("nope", &mut buf), Err(FsError::NotFound));
    }

    #[test]
    fn create_duplicate_is_file_exists() {
        let mut fs = RamFs::new();
        fs.create("a").expect("first");
        assert_eq!(fs.create("a"), Err(FsError::FileExists));
    }

    #[test]
    fn name_validation() {
        let mut fs = RamFs::new();
        assert_eq!(fs.create(""), Err(FsError::InvalidPath));
        assert_eq!(fs.create("a/b"), Err(FsError::InvalidPath));
        let long = "x".repeat(MAX_NAME + 1);
        assert_eq!(fs.create(&long), Err(FsError::NameTooLong));
    }

    #[test]
    fn max_name_is_accepted() {
        let mut fs = RamFs::new();
        let name = "x".repeat(MAX_NAME);
        fs.create(&name).expect("max-length name is valid");
        assert_eq!(fs.file_name(0), Some(name.as_str()));
    }

    #[test]
    fn filesystem_fills_up() {
        let mut fs = RamFs::new();
        for i in 0..MAX_FILES {
            let mut name = [0u8; MAX_NAME];
            let digits =
                core::fmt::Write::write_fmt(&mut Dummy(&mut name), core::format_args!("f{i}"));
            let _ = digits;
            let len = name.iter().position(|&b| b == 0).unwrap_or(name.len());
            fs.create(core::str::from_utf8(&name[..len]).expect("ascii"))
                .expect("slot available");
        }
        assert_eq!(fs.create("one-more"), Err(FsError::Full));
        assert_eq!(fs.file_count(), MAX_FILES);
    }

    /// Write adapter over a fixed byte buffer (avoids `alloc` in tests).
    struct Dummy<'a>(&'a mut [u8]);

    impl core::fmt::Write for Dummy<'_> {
        fn write_str(&mut self, s: &str) -> core::fmt::Result {
            let bytes = s.as_bytes();
            let end = bytes.len().min(self.0.len());
            self.0[..end].copy_from_slice(&bytes[..end]);
            Ok(())
        }
    }

    #[test]
    fn write_truncates_to_capacity() {
        let mut fs = RamFs::new();
        fs.create("big").expect("create");
        let data = [0xABu8; MAX_FILE_SIZE + 100];
        let n = fs.write("big", &data).expect("write truncates");
        assert_eq!(n, MAX_FILE_SIZE);
        let mut buf = [0u8; 8];
        fs.read("big", &mut buf).expect("read");
        assert_eq!(&buf, &[0xAB; 8]);
    }

    #[test]
    fn write_missing_is_not_found() {
        let mut fs = RamFs::new();
        assert_eq!(fs.write("nope", b"x"), Err(FsError::NotFound));
    }

    #[test]
    fn read_respects_buffer_size() {
        let mut fs = RamFs::new();
        fs.create("f").expect("create");
        fs.write("f", b"0123456789").expect("write");
        let mut buf = [0u8; 4];
        let n = fs.read("f", &mut buf).expect("read");
        assert_eq!(n, 4);
        assert_eq!(&buf, b"0123");
    }

    #[test]
    fn list_reports_names_in_order() {
        let mut fs = RamFs::new();
        fs.create("b").expect("b");
        fs.create("a").expect("a");
        assert_eq!(fs.file_count(), 2);
        assert_eq!(fs.file_name(0), Some("b"));
        assert_eq!(fs.file_name(1), Some("a"));
        assert_eq!(fs.file_name(2), None);
    }

    #[test]
    fn write_replaces_previous_content() {
        let mut fs = RamFs::new();
        fs.create("f").expect("create");
        fs.write("f", b"long-content-here").expect("first write");
        fs.write("f", b"short").expect("second write");
        let mut buf = [0u8; 32];
        let n = fs.read("f", &mut buf).expect("read");
        assert_eq!(n, 5);
        assert_eq!(&buf[..5], b"short");
    }
}

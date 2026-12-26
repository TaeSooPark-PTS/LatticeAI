use std::io::{self, Read, Write};

/// Entries of a backup. A ZIP file without its 64-bit extension holds at most 65,535.
pub const MAX_ENTRIES: usize = 60_000;
pub const MAX_ENTRY_BYTES: u64 = 1024 * 1024 * 1024;
pub const MAX_EXPANDED_BYTES: u64 = 2 * MAX_ENTRY_BYTES;
/// Entries of an Office document, which comes from anyone.
pub const MAX_DOC_ENTRIES: usize = 4_096;
pub const MAX_DOC_ENTRY_BYTES: u64 = 64 * 1024 * 1024;
pub const MAX_DOC_EXPANDED_BYTES: u64 = 128 * 1024 * 1024;
/// The encrypted part of a backup, and the tables in it as text. Both are held in memory.
pub const MAX_PAYLOAD_BYTES: u64 = 512 * 1024 * 1024;
pub const MAX_METADATA_BYTES: u64 = 1024 * 1024;
pub const MAX_ARCHIVE_BYTES: u64 = MAX_EXPANDED_BYTES + 4 * 1024 * 1024;

pub struct ArchiveBudget {
    entries: usize,
    expanded: u64,
    max_entries: usize,
    max_entry_bytes: u64,
    max_expanded_bytes: u64,
}

impl Default for ArchiveBudget {
    fn default() -> Self {
        Self::with_limits(MAX_ENTRIES, MAX_ENTRY_BYTES, MAX_EXPANDED_BYTES)
    }
}

impl ArchiveBudget {
    pub fn with_limits(max_entries: usize, max_entry_bytes: u64, max_expanded_bytes: u64) -> Self {
        Self {
            entries: 0,
            expanded: 0,
            max_entries,
            max_entry_bytes,
            max_expanded_bytes,
        }
    }

    pub fn add_entry(&mut self, size: u64) -> io::Result<()> {
        self.entries += 1;
        self.expanded = self.expanded.saturating_add(size);
        if self.entries > self.max_entries
            || size > self.max_entry_bytes
            || self.expanded > self.max_expanded_bytes
        {
            return Err(limit_error());
        }
        Ok(())
    }
}

pub fn check_size(size: u64, limit: u64) -> io::Result<()> {
    if size > limit {
        Err(limit_error())
    } else {
        Ok(())
    }
}

pub fn copy_bounded(source: impl Read, mut target: impl Write, limit: u64) -> io::Result<u64> {
    let mut source = source.take(limit);
    let size = io::copy(&mut source, &mut target)?;
    if source.into_inner().read(&mut [0])? != 0 {
        return Err(limit_error());
    }
    Ok(size)
}

pub fn read_bounded(source: impl Read, limit: u64) -> io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    copy_bounded(source, &mut bytes, limit)?;
    Ok(bytes)
}

pub fn limit_error() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "Archive size limit exceeded.")
}

#[derive(Default)]
pub struct PayloadBuffer(io::Cursor<Vec<u8>>);

impl PayloadBuffer {
    pub fn into_inner(self) -> Vec<u8> {
        self.0.into_inner()
    }
}

impl io::Seek for PayloadBuffer {
    fn seek(&mut self, position: io::SeekFrom) -> io::Result<u64> {
        self.0.seek(position)
    }
}

impl Write for PayloadBuffer {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        check_size(
            self.0.position().saturating_add(bytes.len() as u64),
            MAX_PAYLOAD_BYTES,
        )?;
        self.0.write(bytes)
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

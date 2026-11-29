use std::io::{self, Read, Write};

pub const MAX_ENTRIES: usize = 4_096;
pub const MAX_ENTRY_BYTES: u64 = 256 * 1024 * 1024;
pub const MAX_EXPANDED_BYTES: u64 = 512 * 1024 * 1024;
pub const MAX_PAYLOAD_BYTES: u64 = 128 * 1024 * 1024;
pub const MAX_METADATA_BYTES: u64 = 1024 * 1024;
pub const MAX_ARCHIVE_BYTES: u64 = MAX_EXPANDED_BYTES + 4 * 1024 * 1024;

#[derive(Default)]
pub struct ArchiveBudget {
    entries: usize,
    expanded: u64,
}

impl ArchiveBudget {
    pub fn add_entry(&mut self, size: u64) -> io::Result<()> {
        self.entries += 1;
        self.expanded = self.expanded.saturating_add(size);
        if self.entries > MAX_ENTRIES
            || size > MAX_ENTRY_BYTES
            || self.expanded > MAX_EXPANDED_BYTES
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

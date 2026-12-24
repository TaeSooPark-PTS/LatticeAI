//! One input file, read in ranges.

use std::cell::Cell;
use std::fs::File;
use std::io::{self, BufRead, Read};

use bytes::Bytes;
use lattice_pack_sdk::{Blob, Host, PackError, PackResult, MAX_BLOB_READ};
use memmap2::Mmap;

use crate::error::stopped;

/// An input file.
///
/// When the application placed the file in the sandbox it is mapped into memory, and every range is
/// a view of the mapping. Otherwise ranges are fetched from the application, never more than asked.
pub struct Source<'a> {
    host: &'a dyn Host,
    blob: &'a Blob,
    mapped: Option<Bytes>,
    touched: Cell<u64>,
}

impl<'a> Source<'a> {
    pub fn open(host: &'a dyn Host, blob: &'a Blob) -> PackResult<Self> {
        let mapped = match &blob.path {
            Some(path) if blob.size > 0 => Some(map(path, blob)?),
            _ => None,
        };
        Ok(Self {
            host,
            blob,
            mapped,
            touched: Cell::new(0),
        })
    }

    pub fn host(&self) -> &'a dyn Host {
        self.host
    }

    pub fn blob(&self) -> &'a Blob {
        self.blob
    }

    pub fn name(&self) -> &'a str {
        &self.blob.name
    }

    pub fn size(&self) -> u64 {
        self.blob.size
    }

    /// True when ranges are views of the file and not copies.
    pub fn is_mapped(&self) -> bool {
        self.mapped.is_some()
    }

    /// How many bytes were asked for so far.
    pub fn bytes_read(&self) -> u64 {
        self.touched.get()
    }

    /// Exactly `length` bytes from `offset`.
    pub fn range(&self, offset: u64, length: u64) -> PackResult<Bytes> {
        let end = offset
            .checked_add(length)
            .filter(|end| *end <= self.blob.size)
            .ok_or_else(|| {
                PackError::invalid(format!(
                    "`{}` is damaged: it points past its own end",
                    self.name()
                ))
            })?;
        if self.host.cancelled() {
            return Err(stopped());
        }
        self.touched.set(self.touched.get() + length);
        if let Some(mapped) = &self.mapped {
            return Ok(mapped.slice(offset as usize..end as usize));
        }
        let mut bytes = Vec::with_capacity(length as usize);
        while (bytes.len() as u64) < length {
            let at = offset + bytes.len() as u64;
            let want = (end - at).min(u64::from(MAX_BLOB_READ)) as u32;
            let part = self.host.blob_read(self.blob.id, at, want)?;
            if part.is_empty() {
                return Err(PackError::internal(format!(
                    "`{}` ended after {at} of {} bytes",
                    self.name(),
                    self.blob.size
                )));
            }
            if bytes.is_empty() && part.len() as u64 == length {
                return Ok(part.into());
            }
            bytes.extend_from_slice(&part);
        }
        Ok(bytes.into())
    }

    /// Up to `length` bytes from the start.
    pub fn head(&self, length: u64) -> PackResult<Bytes> {
        self.range(0, length.min(self.blob.size))
    }

    /// Reads the file from `offset` to its end.
    pub fn reader(&self, offset: u64) -> SourceReader<'_> {
        SourceReader {
            source: self,
            next: offset.min(self.blob.size),
            part: Bytes::new(),
        }
    }
}

fn map(path: &str, blob: &Blob) -> PackResult<Bytes> {
    let unreadable = |error: io::Error| PackError::internal(format!("`{}`: {error}", blob.name));
    let file = File::open(path).map_err(unreadable)?;
    // SAFETY: the file is a read-only snapshot that nothing changes while the action runs.
    let mapping = unsafe { Mmap::map(&file) }.map_err(unreadable)?;
    if mapping.len() as u64 != blob.size {
        return Err(PackError::internal(format!(
            "`{}` has {} bytes in the sandbox instead of {}",
            blob.name,
            mapping.len(),
            blob.size
        )));
    }
    Ok(Bytes::from_owner(mapping))
}

/// A [`Source`] as a stream.
pub struct SourceReader<'a> {
    source: &'a Source<'a>,
    next: u64,
    part: Bytes,
}

impl SourceReader<'_> {
    /// Position in the file of the next byte.
    pub fn position(&self) -> u64 {
        self.next - self.part.len() as u64
    }
}

impl BufRead for SourceReader<'_> {
    fn fill_buf(&mut self) -> io::Result<&[u8]> {
        if self.part.is_empty() {
            let left = self.source.size() - self.next;
            let length = left.min(u64::from(MAX_BLOB_READ));
            self.part = self
                .source
                .range(self.next, length)
                .map_err(io::Error::other)?;
            self.next += length;
        }
        Ok(&self.part)
    }

    fn consume(&mut self, amount: usize) {
        self.part = self.part.slice(amount.min(self.part.len())..);
    }
}

impl Read for SourceReader<'_> {
    fn read(&mut self, into: &mut [u8]) -> io::Result<usize> {
        let part = self.fill_buf()?;
        let length = part.len().min(into.len());
        into[..length].copy_from_slice(&part[..length]);
        self.consume(length);
        Ok(length)
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use lattice_pack_sdk::manifest::Manifest;
    use lattice_pack_sdk::testing::MemoryHost;
    use lattice_pack_sdk::ErrorCode;

    use super::*;

    const MANIFEST: &[u8] = include_bytes!("../../example-checksum/pack/pack.json");

    pub(crate) fn host(files: &[(&str, &[u8])]) -> PackResult<MemoryHost> {
        let manifest =
            Manifest::parse(MANIFEST).map_err(|error| PackError::internal(error.to_string()))?;
        Ok(files
            .iter()
            .fold(MemoryHost::new(manifest), |host, (name, bytes)| {
                host.file("files", name, "application/octet-stream", bytes)
            }))
    }

    #[test]
    fn reads_only_what_is_asked() -> PackResult<()> {
        let bytes: Vec<u8> = (0..9_000_000_u32).map(|n| n as u8).collect();
        let host = host(&[("a", &bytes)])?;
        let request = host.request("sum", serde_json::json!({}));
        let source = Source::open(&host, &request.blobs[0])?;
        assert_eq!(source.range(8_999_990, 10)?[..], bytes[8_999_990..]);
        assert_eq!(source.bytes_read(), 10);
        assert_eq!(source.range(1, 8_999_999)?[..], bytes[1..]);
        assert!(source.range(8_999_991, 10).is_err());
        assert!(source.range(u64::MAX, 10).is_err());
        let mut all = Vec::new();
        source
            .reader(0)
            .read_to_end(&mut all)
            .map_err(|error| fail(&error))?;
        assert!(all == bytes);
        Ok(())
    }

    fn fail(error: &io::Error) -> PackError {
        crate::fail("a", error)
    }

    #[test]
    fn maps_a_file_of_the_sandbox() -> PackResult<()> {
        let path = std::env::temp_dir().join(format!("lattice-source-{}", std::process::id()));
        std::fs::write(&path, b"0123456789").map_err(|error| fail(&error))?;
        let host = host(&[("a", b"")])?;
        let mut blob = host.request("sum", serde_json::json!({})).blobs[0].clone();
        blob.size = 10;
        blob.path = Some(path.to_string_lossy().into_owned());
        let source = Source::open(&host, &blob)?;
        let (first, second) = (source.range(2, 5)?, source.range(3, 2)?);
        assert_eq!((&first[..], &second[..]), (&b"23456"[..], &b"34"[..]));
        assert_eq!(first[1..].as_ptr(), second.as_ptr());
        blob.size = 11;
        assert!(Source::open(&host, &blob).is_err());
        std::fs::remove_file(&path).map_err(|error| fail(&error))
    }

    #[test]
    fn stops_when_asked() -> PackResult<()> {
        let host = host(&[("a", b"abc")])?;
        let request = host.request("sum", serde_json::json!({}));
        let source = Source::open(&host, &request.blobs[0])?;
        host.cancel();
        let error = source.reader(0).read_to_end(&mut Vec::new());
        assert_eq!(
            error.err().map(|error| fail(&error).code),
            Some(ErrorCode::Cancelled)
        );
        Ok(())
    }
}

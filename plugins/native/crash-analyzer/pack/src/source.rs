//! Reads parts of a file that may be too large to hold.

use std::cell::RefCell;
use std::collections::BTreeMap;

use lattice_pack_sdk::{Blob, Host, PackError, PackResult};

const PAGE: u64 = 1 << 20;
const MOST_PAGES: usize = 64;

pub struct Source<'h> {
    host: &'h dyn Host,
    blob: &'h Blob,
    pages: RefCell<BTreeMap<u64, Vec<u8>>>,
}

impl<'h> Source<'h> {
    pub fn new(host: &'h dyn Host, blob: &'h Blob) -> Self {
        Self {
            host,
            blob,
            pages: RefCell::new(BTreeMap::new()),
        }
    }

    pub fn size(&self) -> u64 {
        self.blob.size
    }

    fn page(&self, number: u64) -> PackResult<()> {
        let mut pages = self.pages.borrow_mut();
        if pages.contains_key(&number) {
            return Ok(());
        }
        if self.host.cancelled() {
            return Err(PackError::new(
                lattice_pack_sdk::ErrorCode::Cancelled,
                "stopped on request",
            ));
        }
        if pages.len() >= MOST_PAGES {
            pages.clear();
        }
        let start = number * PAGE;
        let mut bytes = Vec::new();
        while (bytes.len() as u64) < PAGE {
            let left = u32::try_from(PAGE - bytes.len() as u64).unwrap_or(0);
            let part = self
                .host
                .blob_read(self.blob.id, start + bytes.len() as u64, left)?;
            if part.is_empty() {
                break;
            }
            bytes.extend_from_slice(&part);
        }
        pages.insert(number, bytes);
        Ok(())
    }

    /// The bytes there, fewer where the file ends.
    pub fn read(&self, offset: u64, length: usize) -> PackResult<Vec<u8>> {
        let end = offset.saturating_add(length as u64).min(self.size());
        let mut bytes = Vec::new();
        let mut at = offset;
        while at < end {
            let number = at / PAGE;
            self.page(number)?;
            let pages = self.pages.borrow();
            let page = pages.get(&number).map(Vec::as_slice).unwrap_or_default();
            let from = usize::try_from(at % PAGE).unwrap_or(usize::MAX);
            let to = usize::try_from(end - number * PAGE)
                .unwrap_or(usize::MAX)
                .min(page.len());
            let Some(part) = page.get(from..to).filter(|part| !part.is_empty()) else {
                break;
            };
            bytes.extend_from_slice(part);
            at += part.len() as u64;
        }
        Ok(bytes)
    }
}

/// Numbers of a file, least significant byte first. Nothing outside the bytes is ever read.
#[derive(Clone, Copy)]
pub struct Fields<'b>(pub &'b [u8]);

impl<'b> Fields<'b> {
    fn part<const N: usize>(self, at: usize) -> Option<[u8; N]> {
        self.0.get(at..at.checked_add(N)?)?.try_into().ok()
    }

    pub fn u8(self, at: usize) -> Option<u8> {
        self.0.get(at).copied()
    }

    pub fn u16(self, at: usize) -> Option<u16> {
        self.part(at).map(u16::from_le_bytes)
    }

    pub fn u32(self, at: usize) -> Option<u32> {
        self.part(at).map(u32::from_le_bytes)
    }

    pub fn i32(self, at: usize) -> Option<i32> {
        self.part(at).map(i32::from_le_bytes)
    }

    pub fn u64(self, at: usize) -> Option<u64> {
        self.part(at).map(u64::from_le_bytes)
    }

    /// Text up to the first zero byte.
    pub fn text(self, at: usize) -> Option<String> {
        let rest = self.0.get(at..)?;
        let end = rest
            .iter()
            .position(|byte| *byte == 0)
            .unwrap_or(rest.len());
        Some(String::from_utf8_lossy(rest.get(..end)?).into_owned())
    }

    pub fn from(self, at: usize) -> Fields<'b> {
        Fields(self.0.get(at..).unwrap_or_default())
    }
}

pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

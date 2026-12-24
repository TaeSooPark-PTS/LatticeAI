use std::collections::HashSet;
use std::io::Cursor;

use lattice_knowledge::archive_limits::{
    self, ArchiveBudget, MAX_DOC_ENTRY_BYTES, MAX_DOC_EXPANDED_BYTES, MAX_ENTRIES,
};
use zip::ZipArchive;

use super::ParseError;

/// A ZIP package whose names and sizes were checked before anything was unpacked.
pub(super) struct Archive<'a> {
    zip: ZipArchive<Cursor<&'a [u8]>>,
    names: Vec<String>,
    opened: ArchiveBudget,
}

fn budget() -> ArchiveBudget {
    ArchiveBudget::with_limits(MAX_ENTRIES, MAX_DOC_ENTRY_BYTES, MAX_DOC_EXPANDED_BYTES)
}

impl<'a> Archive<'a> {
    pub fn open(bytes: &'a [u8]) -> Result<Self, ParseError> {
        let mut zip = ZipArchive::new(Cursor::new(bytes))?;
        let mut sizes = budget();
        let mut seen = HashSet::new();
        let mut names = Vec::new();
        for index in 0..zip.len() {
            let entry = zip.by_index_raw(index)?;
            sizes
                .add_entry(entry.size())
                .map_err(|_| ParseError::Limit)?;
            let name = entry.name()?;
            if entry.enclosed_name().is_none()
                || name.contains('\\')
                || name.split('/').any(|part| matches!(part, "." | ".."))
                || !seen.insert(name.to_string())
                || entry.is_symlink()
            {
                return Err(ParseError::Part(name.into()));
            }
            names.push(name.to_string());
        }
        Ok(Self {
            zip,
            names,
            opened: budget(),
        })
    }

    /// Entry names in package order.
    pub fn names(&self) -> &[String] {
        &self.names
    }

    pub fn contains(&self, name: &str) -> bool {
        self.names.iter().any(|entry| entry == name)
    }

    pub fn part(&mut self, name: &str) -> Result<Vec<u8>, ParseError> {
        let entry = self.zip.by_name(name)?;
        let size = entry.size();
        self.opened.add_entry(size).map_err(|_| ParseError::Limit)?;
        let bytes =
            archive_limits::read_bounded(entry, size).map_err(|_| ParseError::Part(name.into()))?;
        if bytes.len() as u64 == size {
            Ok(bytes)
        } else {
            Err(ParseError::Part(name.into()))
        }
    }
}

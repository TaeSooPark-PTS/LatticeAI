//! What a device shares and how much it keeps.

use std::io::Write;
use std::path::{Path, PathBuf};

use crate::replica::digest;
use crate::{hex_id, Error, Id, Result};

/// What the owner chose for one workspace.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Choice {
    /// Only what changed within this many days. Nothing means all of it.
    pub days: Option<u32>,
    /// Whether only chosen collections are shared.
    pub only_collections: bool,
}

/// One document as the choice sees it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Item {
    pub local_only: bool,
    pub in_collection: bool,
    pub age_days: u32,
}

impl Choice {
    pub fn admits(&self, item: Item) -> bool {
        !item.local_only
            && (item.in_collection || !self.only_collections)
            && self.days.is_none_or(|days| item.age_days <= days)
    }
}

/// Large files of other devices that were fetched on demand, up to a fixed size in all.
#[derive(Debug, Clone)]
pub struct FileCache {
    folder: PathBuf,
    capacity: u64,
}

impl FileCache {
    pub fn new(folder: PathBuf, capacity: u64) -> Self {
        Self { folder, capacity }
    }

    fn place(&self, file: Id) -> PathBuf {
        self.folder.join(hex_id(file))
    }

    pub fn used(&self) -> Result<u64> {
        let entries = match std::fs::read_dir(&self.folder) {
            Ok(entries) => entries,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(0),
            Err(_) => return Err(Error::Storage),
        };
        entries.into_iter().try_fold(0, |used, entry| {
            let size = entry.and_then(|entry| entry.metadata());
            Ok(used + size.map_err(|_| Error::Storage)?.len())
        })
    }

    /// Fails when a file of this size would go over the limit. Ask before fetching anything.
    pub fn reserve(&self, size: u64) -> Result<()> {
        let free = self.capacity.checked_sub(self.used()?);
        free.filter(|free| *free >= size)
            .map(|_| ())
            .ok_or(Error::Denied)
    }

    /// The path of a file that is here and whole. Read it with `lattice_vault::files::read`.
    pub fn find(&self, file: Id) -> Option<PathBuf> {
        let path = self.place(file);
        let data = lattice_vault::files::read(&path).ok()?;
        (digest(&data) == file).then_some(path)
    }

    /// Keeps a fetched file, when it is the one that was asked for and still fits.
    pub fn keep(&self, file: Id, data: &[u8]) -> Result<PathBuf> {
        if digest(data) != file {
            return Err(Error::Invalid);
        }
        if let Some(path) = self.find(file) {
            return Ok(path);
        }
        self.reserve(data.len() as u64)?;
        std::fs::create_dir_all(&self.folder).map_err(|_| Error::Storage)?;
        let path = self.place(file);
        write_whole(&self.folder, &path, data)?;
        Ok(path)
    }

    pub fn remove(&self, file: Id) -> Result<()> {
        match std::fs::remove_file(self.place(file)) {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(Error::Storage),
            _ => Ok(()),
        }
    }
}

fn write_whole(folder: &Path, path: &Path, data: &[u8]) -> Result<()> {
    let stored = lattice_vault::files::to_store(path, data).map_err(|_| Error::Storage)?;
    let mut file = tempfile::NamedTempFile::new_in(folder).map_err(|_| Error::Storage)?;
    file.write_all(&stored)
        .and_then(|()| file.as_file().sync_all())
        .map_err(|_| Error::Storage)?;
    file.persist(path).map(|_| ()).map_err(|_| Error::Storage)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_document_needs_to_be_chosen_recent_and_not_local_only() {
        let choice = Choice {
            days: Some(7),
            only_collections: true,
        };
        let item = Item {
            local_only: false,
            in_collection: true,
            age_days: 7,
        };
        assert!(choice.admits(item));
        assert!(!choice.admits(Item {
            local_only: true,
            ..item
        }));
        assert!(!choice.admits(Item {
            in_collection: false,
            ..item
        }));
        assert!(!choice.admits(Item {
            age_days: 8,
            ..item
        }));
        let everything = Choice {
            days: None,
            only_collections: false,
        };
        assert!(everything.admits(Item {
            in_collection: false,
            age_days: 9_999,
            ..item
        }));
        assert!(!everything.admits(Item {
            local_only: true,
            ..item
        }));
    }

    #[test]
    fn the_cache_never_grows_over_its_limit_and_keeps_only_whole_files() {
        let folder = tempfile::tempdir().unwrap();
        let cache = FileCache::new(folder.path().join("files"), 5);
        assert_eq!(cache.used(), Ok(0));
        assert_eq!(cache.reserve(6), Err(Error::Denied));
        assert_eq!(cache.keep([0; 32], b"abc"), Err(Error::Invalid));
        let path = cache.keep(digest(b"abc"), b"abc").unwrap();
        assert_eq!(cache.keep(digest(b"abc"), b"abc"), Ok(path.clone()));
        assert_eq!(cache.keep(digest(b"def"), b"def"), Err(Error::Denied));
        assert_eq!(cache.used(), Ok(3));
        std::fs::write(&path, b"abd").unwrap();
        assert_eq!(cache.find(digest(b"abc")), None);
        cache.remove(digest(b"abc")).unwrap();
        cache.remove(digest(b"abc")).unwrap();
        cache.keep(digest(b"def"), b"def").unwrap();
    }
}

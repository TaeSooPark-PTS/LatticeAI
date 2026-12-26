//! Boxes: what other devices leave for the owner, and the one thing the owner leaves for them.
//! Everything in them was sealed by the page or the pack, so this program cannot read it.

use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};

use lattice_plugin_api::types::{ErrorCode, PackError, PackResult};
use serde::{Deserialize, Serialize};

pub const MOST_ITEM_BYTES: usize = 32 * 1024 * 1024;
const MOST_BOXES: usize = 32;
const MOST_ITEMS: usize = 200;
const MOST_BOX_BYTES: u64 = 256 * 1024 * 1024;
const ABOUT: &str = "about.json";
const SHARED: &str = "shared";

#[derive(Debug, Clone, Serialize, Deserialize)]
struct About {
    pack: String,
    label: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct Item {
    pub id: String,
    pub size: u64,
}

#[derive(Debug, Clone, Serialize)]
pub struct Seen {
    pub id: String,
    pub pack: String,
    pub label: String,
    pub items: Vec<Item>,
}

/// The boxes of this installation, one folder each.
#[derive(Debug)]
pub struct Boxes {
    folder: PathBuf,
    writing: Mutex<()>,
}

fn io(error: impl std::fmt::Display) -> PackError {
    PackError::new(ErrorCode::Unavailable, error.to_string())
}

fn missing() -> PackError {
    PackError::new(ErrorCode::NotFound, "no such box")
}

/// 256 random bits in hexadecimal, which nobody can guess.
pub fn is_box(id: &str) -> bool {
    id.len() == 64 && id.bytes().all(|c| matches!(c, b'0'..=b'9' | b'a'..=b'f'))
}

fn is_item(id: &str) -> bool {
    id.len() == 12 && id.bytes().all(|c| c.is_ascii_digit())
}

impl Boxes {
    pub fn new(folder: PathBuf) -> Self {
        Self {
            folder,
            writing: Mutex::default(),
        }
    }

    fn place(&self, id: &str) -> PackResult<PathBuf> {
        let folder = self.folder.join(id);
        if is_box(id) && folder.join(ABOUT).is_file() {
            Ok(folder)
        } else {
            Err(missing())
        }
    }

    fn about(folder: &Path) -> PackResult<About> {
        let text = std::fs::read(folder.join(ABOUT)).map_err(io)?;
        serde_json::from_slice(&text).map_err(io)
    }

    fn items(folder: &Path) -> PackResult<Vec<Item>> {
        let mut items = Vec::new();
        for entry in std::fs::read_dir(folder).map_err(io)? {
            let entry = entry.map_err(io)?;
            let id = entry.file_name().to_string_lossy().into_owned();
            if is_item(&id) {
                let size = entry.metadata().map_err(io)?.len();
                items.push(Item { id, size });
            }
        }
        items.sort_by(|one, other| one.id.cmp(&other.id));
        Ok(items)
    }

    /// Opens a box for a pack, or finds the one it already has under this id.
    pub fn open(&self, id: &str, pack: &str, label: &str) -> PackResult<()> {
        if !is_box(id) {
            return Err(PackError::invalid("a box is named by 64 hexadecimal digits").at("box"));
        }
        if let Ok(folder) = self.place(id) {
            return if Self::about(&folder)?.pack == pack {
                Ok(())
            } else {
                Err(missing())
            };
        }
        if self.list()?.len() >= MOST_BOXES {
            let text = format!("there are {MOST_BOXES} boxes already; remove one first");
            return Err(PackError::new(ErrorCode::LimitExceeded, text));
        }
        let folder = self.folder.join(id);
        std::fs::create_dir_all(&folder).map_err(io)?;
        let about = About {
            pack: pack.into(),
            label: label.chars().take(80).collect(),
        };
        let text = serde_json::to_vec(&about).map_err(io)?;
        std::fs::write(folder.join(ABOUT), text).map_err(io)
    }

    pub fn list(&self) -> PackResult<Vec<Seen>> {
        let mut seen = Vec::new();
        let Ok(entries) = std::fs::read_dir(&self.folder) else {
            return Ok(seen);
        };
        for entry in entries {
            let id = entry
                .map_err(io)?
                .file_name()
                .to_string_lossy()
                .into_owned();
            let Ok(folder) = self.place(&id) else {
                continue;
            };
            let about = Self::about(&folder)?;
            seen.push(Seen {
                id,
                pack: about.pack,
                label: about.label,
                items: Self::items(&folder)?,
            });
        }
        seen.sort_by(|one, other| (&one.pack, &one.label).cmp(&(&other.pack, &other.label)));
        Ok(seen)
    }

    /// Whether a page of `pack` may use this box.
    pub fn belongs(&self, id: &str, pack: &str) -> bool {
        self.place(id)
            .and_then(|folder| Self::about(&folder))
            .is_ok_and(|about| about.pack == pack)
    }

    /// Adds what another device sent.
    pub fn put(&self, id: &str, content: &[u8]) -> PackResult<String> {
        let folder = self.place(id)?;
        let _one = self.writing.lock().unwrap_or_else(PoisonError::into_inner);
        let items = Self::items(&folder)?;
        let used: u64 = items.iter().map(|item| item.size).sum();
        if items.len() >= MOST_ITEMS || used + content.len() as u64 > MOST_BOX_BYTES {
            return Err(PackError::new(
                ErrorCode::LimitExceeded,
                "the box is full until the computer empties it",
            ));
        }
        let last = items.last().and_then(|item| item.id.parse::<u64>().ok());
        let item = format!("{:012}", last.unwrap_or(0) + 1);
        let partial = folder.join("partial");
        std::fs::write(&partial, content).map_err(io)?;
        std::fs::rename(&partial, folder.join(&item)).map_err(io)?;
        Ok(item)
    }

    /// Leaves one sealed file for the other devices, in place of the one before.
    pub fn share(&self, id: &str, from: &Path) -> PackResult<()> {
        let folder = self.place(id)?;
        let size = std::fs::metadata(from).map_err(io)?.len();
        if size > MOST_ITEM_BYTES as u64 {
            return Err(PackError::new(
                ErrorCode::LimitExceeded,
                "a nearby page gets at most 32 MiB",
            ));
        }
        let _one = self.writing.lock().unwrap_or_else(PoisonError::into_inner);
        let partial = folder.join("partial");
        std::fs::copy(from, &partial).map_err(io)?;
        std::fs::rename(&partial, folder.join(SHARED)).map_err(io)
    }

    pub fn shared(&self, id: &str) -> PackResult<Vec<u8>> {
        std::fs::read(self.place(id)?.join(SHARED)).map_err(|_| missing())
    }

    /// Path of one thing that was sent.
    pub fn item(&self, id: &str, item: &str) -> PackResult<PathBuf> {
        let path = self.place(id)?.join(item);
        if is_item(item) && path.is_file() {
            Ok(path)
        } else {
            Err(PackError::new(ErrorCode::NotFound, "no such item"))
        }
    }

    pub fn remove_item(&self, id: &str, item: &str) -> PackResult<()> {
        std::fs::remove_file(self.item(id, item)?).map_err(io)
    }

    pub fn remove(&self, id: &str) -> PackResult<()> {
        std::fs::remove_dir_all(self.place(id)?).map_err(io)
    }

    /// Removes every box of a pack that goes away.
    pub fn forget(&self, pack: &str) -> PackResult<()> {
        for seen in self.list()?.iter().filter(|seen| seen.pack == pack) {
            self.remove(&seen.id)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_box_belongs_to_one_pack_and_has_an_end() {
        let folder = tempfile::tempdir().unwrap();
        let boxes = Boxes::new(folder.path().join("boxes"));
        let id = "a".repeat(64);
        assert!(boxes.put(&id, b"x").is_err());
        boxes.open(&id, "memo", "phone").unwrap();
        boxes.open(&id, "memo", "phone").unwrap();
        assert!(boxes.open(&id, "other", "phone").is_err());
        assert!(boxes.belongs(&id, "memo") && !boxes.belongs(&id, "other"));
        assert_eq!(boxes.put(&id, b"one").unwrap(), "000000000001");
        assert_eq!(boxes.put(&id, b"two").unwrap(), "000000000002");
        assert_eq!(boxes.list().unwrap()[0].items.len(), 2);
        assert!(boxes.item(&id, "../about.json").is_err());
        boxes.remove_item(&id, "000000000001").unwrap();
        assert_eq!(boxes.put(&id, b"three").unwrap(), "000000000003");
        for _ in 2..MOST_ITEMS {
            boxes.put(&id, b"x").unwrap();
        }
        assert_eq!(
            boxes.put(&id, b"x").unwrap_err().code,
            ErrorCode::LimitExceeded
        );
        for name in ["../a", "", &"A".repeat(64)] {
            assert!(boxes.open(name, "memo", "").is_err());
        }
        boxes.forget("memo").unwrap();
        assert!(boxes.list().unwrap().is_empty());
    }
}

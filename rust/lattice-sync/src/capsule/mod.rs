//! Backups of a protected data folder that store each piece of content once.
//!
//! Databases are read page by page in one read transaction each, other files through content-defined
//! cuts. A piece is known by an HMAC of its content under a key of its own, so whoever sees the
//! folder cannot tell what a piece holds, not even by guessing it. New pieces are sealed into pack
//! files, and a snapshot is a sealed list of pieces. The folder keeps a copy of the key file, so
//! the recovery code opens the backups when the computer is gone.

mod keep;
mod packs;
mod place;
mod restore;
mod snapshot;
#[cfg(test)]
mod tests;

use std::fs::File;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use lattice_base::store::CoreError;
use lattice_vault::sealed::{self, Header};
use lattice_vault::{Key, Vault, VaultError};
use serde::{Deserialize, Serialize};

pub use keep::{Checked, Kept, Retention};
pub use place::{place, waiting, withdraw, Placed, Waiting, STAGE};
pub use restore::stage;
pub use snapshot::{Entry, Kind, Snapshot, Summary, Taken};

use packs::Index;

/// The scope of the key that seals every backup of a data folder.
pub const SCOPE: &str = "capsule";

const SCHEMA: &str = "lattice.capsule.v1";
const MARK: &str = "capsule.json";
const INDEX: &str = "index";
const PACKS: &str = "packs";
const SNAPSHOTS: &str = "snapshots";
const LOCK: &str = "lock";

const CHUNK_CONTEXT: &[u8] = b"lattice.capsule.chunk.v1";
const INDEX_CONTEXT: &[u8] = b"lattice.capsule.index.v1";
const SNAPSHOT_CONTEXT: &[u8] = b"lattice.capsule.snapshot.v1";

#[derive(Debug)]
pub enum CapsuleError {
    Io(String),
    Vault(VaultError),
    Store(CoreError),
    /// A piece is missing, or it is not what it was when it was stored.
    Damaged(String),
    /// The folder or the request does not allow it.
    Refused(String),
    /// Another program works in this folder.
    Busy,
    /// The work was called off. What was stored is used by the next run.
    Stopped,
}

impl std::fmt::Display for CapsuleError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Io(detail) | Self::Refused(detail) => f.write_str(detail),
            Self::Vault(error) => error.fmt(f),
            Self::Store(error) => error.fmt(f),
            Self::Damaged(detail) => write!(f, "the backup is damaged: {detail}"),
            Self::Busy => f.write_str("another program is using this backup folder"),
            Self::Stopped => f.write_str("the backup was called off"),
        }
    }
}

impl std::error::Error for CapsuleError {}

impl From<VaultError> for CapsuleError {
    fn from(error: VaultError) -> Self {
        Self::Vault(error)
    }
}

impl From<CoreError> for CapsuleError {
    fn from(error: CoreError) -> Self {
        Self::Store(error)
    }
}

impl From<io::Error> for CapsuleError {
    fn from(error: io::Error) -> Self {
        Self::Io(error.to_string())
    }
}

pub type Result<T> = std::result::Result<T, CapsuleError>;

fn failed(what: &str, path: &Path) -> impl FnOnce(io::Error) -> CapsuleError {
    let text = format!("cannot {what} {}", path.display());
    move |error| CapsuleError::Io(format!("{text}: {error}"))
}

/// Where a running piece of work is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Progress {
    pub done: u64,
    pub total: u64,
}

/// Hears of progress. It ends the work by returning false.
pub type Watch<'a> = &'a mut dyn FnMut(Progress) -> bool;

#[derive(Serialize, Deserialize)]
struct Mark {
    schema: String,
    key: String,
    created_at: String,
}

/// An opened backup folder.
pub struct Capsule {
    folder: PathBuf,
    key: Key,
    names: Key,
    index: Index,
    /// Nobody else writes here while this is held.
    _lock: File,
}

fn private_folder(path: &Path) -> Result<()> {
    std::fs::create_dir_all(path).map_err(failed("create", path))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700))
            .map_err(failed("restrict", path))?;
    }
    Ok(())
}

fn read_mark(folder: &Path) -> Result<Option<Mark>> {
    let path = folder.join(MARK);
    let bytes = match std::fs::read(&path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(failed("read", &path)(error)),
    };
    let mark: Mark = serde_json::from_slice(&bytes)
        .map_err(|error| CapsuleError::Damaged(format!("{MARK}: {error}")))?;
    if mark.schema != SCHEMA {
        return Err(CapsuleError::Refused(format!(
            "this backup folder is of another version ({})",
            mark.schema
        )));
    }
    Ok(Some(mark))
}

/// Whether `folder` has backups, whoever they belong to.
pub fn exists(folder: &Path) -> Result<bool> {
    read_mark(folder).map(|mark| mark.is_some())
}

fn is_empty(folder: &Path) -> Result<bool> {
    let mut entries = std::fs::read_dir(folder).map_err(failed("read", folder))?;
    // WHY: a file manager leaves its own notes in a folder that a person just made.
    Ok(entries.all(|entry| {
        entry.is_ok_and(|entry| {
            let name = entry.file_name();
            name == ".DS_Store" || name == "desktop.ini" || name == "Thumbs.db"
        })
    }))
}

/// Whether backups can be kept in `folder`: it is new, empty, or has backups of this vault.
pub fn accepts(folder: &Path, vault: &Vault) -> Result<()> {
    let key = vault.scope_key(SCOPE)?;
    match read_mark(folder)? {
        Some(mark) if mark.key == key.id().to_string() => Ok(()),
        Some(_) => Err(CapsuleError::Refused(
            "this folder has backups that belong to other keys".into(),
        )),
        None if !folder.exists() || is_empty(folder)? => Ok(()),
        None => Err(CapsuleError::Refused(
            "this folder is not empty and has no backups".into(),
        )),
    }
}

impl Capsule {
    /// Opens the backups of an opened data folder, and starts them in an empty `folder`.
    pub fn open(folder: &Path, vault: &Vault, now: &str) -> Result<Self> {
        accepts(folder, vault)?;
        for part in [folder, &folder.join(PACKS), &folder.join(SNAPSHOTS)] {
            private_folder(part)?;
        }
        let key = vault.scope_key(SCOPE)?;
        if read_mark(folder)?.is_none() {
            let mark = Mark {
                schema: SCHEMA.into(),
                key: key.id().to_string(),
                created_at: now.into(),
            };
            sealed::replace(&folder.join(MARK), &to_json(&mark)?)?;
        }
        let capsule = Self::with_key(folder, key)?;
        capsule.refresh_keys(vault)?;
        Ok(capsule)
    }

    /// Opens the backups of a data folder that is not here, with the recovery code it had.
    pub fn open_with_code(folder: &Path, code: &str) -> Result<Self> {
        let mark = read_mark(folder)?
            .ok_or_else(|| CapsuleError::Refused("this folder has no backups".into()))?;
        let vault = Vault::open_with_code(folder, code)?;
        let key = vault
            .scope_key_if_any(SCOPE)
            .filter(|key| key.id().to_string() == mark.key)
            .ok_or_else(|| VaultError::Destroyed(SCOPE.into()))?;
        Self::with_key(folder, key)
    }

    fn with_key(folder: &Path, key: Key) -> Result<Self> {
        let path = folder.join(LOCK);
        let lock = File::options()
            .create(true)
            .truncate(false)
            .write(true)
            .open(&path)
            .map_err(failed("lock", &path))?;
        lock.try_lock().map_err(|error| match error {
            std::fs::TryLockError::WouldBlock => CapsuleError::Busy,
            std::fs::TryLockError::Error(error) => failed("lock", &path)(error),
        })?;
        let names = key.derive(&[], "lattice.capsule.name.v1");
        let index = Index::load(folder, &key, &names)?;
        Ok(Self {
            folder: folder.to_path_buf(),
            key,
            names,
            index,
            _lock: lock,
        })
    }

    pub fn folder(&self) -> &Path {
        &self.folder
    }

    /// Copies the key file beside the backups. Call it also after the ways to open the data folder
    /// have changed, or the copy still opens with an old recovery code.
    pub fn refresh_keys(&self, vault: &Vault) -> Result<()> {
        copy_keys(&self.folder, vault)
    }

    /// The bytes that the backups take on the disk.
    pub fn stored_bytes(&self) -> Result<u64> {
        self.index.stored_bytes(&self.folder)
    }

    /// How many different pieces are stored.
    pub fn piece_count(&self) -> usize {
        self.index.len()
    }
}

/// Puts the key file of `vault` beside the backups in `folder`, when there are any.
pub fn copy_keys(folder: &Path, vault: &Vault) -> Result<()> {
    if read_mark(folder)?.is_none() {
        return Ok(());
    }
    let keys = vault
        .root()
        .join(lattice_vault::KEY_FOLDER)
        .join(lattice_vault::KEY_FILE);
    let bytes = std::fs::read(&keys).map_err(failed("read", &keys))?;
    let kept = folder.join(lattice_vault::KEY_FOLDER);
    let copy = kept.join(lattice_vault::KEY_FILE);
    if std::fs::read(&copy).is_ok_and(|copy| copy == bytes) {
        return Ok(());
    }
    private_folder(&kept)?;
    sealed::replace(&copy, &bytes)?;
    Ok(())
}

/// The names of the snapshots that lie in `folder`.
pub fn snapshot_ids(folder: &Path) -> Result<Vec<String>> {
    snapshot::ids(folder)
}

/// Deletes every backup in `folder` and nothing else that may lie there.
pub fn erase(folder: &Path) -> Result<()> {
    if read_mark(folder)?.is_none() {
        return Ok(());
    }
    for part in [PACKS, SNAPSHOTS, lattice_vault::KEY_FOLDER] {
        remove_folder(&folder.join(part))?;
    }
    for part in [INDEX, MARK, LOCK] {
        remove_file(&folder.join(part))?;
    }
    let _ = std::fs::remove_dir(folder);
    Ok(())
}

fn remove_folder(path: &Path) -> Result<()> {
    match std::fs::remove_dir_all(path) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => Err(failed("delete", path)(error)),
        _ => Ok(()),
    }
}

fn remove_file(path: &Path) -> Result<()> {
    match std::fs::remove_file(path) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => Err(failed("delete", path)(error)),
        _ => Ok(()),
    }
}

fn sync_folder(path: &Path) -> Result<()> {
    #[cfg(unix)]
    File::open(path)
        .and_then(|folder| folder.sync_all())
        .map_err(failed("store", path))?;
    #[cfg(not(unix))]
    let _ = path;
    Ok(())
}

fn to_json(value: &impl Serialize) -> Result<Vec<u8>> {
    serde_json::to_vec(value).map_err(|error| CapsuleError::Io(error.to_string()))
}

/// Opens bytes that this folder's key sealed.
fn unseal(key: &Key, context: &[u8], stored: &[u8], what: &str) -> Result<Vec<u8>> {
    let known = Header::read(&mut { stored })?.is_some_and(|header| header.key_id() == key.id());
    if !known {
        return Err(CapsuleError::Damaged(format!("{what} has no seal of ours")));
    }
    sealed::open(key, context, stored)
        .map_err(|_| CapsuleError::Damaged(format!("{what} does not match its seal")))
}

/// The opened data folder that a path belongs to.
fn vault_at(root: &Path) -> Result<Arc<Vault>> {
    lattice_vault::registry::open_for(&root.join(lattice_vault::KEY_FOLDER)).ok_or_else(|| {
        CapsuleError::Refused("only a protected data folder can be backed up or restored".into())
    })
}

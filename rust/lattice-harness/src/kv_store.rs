//! Encrypted files that let a model server continue a conversation after a restart.
//!
//! A slot is written by the model server into a folder in memory and only leaves it encrypted
//! with a key that belongs to its workspace, so destroying that key ends every slot of the
//! workspace at once. The model, its files and its settings are part of the name and of what the
//! encryption checks, so another model never reads a slot. Before one is used again, the commit
//! log is asked whether anything it could contain was withdrawn since it was written.

use std::fs;
use std::io::{self, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use lattice_base::resource::kv::{PrefixKey, SlotKeeper};
use lattice_base::runtime::{epoch, from_hex, hex_lower};
use lattice_sys::RamFolder;
use lattice_vault::sealed::{Header, SealedReader, SealedWriter};
use lattice_vault::{registry, Vault};

pub const DEFAULT_KV_CACHE_BUDGET_BYTES: u64 = 4 * 1024 * 1024 * 1024;

const CONTEXT: &[u8] = b"lattice.kv.v1";
const FOLDER: &str = "kv_cache";
const ENDING: &str = "slot";

/// Slots nobody continued for this long are deleted.
const LIFETIME: Duration = Duration::from_secs(7 * 24 * 60 * 60);

/// How long writing one slot can take at most.
const UNFINISHED: Duration = Duration::from_secs(60 * 60);

/// The largest slot that is moved through memory.
const LARGEST: u64 = 1024 * 1024 * 1024;

/// Memory that has to stay free for everything else while a slot passes through.
const HEADROOM: u64 = 512 * 1024 * 1024;

/// A position in the commit log of one graph.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LogPosition {
    pub lineage: [u8; 16],
    pub seq: u64,
}

impl LogPosition {
    const BYTES: usize = 24;

    fn to_bytes(self) -> [u8; Self::BYTES] {
        let mut out = [0; Self::BYTES];
        out[..16].copy_from_slice(&self.lineage);
        out[16..].copy_from_slice(&self.seq.to_le_bytes());
        out
    }

    fn from_bytes(bytes: [u8; Self::BYTES]) -> Self {
        let (mut lineage, mut seq) = ([0; 16], [0; 8]);
        lineage.copy_from_slice(&bytes[..16]);
        seq.copy_from_slice(&bytes[16..]);
        Self {
            lineage,
            seq: u64::from_le_bytes(seq),
        }
    }
}

/// What the graph knows about records that were deleted or hidden.
pub trait WithdrawalLog: Send + Sync {
    /// Ends the cached prompts of every withdrawal so far, and returns how far that reaches.
    fn follow(&self) -> Option<LogPosition>;

    /// Whether nothing that a prompt in `workspace` could contain was withdrawn after `since`.
    fn holds(&self, since: LogPosition, workspace: u64) -> bool;
}

/// The name of the key for the slots of `workspace`.
pub fn key_scope(workspace: u64) -> String {
    format!("workspace:{workspace:016x}")
}

/// What the place of a slot and its encryption are made of.
#[derive(Debug, Clone, Copy)]
struct Name {
    engine: [u8; 32],
    workspace: u64,
    digest: [u8; 32],
}

impl From<&PrefixKey> for Name {
    fn from(key: &PrefixKey) -> Self {
        Self {
            engine: *key.engine.as_bytes(),
            workspace: key.scope.workspace(),
            digest: *key.scope.digest(),
        }
    }
}

impl Name {
    /// Reads the name back from where the slot is.
    fn of(path: &Path) -> Option<Self> {
        let mut parts = path.iter().rev();
        let digest = parts
            .next()?
            .to_str()?
            .strip_suffix(&format!(".{ENDING}"))?;
        let workspace = u64::from_str_radix(parts.next()?.to_str()?, 16).ok()?;
        Some(Self {
            engine: from_hex(parts.next()?.to_str()?)?,
            workspace,
            digest: from_hex(digest)?,
        })
    }

    fn path(&self, root: &Path) -> PathBuf {
        root.join(hex_lower(&self.engine))
            .join(format!("{:016x}", self.workspace))
            .join(format!("{}.{ENDING}", hex_lower(&self.digest)))
    }

    fn context(&self) -> Vec<u8> {
        let mut context = CONTEXT.to_vec();
        context.extend_from_slice(&self.engine);
        context.extend_from_slice(&self.workspace.to_le_bytes());
        context.extend_from_slice(&self.digest);
        context
    }
}

/// The slot files of one data folder.
#[derive(Debug)]
pub struct KvSessionStore {
    root: PathBuf,
    budget_bytes: u64,
}

impl KvSessionStore {
    pub fn new(data_dir: &Path, budget_bytes: u64) -> Self {
        Self {
            root: data_dir.join(FOLDER),
            budget_bytes: budget_bytes.max(1024),
        }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    fn slot_path(&self, key: &PrefixKey) -> PathBuf {
        Name::from(key).path(&self.root)
    }

    /// Encrypts everything `plain` holds and stores it under `key`.
    pub fn store(
        &self,
        vault: &Vault,
        key: &PrefixKey,
        position: LogPosition,
        plain: &mut impl Read,
    ) -> io::Result<()> {
        let name = Name::from(key);
        let path = name.path(&self.root);
        let folder = path.parent().unwrap_or(&self.root);
        fs::create_dir_all(folder)?;
        restrict(&self.root);
        restrict(folder);
        let secret = vault
            .scope_key(&key_scope(name.workspace))
            .map_err(|error| io::Error::other(error.to_string()))?;
        // WHY: the name ends like a finished slot, so whatever deletes slots finds this one too.
        let temp = tempfile::Builder::new()
            .prefix("new-")
            .suffix(&format!(".{ENDING}"))
            .tempfile_in(folder)?;
        let mut sealed = SealedWriter::new(temp, &secret, &name.context())?;
        sealed.write_all(&position.to_bytes())?;
        io::copy(plain, &mut sealed)?;
        sealed
            .finish()?
            .persist(&path)
            .map_err(|error| error.error)?;
        self.enforce_budget(&path);
        Ok(())
    }

    /// Decrypts what is stored under `key`, once `usable` agrees with its position. What can't be
    /// used is deleted.
    pub fn load(
        &self,
        vault: &Vault,
        key: &PrefixKey,
        usable: impl FnOnce(LogPosition) -> bool,
        plain: &mut impl Write,
    ) -> io::Result<bool> {
        let path = self.slot_path(key);
        // WHY: Windows changes the time of a file only through a handle that may write to it.
        let Ok(file) = fs::OpenOptions::new().read(true).write(true).open(&path) else {
            return Ok(false);
        };
        let done = open_slot(vault, &Name::from(key), &file, usable).and_then(|sealed| {
            sealed
                .map(|mut sealed| io::copy(&mut sealed, plain))
                .transpose()
                .map(|copied| copied.is_some())
        });
        match done {
            Ok(true) => {
                // WHY: the time of the last use decides what goes first, and a wrong one harms nothing.
                let _ = file.set_modified(SystemTime::now());
            }
            _ => {
                fs::remove_file(&path)?;
            }
        }
        done
    }

    /// Deletes every slot of `workspace`, whichever model wrote it.
    pub fn purge_workspace(&self, workspace: &str) -> io::Result<usize> {
        let folder = format!("{:016x}", epoch::workspace_tag(workspace));
        let mut removed = 0;
        for engine in folders(&self.root) {
            let path = engine.join(&folder);
            if path.is_dir() {
                removed += slots(&path).len();
                fs::remove_dir_all(&path)?;
            }
        }
        Ok(removed)
    }

    pub fn purge(&self) -> io::Result<()> {
        match fs::remove_dir_all(&self.root) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
            _ => Ok(()),
        }
    }

    /// Deletes what can never be used again: old slots, broken ones, those without a key, and
    /// those of a position and workspace that `usable` refuses.
    pub fn sweep(
        &self,
        vault: Option<&Vault>,
        usable: impl Fn(LogPosition, u64) -> bool,
    ) -> io::Result<()> {
        let Some(vault) = vault else {
            return self.purge();
        };
        for (path, meta) in slots(&self.root) {
            // WHY: a slot that is being written has no name yet and becomes one within moments.
            if unfinished(&path) && !older_than(&meta, UNFINISHED) {
                continue;
            }
            let good = Name::of(&path).is_some_and(|name| {
                let holds = |since| usable(since, name.workspace);
                fs::File::open(&path).is_ok_and(|file| {
                    let sealed = open_slot(vault, &name, &file, holds);
                    sealed.is_ok_and(|sealed| sealed.is_some())
                })
            });
            if !good {
                fs::remove_file(&path)?;
            }
        }
        Ok(())
    }

    pub fn total_bytes(&self) -> u64 {
        slots(&self.root).iter().map(|(_, meta)| meta.len()).sum()
    }

    fn enforce_budget(&self, newest: &Path) {
        let mut files = slots(&self.root);
        let mut total: u64 = files.iter().map(|(_, meta)| meta.len()).sum();
        files.sort_by_key(|(_, meta)| meta.modified().unwrap_or(SystemTime::UNIX_EPOCH));
        for (path, meta) in files {
            if total <= self.budget_bytes {
                return;
            }
            if path != newest && fs::remove_file(&path).is_ok() {
                total = total.saturating_sub(meta.len());
            }
        }
    }
}

fn unfinished(path: &Path) -> bool {
    path.file_name()
        .is_some_and(|name| name.to_string_lossy().starts_with("new-"))
}

fn older_than(meta: &fs::Metadata, limit: Duration) -> bool {
    meta.modified()
        .ok()
        .and_then(|used| used.elapsed().ok())
        .is_some_and(|age| age > limit)
}

/// The content of a slot, unless it is too old, sealed with a key that is gone, or refused.
fn open_slot<'a>(
    vault: &Vault,
    name: &Name,
    file: &'a fs::File,
    usable: impl FnOnce(LogPosition) -> bool,
) -> io::Result<Option<SealedReader<BufReader<&'a fs::File>>>> {
    if older_than(&file.metadata()?, LIFETIME) {
        return Ok(None);
    }
    let mut file = BufReader::new(file);
    let Some(header) = Header::read(&mut file)? else {
        return Ok(None);
    };
    let Ok(secret) = vault.key_named(header.key_id()) else {
        return Ok(None);
    };
    let mut sealed = SealedReader::new(file, &header, &secret, &name.context())?;
    let mut position = [0; LogPosition::BYTES];
    sealed.read_exact(&mut position)?;
    Ok(usable(LogPosition::from_bytes(position)).then_some(sealed))
}

fn folders(root: &Path) -> Vec<PathBuf> {
    let entries = fs::read_dir(root).into_iter().flatten().flatten();
    entries
        .map(|entry| entry.path())
        .filter(|path| path.is_dir())
        .collect()
}

fn slots(root: &Path) -> Vec<(PathBuf, fs::Metadata)> {
    let mut out = Vec::new();
    let mut open = vec![root.to_path_buf()];
    while let Some(folder) = open.pop() {
        for entry in fs::read_dir(&folder).into_iter().flatten().flatten() {
            let path = entry.path();
            if path.is_dir() {
                open.push(path);
            } else if path.extension().is_some_and(|ending| ending == ENDING) {
                out.extend(entry.metadata().ok().map(|meta| (path, meta)));
            }
        }
    }
    out
}

fn restrict(path: &Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        // WHY: the files are encrypted, so this only hides their names and sizes.
        let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o700));
    }
    #[cfg(not(unix))]
    let _ = path;
}

/// Moves slots between a model server and the store of a protected data folder.
pub struct KvKeeper {
    store: Arc<KvSessionStore>,
    vault: Arc<Vault>,
    log: Arc<dyn WithdrawalLog>,
    ram: RamFolder,
}

impl KvKeeper {
    /// Returns nothing where slots can't be kept safely: the data folder isn't protected, or the
    /// system offers no folder in memory. Either way, what can't be used any more is deleted.
    pub fn open(store: Arc<KvSessionStore>, log: Arc<dyn WithdrawalLog>) -> Option<Arc<Self>> {
        let vault = registry::open_for(store.root());
        let holds = |since, workspace| log.holds(since, workspace);
        if let Err(error) = store.sweep(vault.as_deref(), holds) {
            tracing::error!("kept prompts were not cleaned up: {error}");
            return None;
        }
        let vault = vault?;
        let ram = RamFolder::create(LARGEST)
            .inspect_err(|error| tracing::info!("prompts are not kept: {error}"));
        let keeper = Arc::new(Self {
            store,
            vault,
            log,
            ram: ram.ok()?,
        });
        let weak = Arc::downgrade(&keeper.store);
        epoch::on_policy_change(move |_| {
            if let Some(Err(error)) = weak.upgrade().map(|store| store.purge()) {
                tracing::error!("kept prompts of the last policy were not deleted: {error}");
            }
        });
        Some(keeper)
    }

    /// Deletes the slots that can't be used any more.
    pub fn tidy(&self) -> io::Result<()> {
        let holds = |since, workspace| self.log.holds(since, workspace);
        self.store.sweep(Some(&self.vault), holds)
    }

    fn store(&self, key: &PrefixKey, file: &str) -> io::Result<bool> {
        let mut plain = fs::File::open(self.ram.path().join(file))?;
        if plain.metadata()?.len() > LARGEST.min(self.store.budget_bytes) {
            return Ok(false);
        }
        let Some(position) = self.log.follow().filter(|_| key.is_current()) else {
            return Ok(false);
        };
        self.store.store(&self.vault, key, position, &mut plain)?;
        // WHY: whoever withdraws first moves the epoch on and then deletes, so one of both sees it.
        if !key.is_current() {
            fs::remove_file(self.store.slot_path(key))?;
            return Ok(false);
        }
        Ok(true)
    }

    fn fetch(&self, key: &PrefixKey, file: &str) -> io::Result<bool> {
        let Ok(meta) = fs::metadata(self.store.slot_path(key)) else {
            return Ok(false);
        };
        if !self.fits(meta.len()) {
            return Ok(false);
        }
        let mut plain = fs::File::create_new(self.ram.path().join(file))?;
        let holds = |since| self.log.holds(since, key.scope.workspace());
        self.store.load(&self.vault, key, holds, &mut plain)
    }

    fn fits(&self, bytes: u64) -> bool {
        let free = lattice_sys::memory().available.unwrap_or(u64::MAX);
        self.ram.free() >= bytes && free >= bytes.saturating_add(HEADROOM)
    }
}

impl SlotKeeper for KvKeeper {
    fn folder(&self) -> &Path {
        self.ram.path()
    }

    fn ready(&self) -> bool {
        self.fits(HEADROOM)
    }

    fn keep(&self, key: &PrefixKey, file: &str) -> bool {
        self.store(key, file).unwrap_or_else(|error| {
            tracing::warn!("a prompt was not kept: {error}");
            false
        })
    }

    fn recall(&self, key: &PrefixKey, file: &str) -> bool {
        self.fetch(key, file).unwrap_or_else(|error| {
            tracing::warn!("a kept prompt can't be used: {error}");
            false
        })
    }
}

#[cfg(test)]
mod tests;

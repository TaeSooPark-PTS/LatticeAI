//! Keeps what a slot holds for the next run of the program.
//!
//! The model server writes the slot to a folder in memory, and from there it goes to storage
//! encrypted. Nothing here decides whether a kept slot may still be used: the keeper does, each
//! time one is asked for.

use std::collections::{BTreeMap, HashSet};
use std::future::Future;
use std::path::Path;
use std::pin::Pin;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use super::PrefixKey;
use crate::runtime::lock;

/// How long a conversation rests before its slot is written out.
pub(super) const REST: Duration = Duration::from_secs(60);

/// Shorter prompts are read again faster than they are fetched.
const WORTH_KEEPING: u64 = 256;

/// Numbers the files, because every model server uses the same folder.
static FILES: AtomicU64 = AtomicU64::new(0);

/// The answer to a request to a model server.
pub type Transfer<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// Encrypted storage for slots. Its calls block.
pub trait SlotKeeper: Send + Sync {
    /// The folder the model server writes to and reads from. It is never on a disk.
    fn folder(&self) -> &Path;

    /// Whether there is memory for another file.
    fn ready(&self) -> bool {
        true
    }

    /// Stores `file` of the folder under `key`, unless something in it was withdrawn.
    fn keep(&self, key: &PrefixKey, file: &str) -> bool;

    /// Puts what is stored under `key` into the folder as `file`, if it may still be used.
    fn recall(&self, key: &PrefixKey, file: &str) -> bool;
}

/// The model server's own way to write a slot to a file of the folder and to read it back.
pub trait SlotPort: Send + Sync {
    /// Returns how many tokens were written.
    fn save<'a>(&'a self, slot: u32, file: &'a str) -> Transfer<'a, Option<u64>>;

    fn restore<'a>(&'a self, slot: u32, file: &'a str) -> Transfer<'a, bool>;
}

pub(super) struct Keeping {
    keeper: Arc<dyn SlotKeeper>,
    port: Arc<dyn SlotPort>,
    /// The turn that last changed each slot, for slots not written out since.
    changed: Mutex<BTreeMap<usize, (u64, PrefixKey)>>,
    /// The prompts being written out. A request for one waits instead of starting over.
    leaving: Mutex<HashSet<PrefixKey>>,
    turns: AtomicU64,
}

/// A file of the folder. It is gone when this is.
struct Passing<'a> {
    keeper: &'a Arc<dyn SlotKeeper>,
    name: String,
}

impl Drop for Passing<'_> {
    fn drop(&mut self) {
        // WHY: the file is often gone already, and the whole folder goes when the program ends.
        let _ = std::fs::remove_file(self.keeper.folder().join(&self.name));
    }
}

impl Keeping {
    pub(super) fn new(keeper: Arc<dyn SlotKeeper>, port: Arc<dyn SlotPort>) -> Self {
        Self {
            keeper,
            port,
            changed: Mutex::default(),
            leaving: Mutex::default(),
            turns: AtomicU64::new(0),
        }
    }

    fn passing(&self) -> Passing<'_> {
        Passing {
            keeper: &self.keeper,
            name: format!("{:x}.slot", FILES.fetch_add(1, Ordering::Relaxed)),
        }
    }

    /// Notes that a request changed `slot`, and names the change.
    pub(super) fn change(&self, slot: usize, key: PrefixKey) -> u64 {
        let turn = self.turns.fetch_add(1, Ordering::Relaxed);
        lock(&self.changed).insert(slot, (turn, key));
        turn
    }

    pub(super) fn forget(&self, slot: usize) {
        lock(&self.changed).remove(&slot);
    }

    pub(super) fn waiting(&self) -> Vec<(usize, u64)> {
        lock(&self.changed)
            .iter()
            .map(|(slot, (turn, _))| (*slot, *turn))
            .collect()
    }

    /// The prompt in `slot`, if `turn` is still the last that changed it.
    pub(super) fn unchanged_since(&self, slot: usize, turn: u64) -> Option<PrefixKey> {
        lock(&self.changed)
            .get(&slot)
            .filter(|(last, _)| *last == turn)
            .map(|(_, key)| key.clone())
    }

    pub(super) fn is_leaving(&self, key: &PrefixKey) -> bool {
        lock(&self.leaving).contains(key)
    }

    pub(super) fn leave(&self, key: &PrefixKey) {
        lock(&self.leaving).insert(key.clone());
    }

    pub(super) fn left(&self, key: &PrefixKey) {
        lock(&self.leaving).remove(key);
    }

    /// Writes `slot` out. `release` is called as soon as the slot is free again.
    pub(super) async fn keep(&self, slot: u32, key: PrefixKey, release: impl FnOnce()) -> bool {
        let passing = self.passing();
        let tokens = if self.keeper.ready() {
            self.port.save(slot, &passing.name).await
        } else {
            None
        };
        release();
        if tokens.is_none_or(|tokens| tokens < WORTH_KEEPING) {
            return false;
        }
        let (keeper, name) = (Arc::clone(&self.keeper), passing.name.clone());
        tokio::task::spawn_blocking(move || keeper.keep(&key, &name))
            .await
            .unwrap_or(false)
    }

    /// Fills `slot` with what an earlier run kept under `key`.
    pub(super) async fn recall(&self, slot: u32, key: &PrefixKey) -> bool {
        let passing = self.passing();
        let (keeper, name) = (Arc::clone(&self.keeper), passing.name.clone());
        let asked = key.clone();
        let found = tokio::task::spawn_blocking(move || keeper.recall(&asked, &name))
            .await
            .unwrap_or(false);
        found && self.port.restore(slot, &passing.name).await && key.is_current()
    }
}

//! Process-wide cache of native HNSW graphs keyed by database, model, and dimension.
//!
//! The map itself sits behind one short-lived lock that is only held to look a key up,
//! stamp its recency, or insert/evict a slot. Each slot owns its own lock, so syncing one
//! database never blocks readers of another, and readers of one never block each other. Eviction removes the least
//! recently used slot; an in-flight query keeps its graph alive through the slot's `Arc`.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{
    Arc, Mutex, MutexGuard, PoisonError, RwLock, RwLockReadGuard, RwLockWriteGuard, TryLockError,
    TryLockResult,
};
use std::time::{Duration, Instant};

use crate::hnsw::CachedGraph;

pub(crate) type GraphKey = (PathBuf, String, usize);

const POLL: Duration = Duration::from_micros(200);
/// How long a catch-up lets waiting readers go first between two of its steps.
const GIVE_WAY: Duration = Duration::from_millis(20);

#[derive(Default)]
pub(crate) struct Entry {
    pub(crate) graph: RwLock<Option<CachedGraph>>,
    pub(crate) bytes: AtomicUsize,
    pub(crate) catching_up: AtomicBool,
    waiting: AtomicUsize,
    last_query: Mutex<Option<Instant>>,
}

impl Entry {
    pub(crate) fn write(&self) -> RwLockWriteGuard<'_, Option<CachedGraph>> {
        self.graph.write().unwrap_or_else(PoisonError::into_inner)
    }

    pub(crate) fn read(&self) -> RwLockReadGuard<'_, Option<CachedGraph>> {
        self.graph.read().unwrap_or_else(PoisonError::into_inner)
    }

    /// Reads the graph unless a writer holds it for longer than `patience`.
    pub(crate) fn read_within(
        &self,
        patience: Duration,
    ) -> Option<RwLockReadGuard<'_, Option<CachedGraph>>> {
        self.waiting.fetch_add(1, Ordering::AcqRel);
        let guard = within(patience, || self.graph.try_read());
        self.waiting.fetch_sub(1, Ordering::AcqRel);
        guard
    }

    /// Takes the graph for a change unless others hold it for longer than `patience`.
    pub(crate) fn write_within(
        &self,
        patience: Duration,
    ) -> Option<RwLockWriteGuard<'_, Option<CachedGraph>>> {
        within(patience, || self.graph.try_write())
    }

    /// Lets the readers that are waiting right now go first.
    pub(crate) fn give_way(&self) {
        let deadline = Instant::now() + GIVE_WAY;
        while self.waiting.load(Ordering::Acquire) > 0 && Instant::now() < deadline {
            std::thread::sleep(POLL);
        }
    }

    pub(crate) fn touch(&self) {
        *lock(&self.last_query) = Some(Instant::now());
    }

    pub(crate) fn idle_for(&self, rest: Duration) -> bool {
        lock(&self.last_query).is_none_or(|last| last.elapsed() >= rest)
    }
}

fn within<G>(patience: Duration, attempt: impl Fn() -> TryLockResult<G>) -> Option<G> {
    let deadline = Instant::now() + patience;
    loop {
        match attempt() {
            Ok(guard) => return Some(guard),
            Err(TryLockError::Poisoned(poisoned)) => return Some(poisoned.into_inner()),
            Err(TryLockError::WouldBlock) if Instant::now() >= deadline => return None,
            Err(TryLockError::WouldBlock) => std::thread::sleep(POLL),
        }
    }
}

struct Slot {
    entry: Arc<Entry>,
    last_used: u64,
}

pub(crate) struct GraphCache {
    slots: Mutex<HashMap<GraphKey, Slot>>,
    clock: AtomicU64,
    capacity: usize,
}

pub(crate) struct Checkout {
    pub(crate) entry: Arc<Entry>,
    pub(crate) miss: bool,
}

pub(crate) fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl GraphCache {
    pub(super) fn entries(&self) -> Vec<(GraphKey, Arc<Entry>)> {
        lock(&self.slots)
            .iter()
            .map(|(key, slot)| (key.clone(), slot.entry.clone()))
            .collect()
    }
    pub(crate) fn new(capacity: usize) -> Self {
        Self {
            slots: Mutex::new(HashMap::new()),
            clock: AtomicU64::new(0),
            capacity: capacity.max(1),
        }
    }

    pub(crate) fn checkout(&self, key: &GraphKey) -> Checkout {
        let tick = self.clock.fetch_add(1, Ordering::Relaxed);
        let mut slots = lock(&self.slots);
        if let Some(slot) = slots.get_mut(key) {
            slot.last_used = tick;
            return Checkout {
                entry: Arc::clone(&slot.entry),
                miss: false,
            };
        }
        while slots.len() >= self.capacity {
            let Some(victim) = least_recent(&slots) else {
                break;
            };
            slots.remove(&victim);
        }
        let entry = Arc::new(Entry::default());
        slots.insert(
            key.clone(),
            Slot {
                entry: Arc::clone(&entry),
                last_used: tick,
            },
        );
        Checkout { entry, miss: true }
    }

    pub(crate) fn resident_bytes(&self) -> usize {
        lock(&self.slots)
            .values()
            .map(|slot| slot.entry.bytes.load(Ordering::Relaxed))
            .sum()
    }

    pub(crate) fn evict_largest(&self, target_bytes: u64) -> u64 {
        let mut slots = lock(&self.slots);
        let mut sized: Vec<_> = slots
            .iter()
            .map(|(key, slot)| (slot.entry.bytes.load(Ordering::Relaxed) as u64, key.clone()))
            .collect();
        sized.sort_by_key(|entry| std::cmp::Reverse(entry.0));
        let mut freed = 0u64;
        for (bytes, key) in sized {
            if freed >= target_bytes {
                break;
            }
            if slots.remove(&key).is_some() {
                freed = freed.saturating_add(bytes);
            }
        }
        freed
    }

    pub(crate) fn any_key(&self, matches: impl Fn(&GraphKey) -> bool) -> bool {
        lock(&self.slots).keys().any(matches)
    }

    pub(crate) fn retain(&self, keep: impl Fn(&GraphKey) -> bool) {
        lock(&self.slots).retain(|key, _| keep(key));
    }

    #[cfg(test)]
    pub(crate) fn contains(&self, key: &GraphKey) -> bool {
        lock(&self.slots).contains_key(key)
    }
}

fn least_recent(slots: &HashMap<GraphKey, Slot>) -> Option<GraphKey> {
    slots
        .iter()
        .min_by_key(|(_, slot)| slot.last_used)
        .map(|(key, _)| key.clone())
}

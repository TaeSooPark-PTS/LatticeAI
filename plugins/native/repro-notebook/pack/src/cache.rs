//! What earlier runs of a notebook left behind: for each cell the values and files it read, what it
//! made from them, and what it showed. The store holds it in pieces, each found by its own hash.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use lattice_pack_sdk::{Bytes, ErrorCode, Host, PackError, PackResult, StoreOp};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::hash;

const PIECE: usize = 3 * 1024 * 1024;
const VERSION: u32 = 1;
/// Results of one cell that are kept, for work that goes back and forth between two inputs.
const KEPT: usize = 4;
const MONTH_MS: u64 = 30 * 24 * 60 * 60 * 1000;
const LARGEST_NOTEBOOK: u64 = 768 * 1024 * 1024;
const LARGEST_STORE: u64 = 1_600 * 1024 * 1024;

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Head {
    version: u32,
    index: String,
    bytes: u64,
    used_ms: u64,
}

/// One result of one cell, as the runner in Python writes and reads it.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct Kept {
    used_ms: u64,
    trace: Value,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct Index {
    cells: BTreeMap<String, Vec<Kept>>,
    sizes: BTreeMap<String, u64>,
}

pub struct Cache {
    scope: String,
    index: Index,
    version: u64,
}

fn blobs_of(trace: &Value) -> impl Iterator<Item = &str> {
    trace["writes"]
        .as_object()
        .into_iter()
        .flat_map(|writes| writes.values())
        .filter_map(|held| held["blob"].as_str())
}

impl Cache {
    fn piece(scope: &str, name: &str, number: usize) -> String {
        format!("n/{scope}/{name}/{number:05}")
    }

    /// Reads what is known about the notebook with this name. Anything damaged counts as unknown.
    pub fn open(host: &dyn Host, name: &str) -> PackResult<Self> {
        let scope = hash(name.as_bytes())[..32].to_owned();
        let mut cache = Self {
            scope,
            index: Index::default(),
            version: 0,
        };
        let Some(entry) = host.store_get(&format!("h/{}", cache.scope))? else {
            return Ok(cache);
        };
        cache.version = entry.version;
        let head = serde_json::from_slice::<Head>(&entry.value.0).ok();
        if let Some(head) = head.filter(|head| head.version == VERSION) {
            if let Some(bytes) = cache.load(host, &head.index)? {
                cache.index = serde_json::from_slice(&bytes).unwrap_or_default();
            }
        }
        Ok(cache)
    }

    /// One kept thing, or nothing when a part of it is missing or differs.
    pub fn load(&self, host: &dyn Host, name: &str) -> PackResult<Option<Vec<u8>>> {
        let mut bytes = Vec::new();
        for number in 0.. {
            let Some(entry) = host.store_get(&Self::piece(&self.scope, name, number))? else {
                break;
            };
            let last = entry.value.0.len() < PIECE;
            bytes.extend_from_slice(&entry.value.0);
            if last {
                break;
            }
        }
        Ok((hash(&bytes) == name).then_some(bytes))
    }

    /// The results known for these cells, for the runner.
    pub fn traces(&self, keys: &BTreeSet<String>) -> BTreeMap<String, Vec<Value>> {
        self.index
            .cells
            .iter()
            .filter(|(key, _)| keys.contains(*key))
            .map(|(key, kept)| {
                (
                    key.clone(),
                    kept.iter().map(|kept| kept.trace.clone()).collect(),
                )
            })
            .collect()
    }

    pub fn all(&self) -> BTreeMap<String, Vec<Value>> {
        self.traces(&self.index.cells.keys().cloned().collect())
    }

    /// Drops everything about this notebook, because a kept value could not be read again.
    pub fn forget(&mut self, host: &dyn Host) -> PackResult<()> {
        self.index = Index::default();
        host.store_apply(&remove(host, &format!("n/{}/", self.scope))?)?;
        Ok(())
    }

    /// Lays the kept values of these results into a folder.
    pub fn unpack(
        &self,
        host: &dyn Host,
        traces: &BTreeMap<String, Vec<Value>>,
        folder: &Path,
    ) -> PackResult<()> {
        let wanted: BTreeSet<&str> = traces.values().flatten().flat_map(blobs_of).collect();
        for name in wanted {
            if host.cancelled() {
                return Err(PackError::new(ErrorCode::Cancelled, "stopped"));
            }
            if let Some(bytes) = self.load(host, name)? {
                std::fs::write(folder.join(name), bytes)
                    .map_err(|error| PackError::internal(error.to_string()))?;
            }
        }
        Ok(())
    }

    /// Adds the results of a run. `used` names each cell with the result that it now has.
    pub fn save(
        mut self,
        host: &dyn Host,
        now_ms: u64,
        used: &[(String, Value)],
        read: &dyn Fn(&str) -> Option<Vec<u8>>,
    ) -> PackResult<()> {
        let before: BTreeSet<String> = self.index.sizes.keys().cloned().collect();
        let mut fresh: BTreeMap<String, Vec<u8>> = BTreeMap::new();
        for (key, trace) in used {
            let whole = blobs_of(trace).all(|name| {
                if before.contains(name) || fresh.contains_key(name) {
                    return true;
                }
                let found = read(name).filter(|bytes| hash(bytes) == name);
                found.is_some_and(|bytes| {
                    fresh.insert(name.to_owned(), bytes);
                    true
                })
            });
            if !whole {
                continue;
            }
            let kept = self.index.cells.entry(key.clone()).or_default();
            kept.retain(|known| known.trace["reads"] != trace["reads"]);
            kept.insert(
                0,
                Kept {
                    used_ms: now_ms,
                    trace: trace.clone(),
                },
            );
            kept.truncate(KEPT);
        }
        for (name, bytes) in &fresh {
            self.index.sizes.insert(name.clone(), bytes.len() as u64);
        }
        self.shrink(now_ms);
        let kept: BTreeSet<String> = self.index.sizes.keys().cloned().collect();
        let mut work = Vec::new();
        for (name, bytes) in fresh.iter().filter(|(name, _)| kept.contains(*name)) {
            put(host, &self.scope, name, bytes)?;
        }
        for name in before.difference(&kept) {
            work.extend(remove(host, &format!("n/{}/{name}/", self.scope))?);
        }
        let old = host
            .store_get(&format!("h/{}", self.scope))?
            .and_then(|entry| serde_json::from_slice::<Head>(&entry.value.0).ok());
        let index = serde_json::to_vec(&self.index)
            .map_err(|error| PackError::internal(error.to_string()))?;
        let name = hash(&index);
        put(host, &self.scope, &name, &index)?;
        if let Some(old) = old.filter(|old| old.index != name) {
            work.extend(remove(host, &format!("n/{}/{}/", self.scope, old.index))?);
        }
        let head = Head {
            version: VERSION,
            index: name,
            bytes: self.index.sizes.values().sum::<u64>() + index.len() as u64,
            used_ms: now_ms,
        };
        let value =
            serde_json::to_vec(&head).map_err(|error| PackError::internal(error.to_string()))?;
        work.insert(
            0,
            StoreOp::Put {
                key: format!("h/{}", self.scope),
                value: Bytes(value),
                expected: Some(self.version),
            },
        );
        host.store_apply(&work)?;
        make_room(host, &self.scope)
    }

    /// Forgets results that no cell used for a month, and the oldest ones when they fill too much.
    fn shrink(&mut self, now_ms: u64) {
        for kept in self.index.cells.values_mut() {
            kept.retain(|kept| now_ms.saturating_sub(kept.used_ms) < MONTH_MS);
        }
        loop {
            self.index.cells.retain(|_, kept| !kept.is_empty());
            let wanted: BTreeSet<&str> = self
                .index
                .cells
                .values()
                .flatten()
                .flat_map(|kept| blobs_of(&kept.trace))
                .collect();
            let wanted: BTreeSet<String> = wanted.into_iter().map(str::to_owned).collect();
            self.index.sizes.retain(|name, _| wanted.contains(name));
            if self.index.sizes.values().sum::<u64>() <= LARGEST_NOTEBOOK {
                return;
            }
            let oldest = self
                .index
                .cells
                .iter()
                .flat_map(|(key, kept)| {
                    kept.iter()
                        .enumerate()
                        .map(move |(at, kept)| (kept.used_ms, std::cmp::Reverse(at), key))
                })
                .min()
                .map(|(_, at, key)| (at.0, key.clone()));
            let Some((at, key)) = oldest else {
                return;
            };
            if let Some(kept) = self.index.cells.get_mut(&key) {
                kept.remove(at);
            }
        }
    }
}

fn put(host: &dyn Host, scope: &str, name: &str, bytes: &[u8]) -> PackResult<()> {
    let mut pieces: Vec<&[u8]> = bytes.chunks(PIECE).collect();
    if bytes.len().is_multiple_of(PIECE) {
        pieces.push(&[]);
    }
    for (number, piece) in pieces.into_iter().enumerate() {
        host.store_apply(&[StoreOp::Put {
            key: Cache::piece(scope, name, number),
            value: Bytes(piece.to_vec()),
            expected: None,
        }])?;
    }
    Ok(())
}

fn remove(host: &dyn Host, prefix: &str) -> PackResult<Vec<StoreOp>> {
    let mut found = Vec::new();
    let mut after: Option<String> = None;
    loop {
        let entries = host.store_scan(prefix, after.as_deref(), 1)?;
        let Some(entry) = entries.into_iter().next() else {
            return Ok(found);
        };
        found.push(StoreOp::Delete {
            key: entry.key.clone(),
            expected: None,
        });
        after = Some(entry.key);
    }
}

/// Forgets the notebooks that were not used for the longest time when all of them fill too much.
fn make_room(host: &dyn Host, own: &str) -> PackResult<()> {
    let mut heads: Vec<(u64, String, u64)> = host
        .store_scan("h/", None, 10_000)?
        .iter()
        .filter_map(|entry| {
            let head: Head = serde_json::from_slice(&entry.value.0).ok()?;
            Some((head.used_ms, entry.key[2..].to_owned(), head.bytes))
        })
        .collect();
    heads.sort();
    let mut total: u64 = heads.iter().map(|(_, _, bytes)| bytes).sum();
    for (_, scope, bytes) in heads {
        if total <= LARGEST_STORE {
            break;
        }
        if scope == own {
            continue;
        }
        let mut work = remove(host, &format!("n/{scope}/"))?;
        work.push(StoreOp::Delete {
            key: format!("h/{scope}"),
            expected: None,
        });
        host.store_apply(&work)?;
        total = total.saturating_sub(bytes);
    }
    Ok(())
}

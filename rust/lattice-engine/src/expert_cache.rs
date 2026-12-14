use std::collections::{BTreeMap, HashMap, VecDeque};
use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;

use lattice_base::resource::{ConsumerClass, MemoryConsumer, PressureLevel};
use lattice_base::runtime::lock;
use lattice_harness_api::{HarnessError, HarnessResult};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

pub const SIDECAR_ALIGN_BYTES: u64 = 16 * 1024;
const SIDECAR_MAGIC: &[u8; 8] = b"LATEXPV1";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct ExpertKey {
    pub layer: u16,
    pub expert: u16,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub enum ReplacementPolicy {
    LfuDecay {
        half_life_tokens: u32,
        per_layer_floor: u16,
    },
    Learned {
        recency_weight: f32,
        freq_weight: f32,
        per_layer_floor: u16,
    },
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExpertCacheStats {
    pub hits: u64,
    pub misses: u64,
    pub evictions: u64,
    pub prefetches_issued: u64,
    pub prefetches_cancelled: u64,
}

impl ExpertCacheStats {
    pub fn hit_rate(&self) -> f32 {
        let total = self.hits.saturating_add(self.misses);
        if total == 0 {
            0.0
        } else {
            self.hits as f32 / total as f32
        }
    }
}

struct SlotEntry {
    key: ExpertKey,
    freq: f32,
    last_step: u64,
}

pub struct SlabPool {
    slab_bytes: usize,
    capacity: usize,
    slabs: Vec<Vec<u8>>,
    free: Vec<usize>,
}

impl SlabPool {
    pub fn new(budget_bytes: usize, slab_bytes: usize) -> Self {
        let slab_bytes = slab_bytes.max(1);
        let capacity = budget_bytes / slab_bytes;
        let slabs = (0..capacity).map(|_| vec![0u8; slab_bytes]).collect();
        let free = (0..capacity).rev().collect();
        Self {
            slab_bytes,
            capacity,
            slabs,
            free,
        }
    }

    pub fn capacity(&self) -> usize {
        self.capacity
    }

    pub fn slab_bytes(&self) -> usize {
        self.slab_bytes
    }

    pub fn allocate(&mut self) -> Option<usize> {
        self.free.pop()
    }

    pub fn release(&mut self, slot: usize) {
        if slot < self.capacity {
            self.free.push(slot);
        }
    }

    pub fn slot_mut(&mut self, slot: usize) -> Option<&mut [u8]> {
        self.slabs.get_mut(slot).map(Vec::as_mut_slice)
    }

    pub fn slot_ref(&self, slot: usize) -> Option<&[u8]> {
        self.slabs.get(slot).map(Vec::as_slice)
    }
}

struct CacheInner {
    pool: SlabPool,
    index: HashMap<ExpertKey, usize>,
    entries: HashMap<usize, SlotEntry>,
    layer_counts: HashMap<u16, u16>,
    step: u64,
    stats: ExpertCacheStats,
    policy: ReplacementPolicy,
}

pub struct ExpertCache {
    inner: Mutex<CacheInner>,
    resident_bytes: AtomicU64,
}

impl ExpertCache {
    pub fn new(budget_bytes: usize, slab_bytes: usize, policy: ReplacementPolicy) -> Self {
        let pool = SlabPool::new(budget_bytes, slab_bytes);
        let total = (pool.capacity() as u64).saturating_mul(pool.slab_bytes() as u64);
        Self {
            inner: Mutex::new(CacheInner {
                pool,
                index: HashMap::new(),
                entries: HashMap::new(),
                layer_counts: HashMap::new(),
                step: 0,
                stats: ExpertCacheStats::default(),
                policy,
            }),
            resident_bytes: AtomicU64::new(total),
        }
    }

    pub fn get_or_insert_with<F>(&self, key: ExpertKey, loader: F) -> HarnessResult<Vec<u8>>
    where
        F: FnOnce(&mut [u8]) -> HarnessResult<()>,
    {
        let mut guard = lock(&self.inner);
        guard.step = guard.step.saturating_add(1);
        let step = guard.step;

        if let Some(&slot) = guard.index.get(&key) {
            guard.stats.hits = guard.stats.hits.saturating_add(1);
            let decay = decay_factor(guard.policy);
            if let Some(entry) = guard.entries.get_mut(&slot) {
                let dt = step.saturating_sub(entry.last_step) as f32;
                entry.freq = entry.freq * decay.powf(dt) + 1.0;
                entry.last_step = step;
            }
            return guard
                .pool
                .slot_ref(slot)
                .map(|s| s.to_vec())
                .ok_or_else(|| HarnessError::internal("expert slab missing"));
        }

        guard.stats.misses = guard.stats.misses.saturating_add(1);
        let slot = match guard.pool.allocate() {
            Some(s) => s,
            None => {
                let victim = select_victim(&guard)
                    .ok_or_else(|| HarnessError::internal("expert cache has zero capacity"))?;
                evict_slot(&mut guard, victim);
                guard
                    .pool
                    .allocate()
                    .ok_or_else(|| HarnessError::internal("slab unavailable after eviction"))?
            }
        };

        let buf = guard
            .pool
            .slot_mut(slot)
            .ok_or_else(|| HarnessError::internal("slab slot missing"))?;
        loader(buf)?;
        let out = buf.to_vec();

        guard.index.insert(key, slot);
        guard.entries.insert(
            slot,
            SlotEntry {
                key,
                freq: 1.0,
                last_step: step,
            },
        );
        *guard.layer_counts.entry(key.layer).or_insert(0) += 1;
        Ok(out)
    }

    pub fn preload_hot_set<F>(&self, hot: &[ExpertKey], mut loader: F) -> usize
    where
        F: FnMut(ExpertKey, &mut [u8]) -> HarnessResult<()>,
    {
        let cap = lock(&self.inner).pool.capacity();
        let mut loaded = 0usize;
        for &key in hot.iter().take(cap) {
            if self.get_or_insert_with(key, |buf| loader(key, buf)).is_ok() {
                loaded += 1;
            }
        }
        loaded
    }

    pub fn stats(&self) -> ExpertCacheStats {
        lock(&self.inner).stats
    }

    pub fn len(&self) -> usize {
        lock(&self.inner).index.len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

impl MemoryConsumer for ExpertCache {
    fn name(&self) -> &'static str {
        "moe_expert_cache"
    }

    fn class(&self) -> ConsumerClass {
        ConsumerClass::ExpertCache
    }

    fn resident_bytes(&self) -> u64 {
        self.resident_bytes.load(Ordering::Acquire)
    }

    fn reclaimable_bytes(&self) -> u64 {
        let guard = lock(&self.inner);
        (guard.index.len() as u64).saturating_mul(guard.pool.slab_bytes() as u64)
    }

    fn reclaim(&self, target_bytes: u64, _level: PressureLevel) -> u64 {
        let mut guard = lock(&self.inner);
        let slab = guard.pool.slab_bytes() as u64;
        if slab == 0 {
            return 0;
        }
        let mut freed = 0u64;
        while freed < target_bytes {
            let Some(victim) = select_victim(&guard) else {
                break;
            };
            evict_slot(&mut guard, victim);
            freed = freed.saturating_add(slab);
        }
        freed
    }
}

fn decay_factor(policy: ReplacementPolicy) -> f32 {
    match policy {
        ReplacementPolicy::LfuDecay {
            half_life_tokens, ..
        } => 0.5f32.powf(1.0 / half_life_tokens.max(1) as f32),
        ReplacementPolicy::Learned { .. } => 0.995,
    }
}

fn select_victim(inner: &CacheInner) -> Option<usize> {
    let floor = match inner.policy {
        ReplacementPolicy::LfuDecay {
            per_layer_floor, ..
        }
        | ReplacementPolicy::Learned {
            per_layer_floor, ..
        } => per_layer_floor,
    };
    let step = inner.step;
    let decay = decay_factor(inner.policy);
    let score_of = |entry: &SlotEntry| -> f32 {
        let age = step.saturating_sub(entry.last_step) as f32;
        match inner.policy {
            ReplacementPolicy::LfuDecay { .. } => entry.freq * decay.powf(age),
            ReplacementPolicy::Learned {
                recency_weight,
                freq_weight,
                ..
            } => {
                let recency = 1.0 / (1.0 + age);
                recency_weight * recency + freq_weight * (entry.freq * decay.powf(age))
            }
        }
    };
    let above_floor = inner
        .entries
        .iter()
        .filter(|(_, e)| inner.layer_counts.get(&e.key.layer).copied().unwrap_or(0) > floor)
        .min_by(|(_, a), (_, b)| score_of(a).total_cmp(&score_of(b)));
    if let Some((&slot, _)) = above_floor {
        return Some(slot);
    }
    inner
        .entries
        .iter()
        .min_by(|(_, a), (_, b)| score_of(a).total_cmp(&score_of(b)))
        .map(|(&slot, _)| slot)
}

fn evict_slot(inner: &mut CacheInner, slot: usize) {
    if let Some(entry) = inner.entries.remove(&slot) {
        inner.index.remove(&entry.key);
        if let Some(count) = inner.layer_counts.get_mut(&entry.key.layer) {
            *count = count.saturating_sub(1);
        }
        inner.pool.release(slot);
        inner.stats.evictions = inner.stats.evictions.saturating_add(1);
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HotSetLedger {
    pub model_digest: String,
    pub language: String,
    pub layers: u16,
    pub experts: u16,
    pub counts: Vec<u32>,
}

impl HotSetLedger {
    pub fn new(
        model_digest: impl Into<String>,
        language: impl Into<String>,
        layers: u16,
        experts: u16,
    ) -> Self {
        let total = usize::from(layers).saturating_mul(usize::from(experts));
        Self {
            model_digest: model_digest.into(),
            language: language.into(),
            layers,
            experts,
            counts: vec![0u32; total],
        }
    }

    pub fn record(&mut self, key: ExpertKey) {
        if key.layer < self.layers && key.expert < self.experts {
            let idx = usize::from(key.layer) * usize::from(self.experts) + usize::from(key.expert);
            if let Some(cell) = self.counts.get_mut(idx) {
                *cell = cell.saturating_add(1);
            }
        }
    }

    pub fn top_experts(&self, limit: usize) -> Vec<ExpertKey> {
        let mut ranked: Vec<(u32, ExpertKey)> = Vec::new();
        for layer in 0..self.layers {
            for expert in 0..self.experts {
                let idx = usize::from(layer) * usize::from(self.experts) + usize::from(expert);
                let count = self.counts.get(idx).copied().unwrap_or(0);
                if count > 0 {
                    ranked.push((count, ExpertKey { layer, expert }));
                }
            }
        }
        ranked.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
        ranked.into_iter().take(limit).map(|(_, k)| k).collect()
    }

    pub fn save(&self, path: &Path) -> HarnessResult<()> {
        let encoded = serde_json::to_vec(self)
            .map_err(|err| HarnessError::internal(format!("serialize hot set: {err}")))?;
        fs::write(path, encoded)
            .map_err(|err| HarnessError::internal(format!("write hot set: {err}")))
    }

    pub fn load(path: &Path) -> HarnessResult<Self> {
        let raw =
            fs::read(path).map_err(|err| HarnessError::internal(format!("read hot set: {err}")))?;
        serde_json::from_slice(&raw)
            .map_err(|err| HarnessError::invalid(format!("invalid hot set: {err}")))
    }
}

pub struct RouterPrefetcher {
    pending: VecDeque<ExpertKey>,
    max_queue: usize,
    pub issued: u64,
    pub cancelled: u64,
}

impl RouterPrefetcher {
    pub fn new(max_queue: usize) -> Self {
        Self {
            pending: VecDeque::new(),
            max_queue: max_queue.max(1),
            issued: 0,
            cancelled: 0,
        }
    }

    pub fn predict_next_layer(
        &mut self,
        next_layer: u16,
        router_logits: &[f32],
        top_k: usize,
    ) -> Vec<ExpertKey> {
        let mut scored: Vec<(u16, f32)> = router_logits
            .iter()
            .enumerate()
            .filter_map(|(i, &s)| u16::try_from(i).ok().map(|id| (id, s)))
            .collect();
        scored.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        let chosen: Vec<ExpertKey> = scored
            .into_iter()
            .take(top_k)
            .map(|(expert, _)| ExpertKey {
                layer: next_layer,
                expert,
            })
            .collect();
        for &key in &chosen {
            if self.pending.len() >= self.max_queue {
                let _ = self.pending.pop_front();
                self.cancelled = self.cancelled.saturating_add(1);
            }
            self.pending.push_back(key);
            self.issued = self.issued.saturating_add(1);
        }
        chosen
    }

    pub fn cancel_stale_before(&mut self, current_layer: u16) -> usize {
        let before = self.pending.len();
        self.pending.retain(|k| k.layer >= current_layer);
        let dropped = before.saturating_sub(self.pending.len());
        self.cancelled = self.cancelled.saturating_add(dropped as u64);
        dropped
    }

    pub fn next_prefetch(&mut self) -> Option<ExpertKey> {
        self.pending.pop_front()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BundledSidecarIndex {
    pub source_digest: String,
    pub alignment: u64,
    pub entries: BTreeMap<String, (u64, u64)>,
    pub file_sha256: String,
}

pub fn build_bundled_sidecar(
    path: &Path,
    source_digest: impl Into<String>,
    experts: &[(ExpertKey, &[u8])],
) -> HarnessResult<BundledSidecarIndex> {
    let mut file = File::create(path)
        .map_err(|err| HarnessError::internal(format!("create sidecar: {err}")))?;
    let mut hasher = Sha256::new();
    file.write_all(SIDECAR_MAGIC)
        .map_err(|err| HarnessError::internal(format!("write sidecar magic: {err}")))?;
    hasher.update(SIDECAR_MAGIC);
    let mut offset = SIDECAR_MAGIC.len() as u64;
    let mut entries = BTreeMap::new();

    for &(key, data) in experts {
        let aligned = offset.div_ceil(SIDECAR_ALIGN_BYTES) * SIDECAR_ALIGN_BYTES;
        if aligned > offset {
            let pad = vec![0u8; (aligned - offset) as usize];
            file.write_all(&pad)
                .map_err(|err| HarnessError::internal(format!("pad sidecar: {err}")))?;
            hasher.update(&pad);
            offset = aligned;
        }
        file.write_all(data)
            .map_err(|err| HarnessError::internal(format!("write expert bundle: {err}")))?;
        hasher.update(data);
        entries.insert(
            format!("{}:{}", key.layer, key.expert),
            (offset, data.len() as u64),
        );
        offset = offset.saturating_add(data.len() as u64);
    }
    file.flush()
        .map_err(|err| HarnessError::internal(format!("flush sidecar: {err}")))?;
    let digest = hasher.finalize();
    let mut hex = String::with_capacity(64);
    for b in digest {
        use std::fmt::Write as _;
        let _ = write!(&mut hex, "{b:02x}");
    }
    Ok(BundledSidecarIndex {
        source_digest: source_digest.into(),
        alignment: SIDECAR_ALIGN_BYTES,
        entries,
        file_sha256: hex,
    })
}

pub fn read_bundled_expert(
    path: &Path,
    index: &BundledSidecarIndex,
    key: ExpertKey,
    dest: &mut [u8],
) -> HarnessResult<usize> {
    let lookup = format!("{}:{}", key.layer, key.expert);
    let &(offset, len) = index
        .entries
        .get(&lookup)
        .ok_or_else(|| HarnessError::not_found(format!("bundled expert {lookup} missing")))?;
    let len_usize = usize::try_from(len)
        .map_err(|_| HarnessError::invalid("bundled expert length overflow"))?;
    if dest.len() < len_usize {
        return Err(HarnessError::invalid(
            "destination slab smaller than bundled expert",
        ));
    }
    let mut file =
        File::open(path).map_err(|err| HarnessError::internal(format!("open sidecar: {err}")))?;
    file.seek(SeekFrom::Start(offset))
        .map_err(|err| HarnessError::internal(format!("seek sidecar: {err}")))?;
    file.read_exact(&mut dest[..len_usize])
        .map_err(|err| HarnessError::internal(format!("read bundled expert: {err}")))?;
    Ok(len_usize)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slab_expert_cache_evicts_cold_entries_respects_floor_and_reclaims() {
        let cache = ExpertCache::new(
            3 * 64,
            64,
            ReplacementPolicy::LfuDecay {
                half_life_tokens: 64,
                per_layer_floor: 1,
            },
        );
        let k0 = ExpertKey {
            layer: 0,
            expert: 0,
        };
        let k1 = ExpertKey {
            layer: 0,
            expert: 1,
        };
        let k2 = ExpertKey {
            layer: 1,
            expert: 0,
        };
        let k3 = ExpertKey {
            layer: 0,
            expert: 2,
        };

        let _ = cache
            .get_or_insert_with(k0, |b| {
                b.fill(1);
                Ok(())
            })
            .expect("k0");
        let _ = cache.get_or_insert_with(k0, |_| Ok(())).expect("k0 hit");
        let _ = cache
            .get_or_insert_with(k1, |b| {
                b.fill(2);
                Ok(())
            })
            .expect("k1");
        let _ = cache
            .get_or_insert_with(k2, |b| {
                b.fill(3);
                Ok(())
            })
            .expect("k2");
        let _ = cache
            .get_or_insert_with(k3, |b| {
                b.fill(4);
                Ok(())
            })
            .expect("k3");

        let stats = cache.stats();
        assert_eq!(stats.hits, 1);
        assert_eq!(stats.misses, 4);
        assert_eq!(stats.evictions, 1);

        let freed = cache.reclaim(128, PressureLevel::L2Warning);
        assert_eq!(freed, 128);
        assert_eq!(cache.len(), 1);
    }

    #[test]
    fn hot_set_prefetcher_and_16k_aligned_sidecar_work_end_to_end() {
        let mut ledger = HotSetLedger::new("sha-moe", "ko", 4, 8);
        let hot = ExpertKey {
            layer: 1,
            expert: 3,
        };
        ledger.record(hot);
        ledger.record(hot);
        ledger.record(ExpertKey {
            layer: 0,
            expert: 1,
        });
        assert_eq!(ledger.top_experts(1), vec![hot]);

        let mut prefetcher = RouterPrefetcher::new(4);
        let predicted = prefetcher.predict_next_layer(2, &[0.1, 2.5, 0.2, 4.0], 2);
        assert_eq!(
            predicted,
            vec![
                ExpertKey {
                    layer: 2,
                    expert: 3
                },
                ExpertKey {
                    layer: 2,
                    expert: 1
                }
            ]
        );
        assert_eq!(prefetcher.cancel_stale_before(3), 2);
        assert!(prefetcher.next_prefetch().is_none());

        let dir = tempfile::tempdir().expect("dir");
        let sidecar_path = dir.path().join("experts.sidecar");
        let payload = vec![0xABu8; 256];
        let idx = build_bundled_sidecar(&sidecar_path, "sha-moe", &[(hot, payload.as_slice())])
            .expect("build");
        let &(off, len) = idx.entries.get("1:3").expect("entry");
        assert_eq!(off % SIDECAR_ALIGN_BYTES, 0);
        assert_eq!(len, 256);
        let mut buf = vec![0u8; 256];
        assert_eq!(
            read_bundled_expert(&sidecar_path, &idx, hot, &mut buf).expect("read"),
            256
        );
        assert_eq!(buf, payload);
    }
}

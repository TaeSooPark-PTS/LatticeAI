use std::borrow::Cow;
use std::cmp::Ordering;
use std::collections::{BinaryHeap, HashMap, HashSet};
use std::path::Path;
use std::sync::Arc;

use super::arena::{LayerAdjacency, VectorPrecision};
use super::links::{layer_cap, NeighborLinks};
use super::rows::{precision_from_env, VectorStore};
use super::simd::normalize;
use super::snapshot::SnapshotError;
use super::snapshot_v2::write_v2_file;
use super::visited::VisitedSlots;

pub const MAX_NEIGHBORS: usize = 24;
pub const MAX_NEIGHBORS_LAYER0: usize = 48;
pub const EF_CONSTRUCTION: usize = 64;
pub const MAX_LEVEL: usize = 12;
const TOMBSTONE_REBUILD_RATIO: f64 = 0.20;

#[derive(Clone, Copy, PartialEq)]
pub(super) struct ScoredSlot {
    pub(super) score: f32,
    pub(super) slot: usize,
}

impl Eq for ScoredSlot {}

impl Ord for ScoredSlot {
    fn cmp(&self, other: &Self) -> Ordering {
        self.score
            .partial_cmp(&other.score)
            .unwrap_or(Ordering::Equal)
            .then_with(|| other.slot.cmp(&self.slot))
    }
}

impl PartialOrd for ScoredSlot {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

#[derive(Clone, PartialEq, Eq)]
struct MinScored(ScoredSlot);

impl Ord for MinScored {
    fn cmp(&self, other: &Self) -> Ordering {
        other.0.cmp(&self.0)
    }
}

impl PartialOrd for MinScored {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

pub(super) struct NodeMeta {
    pub(super) item_id: Arc<str>,
    pub(super) text_hash: Box<str>,
    pub(super) level: u8,
    pub(super) deleted: bool,
}

pub struct NativeHnswGraph {
    pub(super) dim: usize,
    pub(super) meta: Vec<NodeMeta>,
    pub(super) vectors: VectorStore,
    pub(super) links: NeighborLinks,
    pub(super) by_id: HashMap<Arc<str>, usize>,
    pub(super) deleted_slots: usize,
    pub(super) entry: Option<usize>,
    pub(super) max_level: usize,
}

pub fn level_for(item_id: &str, slot: usize) -> usize {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in item_id.as_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    let mut z = hash ^ (slot as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15);
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^= z >> 31;
    let uniform = ((z >> 11) as f64 + 1.0) / (1u64 << 53) as f64;
    let m_l = 1.0 / (MAX_NEIGHBORS as f64).ln();
    ((-uniform.ln() * m_l).floor() as usize).min(MAX_LEVEL)
}

impl NativeHnswGraph {
    pub fn new(dim: usize) -> Self {
        Self::with_precision(dim, precision_from_env())
    }

    pub fn with_precision(dim: usize, precision: VectorPrecision) -> Self {
        Self::with_capacity_and_precision(dim, 0, precision)
    }

    pub(super) fn with_capacity(dim: usize, slots: usize) -> Self {
        Self::with_capacity_and_precision(dim, slots, precision_from_env())
    }

    pub(super) fn with_capacity_and_precision(
        dim: usize,
        slots: usize,
        precision: VectorPrecision,
    ) -> Self {
        Self {
            dim,
            meta: Vec::with_capacity(slots),
            vectors: VectorStore::new(dim, precision),
            links: NeighborLinks::with_capacity(slots),
            by_id: HashMap::with_capacity(slots),
            deleted_slots: 0,
            entry: None,
            max_level: 0,
        }
    }

    pub fn precision(&self) -> VectorPrecision {
        self.vectors.precision()
    }

    pub fn save_v2_snapshot(&self, path: &Path) -> Result<u64, SnapshotError> {
        let slot_count = self.meta.len();
        let mut rows: Vec<Vec<f32>> = Vec::with_capacity(slot_count);
        for slot in 0..slot_count {
            rows.push(self.vector_cow(slot).into_owned());
        }
        let layer_count = if slot_count == 0 {
            0
        } else {
            self.max_level + 1
        };
        let mut layers = Vec::with_capacity(layer_count);
        for layer in 0..layer_count {
            let mut nested: Vec<Vec<usize>> = Vec::with_capacity(slot_count);
            for slot in 0..slot_count {
                if self.links.has_layer(slot, layer) {
                    nested.push(
                        self.links
                            .get(slot, layer)
                            .iter()
                            .map(|&n| n as usize)
                            .collect(),
                    );
                } else {
                    nested.push(Vec::new());
                }
            }
            layers.push(LayerAdjacency::from_nested(&nested));
        }
        write_v2_file(path, self.dim, &rows, self.precision(), &layers)
    }

    pub fn dim(&self) -> usize {
        self.dim
    }

    pub fn active_len(&self) -> usize {
        self.by_id.len()
    }

    pub fn slot_count(&self) -> usize {
        self.meta.len()
    }

    pub fn max_level(&self) -> usize {
        self.max_level
    }

    pub fn layer_population(&self) -> Vec<usize> {
        let mut counts = vec![0usize; self.max_level + 1];
        for node in self.meta.iter().filter(|node| !node.deleted) {
            for count in counts.iter_mut().take(usize::from(node.level) + 1) {
                *count += 1;
            }
        }
        counts
    }

    pub fn heap_bytes(&self) -> usize {
        let strings: usize = self
            .meta
            .iter()
            .map(|node| {
                node.item_id.len() + 2 * std::mem::size_of::<usize>() + node.text_hash.len()
            })
            .sum();
        self.meta.capacity() * std::mem::size_of::<NodeMeta>()
            + self.vectors.heap_bytes()
            + self.links.heap_bytes()
            + self.by_id.capacity()
                * (std::mem::size_of::<(Arc<str>, usize)>() + std::mem::size_of::<u64>())
            + strings
    }

    pub(super) fn vector_cow(&self, slot: usize) -> Cow<'_, [f32]> {
        self.vectors.row_cow(slot)
    }

    pub(super) fn level_count(&self, slot: usize) -> usize {
        self.meta
            .get(slot)
            .map_or(0, |node| usize::from(node.level) + 1)
    }

    pub(super) fn neighbors(&self, slot: usize, layer: usize) -> &[u32] {
        self.links.get(slot, layer)
    }

    pub(super) fn push_restored(
        &mut self,
        item_id: String,
        text_hash: String,
        deleted: bool,
        level: usize,
    ) -> usize {
        let slot = self.meta.len();
        let item_id: Arc<str> = Arc::from(item_id);
        if deleted {
            self.deleted_slots += 1;
        } else {
            self.by_id.insert(Arc::clone(&item_id), slot);
        }
        self.meta.push(NodeMeta {
            item_id,
            text_hash: text_hash.into_boxed_str(),
            level: level as u8,
            deleted,
        });
        self.links.add_node(level);
        slot
    }

    pub(super) fn restore_links(&mut self, slot: usize, layer: usize, neighbors: &[u32]) -> bool {
        self.links.set(slot, layer, neighbors)
    }

    pub(super) fn restore_vector(&mut self, values: &[f32]) {
        self.vectors.push_row(values);
    }

    pub(super) fn restore_entry(&mut self, entry: Option<usize>, max_level: usize) {
        self.entry = entry;
        self.max_level = max_level;
    }

    fn score(&self, query: &[f32], slot: usize) -> ScoredSlot {
        ScoredSlot {
            score: self.vectors.dot_query(slot, query),
            slot,
        }
    }

    fn search_layer(
        &self,
        query: &[f32],
        entries: &[ScoredSlot],
        ef: usize,
        layer: usize,
        include_deleted: bool,
    ) -> Vec<ScoredSlot> {
        let ef = ef.max(1);
        let mut visited = VisitedSlots::with_slots(self.meta.len());
        let mut candidates = BinaryHeap::new();
        let mut results: BinaryHeap<MinScored> = BinaryHeap::new();
        for entry in entries {
            if !visited.insert(entry.slot) {
                continue;
            }
            candidates.push(*entry);
            if include_deleted || !self.meta[entry.slot].deleted {
                results.push(MinScored(*entry));
                if results.len() > ef {
                    results.pop();
                }
            }
        }
        while let Some(current) = candidates.pop() {
            if results.len() >= ef && results.peek().is_some_and(|w| current.score < w.0.score) {
                break;
            }
            for &neighbor in self.links.get(current.slot, layer) {
                let neighbor = neighbor as usize;
                if !visited.insert(neighbor) {
                    continue;
                }
                let scored = self.score(query, neighbor);
                if results.len() < ef || results.peek().is_some_and(|w| scored.score > w.0.score) {
                    candidates.push(scored);
                    if include_deleted || !self.meta[neighbor].deleted {
                        results.push(MinScored(scored));
                        if results.len() > ef {
                            results.pop();
                        }
                    }
                }
            }
        }
        let mut out: Vec<ScoredSlot> = results.into_iter().map(|m| m.0).collect();
        out.sort_by(|a, b| b.cmp(a));
        out
    }

    fn descend(&self, query: &[f32], down_to: usize) -> Option<ScoredSlot> {
        let entry = self.entry?;
        let mut current = self.score(query, entry);
        let mut layer = self.max_level;
        while layer > down_to {
            if let Some(best) = self.search_layer(query, &[current], 1, layer, true).first() {
                current = *best;
            }
            layer -= 1;
        }
        Some(current)
    }

    fn link(&mut self, slot: usize, layer: usize, new_slot: u32) {
        if !self.links.has_layer(slot, layer) {
            return;
        }
        if self.links.get(slot, layer).contains(&new_slot) || self.links.push(slot, layer, new_slot)
        {
            return;
        }
        let current = self.links.get(slot, layer);
        let cap = layer_cap(layer);
        let anchor = self.vector_cow(slot);
        let mut rescored: Vec<ScoredSlot> = current
            .iter()
            .chain(std::iter::once(&new_slot))
            .map(|&other| other as usize)
            .filter(|&other| !self.meta[other].deleted)
            .map(|other| ScoredSlot {
                score: self.vectors.dot_query(other, anchor.as_ref()),
                slot: other,
            })
            .collect();
        rescored.sort_by(|a, b| b.cmp(a));
        rescored.truncate(cap);
        let kept: Vec<u32> = rescored.into_iter().map(|s| s.slot as u32).collect();
        self.links.set(slot, layer, &kept);
    }

    pub fn upsert(&mut self, item_id: String, text_hash: String, raw_vec: &[f32]) {
        if raw_vec.len() != self.dim {
            return;
        }
        let new_slot = self.meta.len();
        let Ok(new_id) = u32::try_from(new_slot) else {
            return;
        };
        if new_id == u32::MAX {
            return;
        }
        let unit_vec = normalize(raw_vec);
        if let Some(&existing) = self.by_id.get(item_id.as_str()) {
            if *self.meta[existing].text_hash == *text_hash
                && self.vector_cow(existing).as_ref() == unit_vec.as_slice()
            {
                return;
            }
            self.meta[existing].deleted = true;
            self.deleted_slots += 1;
            self.by_id.remove(item_id.as_str());
        }
        let level = level_for(&item_id, new_slot);
        let mut layers: Vec<Vec<u32>> = vec![Vec::new(); level + 1];
        let mut entries: Vec<ScoredSlot> = self
            .descend(&unit_vec, level)
            .map(|entry| vec![entry])
            .unwrap_or_default();
        if !entries.is_empty() {
            for layer in (0..=level.min(self.max_level)).rev() {
                let found = self.search_layer(&unit_vec, &entries, EF_CONSTRUCTION, layer, true);
                layers[layer] = found
                    .iter()
                    .filter(|s| !self.meta[s.slot].deleted)
                    .take(MAX_NEIGHBORS)
                    .map(|s| s.slot as u32)
                    .collect();
                if !found.is_empty() {
                    entries = found;
                }
            }
        }
        let item_id: Arc<str> = Arc::from(item_id);
        self.meta.push(NodeMeta {
            item_id: Arc::clone(&item_id),
            text_hash: text_hash.into_boxed_str(),
            level: level as u8,
            deleted: false,
        });
        self.vectors.push_row(&unit_vec);
        self.links.add_node(level);
        for (layer, neighbors) in layers.iter().enumerate() {
            self.links.set(new_slot, layer, neighbors);
        }
        self.by_id.insert(item_id, new_slot);
        for (layer, neighbors) in layers.iter().enumerate() {
            for &neighbor in neighbors {
                self.link(neighbor as usize, layer, new_id);
            }
        }
        if self.entry.is_none() || level > self.max_level {
            self.entry = Some(new_slot);
            self.max_level = level;
        }
    }

    /// Whether the graph holds this item with exactly this text.
    pub fn holds(&self, item_id: &str, text_hash: &str) -> bool {
        self.by_id
            .get(item_id)
            .is_some_and(|&slot| *self.meta[slot].text_hash == *text_hash)
    }

    pub fn remove_missing(&mut self, present_ids: &HashSet<String>) -> bool {
        let stale_ids: Vec<Arc<str>> = self
            .by_id
            .keys()
            .filter(|id| !present_ids.contains(&***id))
            .cloned()
            .collect();
        for id in stale_ids {
            if let Some(slot) = self.by_id.remove(&id) {
                if !self.meta[slot].deleted {
                    self.meta[slot].deleted = true;
                    self.deleted_slots += 1;
                }
            }
        }
        self.wants_rebuild()
    }

    pub fn wants_rebuild(&self) -> bool {
        let total = self.meta.len();
        total > 0 && (self.deleted_slots as f64 / total as f64) > TOMBSTONE_REBUILD_RATIO
    }

    pub fn compacted(&self) -> Self {
        let live = self.meta.len() - self.deleted_slots.min(self.meta.len());
        let mut rebuilt =
            NativeHnswGraph::with_capacity_and_precision(self.dim, live, self.precision());
        for (slot, node) in self
            .meta
            .iter()
            .enumerate()
            .filter(|(_, node)| !node.deleted)
        {
            let vec_row = self.vector_cow(slot);
            rebuilt.upsert(
                node.item_id.to_string(),
                node.text_hash.to_string(),
                vec_row.as_ref(),
            );
        }
        rebuilt
    }

    pub fn query_scored(&self, raw_query: &[f64], k: usize) -> Vec<(String, f32)> {
        if raw_query.len() != self.dim || self.by_id.is_empty() || k == 0 {
            return Vec::new();
        }
        let q32: Vec<f32> = raw_query.iter().map(|v| *v as f32).collect();
        let unit_q = normalize(&q32);
        let Some(entry) = self.descend(&unit_q, 0) else {
            return Vec::new();
        };
        let ef = k.saturating_mul(4).max(128);
        self.search_layer(&unit_q, &[entry], ef, 0, false)
            .into_iter()
            .take(k)
            .map(|hit| (self.meta[hit.slot].item_id.to_string(), hit.score))
            .collect()
    }

    pub fn query(&self, raw_query: &[f64], k: usize) -> Vec<String> {
        self.query_scored(raw_query, k)
            .into_iter()
            .map(|(id, _)| id)
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn levels_follow_the_geometric_skip_list_distribution() {
        let levels: Vec<usize> = (0..20_000)
            .map(|i| level_for(&format!("node-{i}"), i))
            .collect();
        let upper = levels.iter().filter(|level| **level >= 1).count() as f64 / 20_000.0;
        assert!((upper - 1.0 / 24.0).abs() < 0.01, "upper share {upper}");
        assert!(levels.iter().all(|level| *level <= MAX_LEVEL));
        assert_eq!(level_for("same", 3), level_for("same", 3));
    }

    #[test]
    fn incremental_upsert_and_tombstone_delete() {
        let mut g = NativeHnswGraph::new(4);
        g.upsert("a".into(), "h1".into(), &[1.0, 0.0, 0.0, 0.0]);
        g.upsert("b".into(), "h2".into(), &[0.0, 1.0, 0.0, 0.0]);
        g.upsert("c".into(), "h3".into(), &[0.9, 0.1, 0.0, 0.0]);
        let hits = g.query(&[1.0, 0.0, 0.0, 0.0], 2);
        assert_eq!(hits[0], "a");
        assert!(hits.contains(&"c".to_string()));
        let present: HashSet<String> = ["b".to_string(), "c".to_string()].into_iter().collect();
        g.remove_missing(&present);
        let hits2 = g.query(&[1.0, 0.0, 0.0, 0.0], 2);
        assert!(!hits2.contains(&"a".to_string()));
        assert_eq!(hits2[0], "c");
        assert_eq!(g.compacted().slot_count(), 2);
    }

    #[test]
    fn wrong_dimension_and_empty_queries_return_nothing() {
        let mut g = NativeHnswGraph::new(2);
        g.upsert("bad".into(), "h".into(), &[1.0, 0.0, 0.0]);
        assert_eq!(g.active_len(), 0);
        assert!(g.query(&[1.0, 0.0], 3).is_empty());
        g.upsert("ok".into(), "h".into(), &[1.0, 0.0]);
        assert!(g.query(&[1.0], 3).is_empty());
        assert!(g.query(&[1.0, 0.0], 0).is_empty());
        assert_eq!(g.layer_population()[0], 1);
        assert!(g.heap_bytes() >= 2 * 4);
    }

    #[test]
    fn neighbor_lists_stay_within_layer_capacity_under_dense_inserts() {
        let mut g = NativeHnswGraph::new(3);
        for i in 0..400 {
            let t = i as f32 * 0.01;
            g.upsert(
                format!("n{i}"),
                "h".into(),
                &[1.0, t.sin() * 0.01, t.cos() * 0.01],
            );
        }
        for slot in 0..g.slot_count() {
            assert!(g.neighbors(slot, 0).len() <= MAX_NEIGHBORS_LAYER0);
            for layer in 1..g.level_count(slot) {
                assert!(g.neighbors(slot, layer).len() <= MAX_NEIGHBORS);
            }
        }
        assert_eq!(g.vector_cow(g.slot_count() - 1).len(), 3);
        assert!(g.vector_cow(g.slot_count()).is_empty());
        assert_eq!(g.query(&[1.0, 0.0, 0.01], 400).len(), 400);
    }

    #[test]
    fn quantized_f16_and_i8_graphs_cut_vector_ram_and_export_v2_snapshots() {
        let dim = 64;
        let mut g_f32 = NativeHnswGraph::with_precision(dim, VectorPrecision::F32);
        let mut g_f16 = NativeHnswGraph::with_precision(dim, VectorPrecision::F16);
        let mut g_i8 = NativeHnswGraph::with_precision(dim, VectorPrecision::I8);
        for i in 0..200 {
            let row: Vec<f32> = (0..dim)
                .map(|d| ((i * 17 + d * 31) as f32 * 0.013).sin())
                .collect();
            g_f32.upsert(format!("n-{i}"), "h".into(), &row);
            g_f16.upsert(format!("n-{i}"), "h".into(), &row);
            g_i8.upsert(format!("n-{i}"), "h".into(), &row);
        }
        assert!(g_f16.heap_bytes() < g_f32.heap_bytes());
        assert!(g_i8.heap_bytes() < g_f16.heap_bytes());

        let mut q = vec![0.0f64; dim];
        for (d, val) in q.iter_mut().enumerate() {
            *val = ((7 * 17 + d * 31) as f64 * 0.013).sin();
        }
        let top_f32 = g_f32.query(&q, 10);
        let top_f16 = g_f16.query(&q, 10);
        let top_i8 = g_i8.query(&q, 10);
        assert_eq!(top_f32[0], "n-7");
        assert_eq!(top_f16[0], "n-7");
        assert_eq!(top_i8[0], "n-7");

        let dir = tempfile::tempdir().expect("tempdir");
        let v2_path = dir.path().join("live_f16.hnsw2");
        let bytes = g_f16.save_v2_snapshot(&v2_path).expect("save v2");
        assert!(bytes > 4096);
        let loaded = super::super::snapshot_v2::read_v2_file(&v2_path).expect("read v2");
        assert_eq!(loaded.header.node_count, 200);
        assert_eq!(loaded.header.precision, VectorPrecision::F16);
    }
}

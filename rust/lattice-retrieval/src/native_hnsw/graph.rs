use std::cmp::Ordering;
use std::collections::{BinaryHeap, HashMap, HashSet};

use super::simd::{dot, normalize};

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

pub(super) struct GraphNode {
    pub(super) item_id: String,
    pub(super) text_hash: String,
    pub(super) unit_vec: Vec<f32>,
    pub(super) layers: Vec<Vec<usize>>,
    pub(super) deleted: bool,
}

pub struct NativeHnswGraph {
    pub(super) dim: usize,
    pub(super) nodes: Vec<GraphNode>,
    pub(super) by_id: HashMap<String, usize>,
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

fn layer_cap(layer: usize) -> usize {
    if layer == 0 {
        MAX_NEIGHBORS_LAYER0
    } else {
        MAX_NEIGHBORS
    }
}

impl NativeHnswGraph {
    pub fn new(dim: usize) -> Self {
        Self {
            dim,
            nodes: Vec::new(),
            by_id: HashMap::new(),
            deleted_slots: 0,
            entry: None,
            max_level: 0,
        }
    }

    pub fn dim(&self) -> usize {
        self.dim
    }

    pub fn active_len(&self) -> usize {
        self.by_id.len()
    }

    pub fn slot_count(&self) -> usize {
        self.nodes.len()
    }

    pub fn max_level(&self) -> usize {
        self.max_level
    }

    pub fn layer_population(&self) -> Vec<usize> {
        let mut counts = vec![0usize; self.max_level + 1];
        for node in self.nodes.iter().filter(|node| !node.deleted) {
            for count in counts.iter_mut().take(node.layers.len()) {
                *count += 1;
            }
        }
        counts
    }

    fn score(&self, query: &[f32], slot: usize) -> ScoredSlot {
        ScoredSlot {
            score: dot(query, &self.nodes[slot].unit_vec),
            slot,
        }
    }

    fn neighbors_at(&self, slot: usize, layer: usize) -> &[usize] {
        self.nodes[slot]
            .layers
            .get(layer)
            .map(Vec::as_slice)
            .unwrap_or(&[])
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
        let mut visited: HashSet<usize> = HashSet::with_capacity(ef * 8);
        let mut candidates = BinaryHeap::new();
        let mut results: BinaryHeap<MinScored> = BinaryHeap::new();
        for entry in entries {
            if !visited.insert(entry.slot) {
                continue;
            }
            candidates.push(*entry);
            if include_deleted || !self.nodes[entry.slot].deleted {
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
            for &neighbor in self.neighbors_at(current.slot, layer) {
                if !visited.insert(neighbor) {
                    continue;
                }
                let scored = self.score(query, neighbor);
                if results.len() < ef || results.peek().is_some_and(|w| scored.score > w.0.score) {
                    candidates.push(scored);
                    if include_deleted || !self.nodes[neighbor].deleted {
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

    fn prune(&mut self, slot: usize, layer: usize) {
        let cap = layer_cap(layer);
        if self.nodes[slot].layers[layer].len() <= cap {
            return;
        }
        let anchor = self.nodes[slot].unit_vec.clone();
        let mut rescored: Vec<ScoredSlot> = self.nodes[slot].layers[layer]
            .iter()
            .filter(|&&other| !self.nodes[other].deleted)
            .map(|&other| self.score(&anchor, other))
            .collect();
        rescored.sort_by(|a, b| b.cmp(a));
        rescored.truncate(cap);
        self.nodes[slot].layers[layer] = rescored.into_iter().map(|s| s.slot).collect();
    }

    pub fn upsert(&mut self, item_id: String, text_hash: String, raw_vec: &[f32]) {
        if raw_vec.len() != self.dim {
            return;
        }
        let unit_vec = normalize(raw_vec);
        if let Some(&existing) = self.by_id.get(&item_id) {
            if self.nodes[existing].text_hash == text_hash
                && self.nodes[existing].unit_vec == unit_vec
            {
                return;
            }
            self.nodes[existing].deleted = true;
            self.deleted_slots += 1;
            self.by_id.remove(&item_id);
        }
        let new_slot = self.nodes.len();
        let level = level_for(&item_id, new_slot);
        let mut layers: Vec<Vec<usize>> = vec![Vec::new(); level + 1];
        let mut entries: Vec<ScoredSlot> = self
            .descend(&unit_vec, level)
            .map(|entry| vec![entry])
            .unwrap_or_default();
        if !entries.is_empty() {
            for layer in (0..=level.min(self.max_level)).rev() {
                let found = self.search_layer(&unit_vec, &entries, EF_CONSTRUCTION, layer, true);
                layers[layer] = found
                    .iter()
                    .filter(|s| !self.nodes[s.slot].deleted)
                    .take(MAX_NEIGHBORS)
                    .map(|s| s.slot)
                    .collect();
                if !found.is_empty() {
                    entries = found;
                }
            }
        }
        let linked: Vec<(usize, Vec<usize>)> = layers.iter().cloned().enumerate().collect();
        self.nodes.push(GraphNode {
            item_id: item_id.clone(),
            text_hash,
            unit_vec,
            layers,
            deleted: false,
        });
        self.by_id.insert(item_id, new_slot);
        for (layer, neighbors) in linked {
            for neighbor in neighbors {
                if !self.nodes[neighbor].layers[layer].contains(&new_slot) {
                    self.nodes[neighbor].layers[layer].push(new_slot);
                    self.prune(neighbor, layer);
                }
            }
        }
        if self.entry.is_none() || level > self.max_level {
            self.entry = Some(new_slot);
            self.max_level = level;
        }
    }

    pub fn remove_missing(&mut self, present_ids: &HashSet<String>) -> bool {
        let stale_ids: Vec<String> = self
            .by_id
            .keys()
            .filter(|id| !present_ids.contains(*id))
            .cloned()
            .collect();
        for id in stale_ids {
            if let Some(slot) = self.by_id.remove(&id) {
                if !self.nodes[slot].deleted {
                    self.nodes[slot].deleted = true;
                    self.deleted_slots += 1;
                }
            }
        }
        self.wants_rebuild()
    }

    pub fn wants_rebuild(&self) -> bool {
        let total = self.nodes.len();
        total >= 16 && (self.deleted_slots as f64 / total as f64) > TOMBSTONE_REBUILD_RATIO
    }

    pub fn compacted(&self) -> Self {
        let mut rebuilt = NativeHnswGraph::new(self.dim);
        for node in self.nodes.iter().filter(|node| !node.deleted) {
            rebuilt.upsert(node.item_id.clone(), node.text_hash.clone(), &node.unit_vec);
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
            .map(|hit| (self.nodes[hit.slot].item_id.clone(), hit.score))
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
    }
}

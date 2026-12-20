use std::collections::{BTreeMap, VecDeque};
use std::sync::{Arc, Mutex};

use serde::Serialize;
use sha2::{Digest, Sha256};

use crate::service::Scope;

pub mod scene;
pub const LAYOUT_VERSION: u32 = 1;

pub fn compute_snapshot_id(
    layout_version: u32,
    graph_revision: &str,
    scope_key: &str,
    limit: i64,
    dim: &str,
) -> String {
    let mut digest = Sha256::new();
    digest.update(layout_version.to_le_bytes());
    digest.update(limit.to_le_bytes());
    for key in [graph_revision, scope_key, dim] {
        digest.update((key.len() as u64).to_le_bytes());
        digest.update(key.as_bytes());
    }
    lattice_base::runtime::hex_lower(&digest.finalize())
}

mod layout2d;
pub mod layout3d;

use layout2d::layout;
pub use layout3d::{
    layout_3d, CommunityGroup, CommunityHull3D, Layout3dCache, Position3, SpatialLayout,
    HULL_PALETTE,
};

pub const MAX_NODES: i64 = 500;
pub const MAX_EDGES: usize = 1500;

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize)]
pub struct Position {
    pub x: f64,
    pub y: f64,
}

impl Position {
    fn offset(self, other: Self) -> Self {
        Self {
            x: self.x - other.x,
            y: self.y - other.y,
        }
    }

    fn add_scaled(&mut self, vector: Self, scale: f64) {
        self.x += vector.x * scale;
        self.y += vector.y * scale;
    }

    fn norm(self) -> f64 {
        (self.x * self.x + self.y * self.y).sqrt()
    }
}

type Positions = Arc<BTreeMap<String, Position>>;

struct Entry {
    scope: Scope,
    limit: i64,
    digest: [u8; 32],
    positions: Positions,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum LayoutDim {
    #[default]
    Flat,
    Spatial,
}

impl LayoutDim {
    pub fn from_query(raw: Option<&str>) -> Self {
        match raw.map(|value| value.trim().to_ascii_lowercase()) {
            Some(value) if value == "3d" => LayoutDim::Spatial,
            _ => LayoutDim::Flat,
        }
    }
}

#[derive(Default)]
pub struct LayoutCache {
    flat: Mutex<VecDeque<Entry>>,
    spatial: Layout3dCache,
}

impl LayoutCache {
    pub fn positions(
        &self,
        scope: &Scope,
        limit: i64,
        mut nodes: Vec<&str>,
        edges: Vec<(&str, &str)>,
    ) -> Positions {
        nodes.truncate(MAX_NODES as usize);
        nodes.sort_unstable();
        nodes.dedup();
        let mut links: Vec<_> = edges
            .into_iter()
            .take(MAX_EDGES)
            .filter_map(|(source, target)| {
                let source = nodes.binary_search(&source).ok()?;
                let target = nodes.binary_search(&target).ok()?;
                (source != target).then_some((source.min(target), source.max(target)))
            })
            .collect();
        links.sort_unstable();
        let mut digest = Sha256::new();
        for id in &nodes {
            digest.update((id.len() as u64).to_le_bytes());
            digest.update(id.as_bytes());
        }
        digest.update((nodes.len() as u64).to_le_bytes());
        for (source, target) in &links {
            digest.update((*source as u64).to_le_bytes());
            digest.update((*target as u64).to_le_bytes());
        }
        let digest = digest.finalize().into();
        if let Some(hit) = self.lookup(scope, limit, &digest) {
            return hit;
        }
        let computed = layout(nodes.len(), &links, &digest);
        let positions: Positions =
            Arc::new(nodes.into_iter().map(str::to_owned).zip(computed).collect());
        let mut cache = self.flat.lock().unwrap_or_else(|error| error.into_inner());
        if let Some(index) = cache.iter().position(|entry| {
            entry.scope == *scope && entry.limit == limit && entry.digest == digest
        }) {
            if let Some(hit) = cache.remove(index) {
                let positions = hit.positions.clone();
                cache.push_back(hit);
                return positions;
            }
        }
        if cache.len() == 16 {
            cache.pop_front();
        }
        cache.push_back(Entry {
            scope: scope.clone(),
            limit,
            digest,
            positions: positions.clone(),
        });
        positions
    }

    pub fn spatial(&self) -> &Layout3dCache {
        &self.spatial
    }

    fn lookup(&self, scope: &Scope, limit: i64, digest: &[u8; 32]) -> Option<Positions> {
        let mut cache = self.flat.lock().unwrap_or_else(|error| error.into_inner());
        let index = cache.iter().position(|entry| {
            entry.scope == *scope && entry.limit == limit && entry.digest == *digest
        })?;
        let hit = cache.remove(index)?;
        let positions = hit.positions.clone();
        cache.push_back(hit);
        Some(positions)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layout_is_finite_deterministic_and_cached_for_only_the_same_scope_and_shape() {
        let nodes: Vec<String> = (0..500).map(|index| format!("node-{index:03}")).collect();
        let ids: Vec<_> = nodes.iter().map(String::as_str).collect();
        let edges: Vec<_> = (0..1500)
            .map(|index| (ids[index % 500], ids[(index * 7 + 1) % 500]))
            .collect();
        let cache = LayoutCache::default();
        let scope = Scope::for_workspace("a");
        let first = cache.positions(&scope, 500, ids.clone(), edges.clone());
        let mut reordered = ids.clone();
        reordered.reverse();
        let hit = cache.positions(&scope, 500, reordered.clone(), edges.clone());
        assert!(Arc::ptr_eq(&first, &hit));
        let independent = LayoutCache::default().positions(&scope, 500, reordered, edges.clone());
        assert_eq!(first, independent);
        let other = cache.positions(&Scope::for_workspace("b"), 500, ids.clone(), edges.clone());
        assert!(!Arc::ptr_eq(&first, &other));
        let different = cache.positions(&scope, 499, ids.clone(), edges.clone());
        assert!(!Arc::ptr_eq(&first, &different));
        let mut changed = edges;
        changed.pop();
        assert_ne!(first, cache.positions(&scope, 500, ids, changed));
        assert_eq!(first.len(), 500);
        assert!(first
            .values()
            .all(|point| point.x.is_finite() && point.y.is_finite()));
        for index in 0..20 {
            cache.positions(
                &Scope::for_workspace(format!("w{index}")),
                2,
                vec!["one", "two"],
                vec![("one", "two")],
            );
        }
        assert_eq!(cache.flat.lock().unwrap().len(), 16);
    }

    #[test]
    fn dim_parses_only_an_explicit_3d_request_as_spatial() {
        assert_eq!(LayoutDim::from_query(Some(" 3D ")), LayoutDim::Spatial);
        assert_eq!(LayoutDim::from_query(Some("2d")), LayoutDim::Flat);
        assert_eq!(LayoutDim::from_query(None), LayoutDim::Flat);
    }
}

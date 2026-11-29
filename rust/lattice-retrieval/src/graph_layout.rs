use std::collections::{BTreeMap, VecDeque};
use std::sync::{Arc, Mutex};

use serde::Serialize;
use sha2::{Digest, Sha256};

use crate::service::Scope;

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

#[derive(Default)]
pub struct LayoutCache(Mutex<VecDeque<Entry>>);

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
        let mut cache = self.0.lock().unwrap_or_else(|error| error.into_inner());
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

    fn lookup(&self, scope: &Scope, limit: i64, digest: &[u8; 32]) -> Option<Positions> {
        let mut cache = self.0.lock().unwrap_or_else(|error| error.into_inner());
        let index = cache.iter().position(|entry| {
            entry.scope == *scope && entry.limit == limit && entry.digest == *digest
        })?;
        let hit = cache.remove(index)?;
        let positions = hit.positions.clone();
        cache.push_back(hit);
        Some(positions)
    }
}

fn layout(count: usize, edges: &[(usize, usize)], digest: &[u8; 32]) -> Vec<Position> {
    let mut seed = u64::from_le_bytes(digest[..8].try_into().expect("eight-byte seed"));
    let mut random = || {
        seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
        (seed >> 32) as f64 / u32::MAX as f64 - 0.5
    };
    let radius = 65.0 * (count as f64).sqrt();
    let mut positions: Vec<_> = (0..count)
        .map(|_| Position {
            x: radius * random(),
            y: radius * random(),
        })
        .collect();
    let mut forces = vec![Position::default(); count];
    for iteration in 0..40 {
        let tree = (count > 300).then(|| Quad::build(&positions, (0..count).collect(), 0));
        for (index, point) in positions.iter().enumerate() {
            let force = &mut forces[index];
            *force = Position::default();
            if let Some(tree) = &tree {
                tree.repel(index, &positions, force);
            } else {
                for (other, position) in positions.iter().enumerate() {
                    if other != index {
                        repel(*point, *position, 1.0, force);
                    }
                }
            }
            force.add_scaled(*point, -0.15);
        }
        for &(source, target) in edges {
            let delta = positions[target].offset(positions[source]);
            let strength = delta.norm() / 65.0;
            forces[source].add_scaled(delta, strength);
            forces[target].add_scaled(delta, -strength);
        }
        let temperature = radius * (40 - iteration) as f64 / 240.0;
        for (point, force) in positions.iter_mut().zip(&forces) {
            point.add_scaled(*force, (temperature / force.norm().max(1.0)).min(1.0));
        }
    }
    positions
}

fn repel(point: Position, center: Position, mass: f64, force: &mut Position) {
    let delta = point.offset(center);
    let distance_squared = delta.x * delta.x + delta.y * delta.y;
    force.add_scaled(delta, 65.0 * 65.0 * mass / distance_squared.max(1.0));
}

struct Quad {
    min: Position,
    max: Position,
    center: Position,
    mass: usize,
    members: Vec<usize>,
    children: Vec<Quad>,
}

impl Quad {
    fn build(points: &[Position], members: Vec<usize>, depth: usize) -> Self {
        let mut min = points[members[0]];
        let mut max = min;
        let mut center = Position::default();
        let mass = members.len();
        for &index in &members {
            let point = points[index];
            min.x = min.x.min(point.x);
            min.y = min.y.min(point.y);
            max.x = max.x.max(point.x);
            max.y = max.y.max(point.y);
            center.add_scaled(point, 1.0 / mass as f64);
        }
        let mut quad = Self {
            min,
            max,
            center,
            mass,
            members,
            children: Vec::new(),
        };
        if mass > 4 && depth < 16 {
            let split_x = (min.x + max.x) / 2.0;
            let split_y = (min.y + max.y) / 2.0;
            let mut quadrants: [Vec<usize>; 4] = Default::default();
            for index in quad.members.drain(..) {
                let point = points[index];
                let bucket = usize::from(point.x > split_x) + 2 * usize::from(point.y > split_y);
                quadrants[bucket].push(index);
            }
            quad.children = quadrants
                .into_iter()
                .filter(|bucket| !bucket.is_empty())
                .map(|bucket| Self::build(points, bucket, depth + 1))
                .collect();
        }
        quad
    }

    fn repel(&self, index: usize, points: &[Position], force: &mut Position) {
        let point = points[index];
        let outside = point.x < self.min.x
            || point.x > self.max.x
            || point.y < self.min.y
            || point.y > self.max.y;
        let width = (self.max.x - self.min.x).max(self.max.y - self.min.y);
        if outside && width < 0.7 * point.offset(self.center).norm() {
            repel(point, self.center, self.mass as f64, force);
        } else {
            for &member in &self.members {
                if member != index {
                    repel(point, points[member], 1.0, force);
                }
            }
            for child in &self.children {
                child.repel(index, points, force);
            }
        }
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
        assert_eq!(cache.0.lock().unwrap().len(), 16);
    }
}

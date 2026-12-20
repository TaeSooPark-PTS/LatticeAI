use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

use serde::Serialize;
use sha2::{Digest, Sha256};

use crate::service::Scope;

pub const HULL_PALETTE: usize = 12;
const CACHE_CAPACITY: usize = 16;
const RELAX_ITERATIONS: usize = 12;
const GOLDEN_ANGLE: f64 = 2.399_963_229_728_653;

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, serde::Deserialize)]
pub struct Position3 {
    pub x: f64,
    pub y: f64,
    pub z: f64,
}

impl Position3 {
    fn plus(self, other: Self, scale: f64) -> Self {
        Self {
            x: self.x + other.x * scale,
            y: self.y + other.y * scale,
            z: self.z + other.z * scale,
        }
    }

    fn minus(self, other: Self) -> Self {
        self.plus(other, -1.0)
    }

    fn norm(self) -> f64 {
        (self.x * self.x + self.y * self.y + self.z * self.z).sqrt()
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CommunityGroup {
    pub id: String,
    pub label: String,
    pub members: Vec<usize>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct CommunityHull3D {
    pub community_index: u32,
    pub community_id: String,
    pub label: String,
    pub center: Position3,
    pub radius: f64,
    pub color_index: usize,
    pub member_count: usize,
    pub hemisphere: &'static str,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct SpatialLayout {
    pub positions: Vec<Position3>,
    pub community_of: Vec<Option<usize>>,
    pub hulls: Vec<CommunityHull3D>,
}

fn sphere_direction(index: usize, count: usize) -> Position3 {
    let count = count.max(1) as f64;
    let y = 1.0 - 2.0 * (index as f64 + 0.5) / count;
    let ring = (1.0 - y * y).max(0.0).sqrt();
    let theta = GOLDEN_ANGLE * index as f64;
    Position3 {
        x: theta.cos() * ring,
        y,
        z: theta.sin() * ring,
    }
}

fn lobe_radius(size: usize) -> f64 {
    14.0 + 10.0 * (size.max(1) as f64).cbrt()
}

pub fn layout_3d(
    count: usize,
    edges: &[(usize, usize)],
    groups: &[CommunityGroup],
) -> SpatialLayout {
    let mut order: Vec<usize> = (0..groups.len()).collect();
    order.sort_by(|a, b| {
        groups[*b]
            .members
            .len()
            .cmp(&groups[*a].members.len())
            .then_with(|| groups[*a].id.cmp(&groups[*b].id))
    });
    let mut degree = vec![0usize; count];
    for &(a, b) in edges {
        if a < count && b < count {
            degree[a] += 1;
            degree[b] += 1;
        }
    }
    let brain = 60.0 + 40.0 * (count.max(1) as f64).cbrt();
    let mut sides: [Vec<usize>; 2] = [Vec::new(), Vec::new()];
    let mut weight = [0usize; 2];
    for &group in &order {
        let side = usize::from(weight[1] < weight[0]);
        weight[side] += groups[group].members.len();
        sides[side].push(group);
    }
    let mut centers = vec![Position3::default(); groups.len()];
    let mut hemisphere = vec!["left"; groups.len()];
    for (side, members) in sides.iter().enumerate() {
        let sign = if side == 0 { -1.0 } else { 1.0 };
        for (slot, &group) in members.iter().enumerate() {
            let direction = sphere_direction(slot, members.len());
            centers[group] = Position3 {
                x: sign * brain * (0.25 + 0.75 * direction.x.abs()),
                y: brain * 0.8 * direction.y,
                z: brain * 0.9 * direction.z,
            };
            hemisphere[group] = if side == 0 { "left" } else { "right" };
        }
    }
    let mut positions = vec![Position3::default(); count];
    let mut community_of: Vec<Option<usize>> = vec![None; count];
    for (group_index, group) in groups.iter().enumerate() {
        let mut members: Vec<usize> = group
            .members
            .iter()
            .copied()
            .filter(|m| *m < count)
            .collect();
        members.sort_by(|a, b| degree[*b].cmp(&degree[*a]).then_with(|| a.cmp(b)));
        let radius = lobe_radius(members.len());
        for (rank, &member) in members.iter().enumerate() {
            let fill = ((rank as f64 + 0.5) / members.len() as f64).cbrt();
            let direction = sphere_direction(rank, members.len());
            positions[member] = centers[group_index].plus(direction, radius * fill);
            community_of[member] = Some(group_index);
        }
    }
    let unplaced: Vec<usize> = (0..count).filter(|n| community_of[*n].is_none()).collect();
    for (rank, &node) in unplaced.iter().enumerate() {
        positions[node] =
            Position3::default().plus(sphere_direction(rank, unplaced.len()), brain * 1.15);
    }
    relax(&mut positions, edges, &community_of, &centers, groups);
    let mut indices = vec![0; groups.len()];
    for (rank, &group) in order.iter().enumerate() {
        indices[group] = rank;
    }
    for index in community_of.iter_mut().flatten() {
        *index = indices[*index];
    }
    let hulls = order
        .iter()
        .enumerate()
        .map(|(rank, &group)| hull(&groups[group], &positions, rank, hemisphere[group]))
        .collect();
    SpatialLayout {
        positions,
        community_of,
        hulls,
    }
}

fn relax(
    positions: &mut [Position3],
    edges: &[(usize, usize)],
    community_of: &[Option<usize>],
    centers: &[Position3],
    groups: &[CommunityGroup],
) {
    let count = positions.len();
    for _ in 0..RELAX_ITERATIONS {
        for &(a, b) in edges {
            if a >= count || b >= count || a == b {
                continue;
            }
            let (Some(ga), Some(gb)) = (community_of[a], community_of[b]) else {
                continue;
            };
            if ga != gb {
                continue;
            }
            let delta = positions[b].minus(positions[a]);
            positions[a] = positions[a].plus(delta, 0.05);
            positions[b] = positions[b].plus(delta, -0.05);
        }
        for node in 0..count {
            if let Some(group) = community_of[node] {
                let limit = lobe_radius(groups[group].members.len());
                let offset = positions[node].minus(centers[group]);
                let distance = offset.norm();
                if distance > limit {
                    positions[node] = centers[group].plus(offset, limit / distance);
                }
            }
        }
    }
}

fn hull(
    group: &CommunityGroup,
    positions: &[Position3],
    rank: usize,
    side: &'static str,
) -> CommunityHull3D {
    let members: Vec<Position3> = group
        .members
        .iter()
        .filter_map(|m| positions.get(*m).copied())
        .collect();
    let scale = 1.0 / members.len().max(1) as f64;
    let center = members
        .iter()
        .fold(Position3::default(), |acc, point| acc.plus(*point, scale));
    let radius = members
        .iter()
        .map(|point| point.minus(center).norm())
        .fold(0.0, f64::max)
        + 4.0;
    CommunityHull3D {
        community_index: rank as u32,
        community_id: group.id.clone(),
        label: group.label.clone(),
        center,
        radius,
        color_index: rank % HULL_PALETTE,
        member_count: members.len(),
        hemisphere: side,
    }
}

struct Entry {
    scope: Scope,
    limit: i64,
    digest: [u8; 32],
    layout: Arc<SpatialLayout>,
}

#[derive(Default)]
pub struct Layout3dCache(Mutex<VecDeque<Entry>>);

impl Layout3dCache {
    pub fn layout(
        &self,
        scope: &Scope,
        limit: i64,
        count: usize,
        edges: &[(usize, usize)],
        groups: &[CommunityGroup],
    ) -> Arc<SpatialLayout> {
        let mut digest = Sha256::new();
        digest.update((count as u64).to_le_bytes());
        for (a, b) in edges {
            digest.update((*a as u64).to_le_bytes());
            digest.update((*b as u64).to_le_bytes());
        }
        for group in groups {
            digest.update(group.id.as_bytes());
            digest.update([0u8]);
            digest.update(group.label.as_bytes());
            digest.update([0u8]);
            for member in &group.members {
                digest.update((*member as u64).to_le_bytes());
            }
        }
        let digest: [u8; 32] = digest.finalize().into();
        let mut cache = self.0.lock().unwrap_or_else(|error| error.into_inner());
        if let Some(index) = cache.iter().position(|entry| {
            entry.scope == *scope && entry.limit == limit && entry.digest == digest
        }) {
            if let Some(hit) = cache.remove(index) {
                let layout = hit.layout.clone();
                cache.push_back(hit);
                return layout;
            }
        }
        let layout = Arc::new(layout_3d(count, edges, groups));
        if cache.len() == CACHE_CAPACITY {
            cache.pop_front();
        }
        cache.push_back(Entry {
            scope: scope.clone(),
            limit,
            digest,
            layout: layout.clone(),
        });
        layout
    }

    pub fn len(&self) -> usize {
        self.0
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn groups() -> Vec<CommunityGroup> {
        (0..6)
            .map(|g| CommunityGroup {
                id: format!("c{g}"),
                label: format!("lobe {g}"),
                members: (g * 10..g * 10 + 10).collect(),
            })
            .collect()
    }

    #[test]
    fn lobes_stay_inside_their_hulls_and_split_across_hemispheres() {
        let edges: Vec<(usize, usize)> = (0..60).map(|i| (i, (i + 1) % 60)).collect();
        let layout = layout_3d(62, &edges, &groups());
        assert_eq!(layout.hulls.len(), 6);
        assert_eq!(layout.community_of[61], None);
        for hull in &layout.hulls {
            let group: usize = hull.community_id[1..].parse().unwrap();
            for point in &layout.positions[group * 10..group * 10 + 10] {
                assert!(point.minus(hull.center).norm() <= hull.radius);
            }
        }
        let left = layout
            .hulls
            .iter()
            .filter(|h| h.hemisphere == "left")
            .count();
        assert_eq!(left, 3);
        assert!(layout
            .positions
            .iter()
            .all(|p| p.x.is_finite() && p.y.is_finite() && p.z.is_finite()));
        assert_eq!(layout, layout_3d(62, &edges, &groups()));
    }

    #[test]
    fn spatial_indices_follow_sorted_hulls() {
        let groups = vec![
            CommunityGroup {
                id: "small".into(),
                label: "small".into(),
                members: vec![0],
            },
            CommunityGroup {
                id: "large".into(),
                label: "large".into(),
                members: vec![1, 2],
            },
        ];
        let result = layout_3d(3, &[], &groups);
        assert_eq!(result.hulls[0].community_id, "large");
        for group in &groups {
            for &member in &group.members {
                let i = result.community_of[member].unwrap();
                assert_eq!(result.hulls[i].community_id, group.id);
                assert_eq!(result.hulls[i].community_index, i as u32);
            }
        }
    }

    #[test]
    fn cache_reuses_identical_shapes_only() {
        let cache = Layout3dCache::default();
        assert!(cache.is_empty());
        let scope = Scope::for_workspace("a");
        let first = cache.layout(&scope, 10, 60, &[(0, 1)], &groups());
        let again = cache.layout(&scope, 10, 60, &[(0, 1)], &groups());
        assert!(Arc::ptr_eq(&first, &again));
        let other = cache.layout(&scope, 10, 60, &[(0, 2)], &groups());
        assert!(!Arc::ptr_eq(&first, &other));
        for i in 0..20 {
            cache.layout(&Scope::for_workspace(format!("w{i}")), 1, 1, &[], &[]);
        }
        assert_eq!(cache.len(), CACHE_CAPACITY);
    }
}

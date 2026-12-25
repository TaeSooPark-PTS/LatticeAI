//! Brings communities up to date after a change without partitioning the whole graph again.
//!
//! Only the communities at the ends of changed edges are partitioned again. What that costs in
//! quality adds up in a [`Drift`]. Once it is too large, [`recompute_drifted`] partitions the whole
//! graph, which the host does while nobody needs the machine.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use lattice_base::store::CoreError;
use rusqlite::Connection;

use super::leiden::{hierarchy_above, leiden_within, LEVEL_RESOLUTIONS};
use super::{
    cache, compute, load_input, remember, summarize, CacheKey, CommunityInput, CommunityResult,
};
use crate::graph_layout::Position3;

const MOVED_SHARE: f64 = 0.05;
const MODULARITY_LOSS: f64 = 0.02;

/// How far a result has moved away from the last partition of the whole graph.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Drift {
    pub updates: usize,
    /// Nodes that are new or changed their community, added up over all updates.
    pub moved: usize,
    pub modularity_at_start: f64,
}

impl CommunityResult {
    /// Whether the whole graph should be partitioned again.
    pub fn has_drifted(&self) -> bool {
        self.drift.updates > 0
            && (self.drift.moved as f64 > MOVED_SHARE * self.input.nodes.len() as f64
                || self.drift.modularity_at_start - self.modularity_at(0) >= MODULARITY_LOSS)
    }
}

fn edges_by_id(input: &CommunityInput) -> HashMap<(&str, &str), f64> {
    input
        .edges
        .iter()
        .map(|&(a, b, weight)| {
            let (a, b) = (input.nodes[a].id.as_str(), input.nodes[b].id.as_str());
            ((a.min(b), a.max(b)), weight)
        })
        .collect()
}

/// Nodes at the ends of edges that came, went or weigh differently now.
fn ends_of_changes<'a>(before: &'a CommunityInput, after: &'a CommunityInput) -> HashSet<&'a str> {
    let (old, new) = (edges_by_id(before), edges_by_id(after));
    let differs = |here: &HashMap<(&'a str, &'a str), f64>,
                   there: &HashMap<(&'a str, &'a str), f64>| {
        here.iter()
            .filter(|(pair, weight)| there.get(*pair) != Some(*weight))
            .flat_map(|((a, b), _)| [*a, *b])
            .collect::<Vec<_>>()
    };
    differs(&old, &new)
        .into_iter()
        .chain(differs(&new, &old))
        .collect()
}

/// How many nodes are new or not where most of their community was before.
fn moved(known: &[Option<usize>], before: &[usize], after: &[usize]) -> usize {
    let mut shared: HashMap<(usize, usize), usize> = HashMap::new();
    let pairs = before.iter().copied().zip(after.iter().copied());
    for (pair, _) in pairs.zip(known).filter(|(_, at)| at.is_some()) {
        *shared.entry(pair).or_default() += 1;
    }
    let mut shared: Vec<((usize, usize), usize)> = shared.into_iter().collect();
    shared.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
    let (mut old, mut new) = (HashSet::new(), HashSet::new());
    let mut stayed = 0;
    for ((from, to), count) in shared {
        if !old.contains(&from) && !new.contains(&to) {
            old.insert(from);
            new.insert(to);
            stayed += count;
        }
    }
    after.len() - stayed
}

/// Keeps the place of every known node and puts a new one amid its neighbours.
fn placed(
    base: &CommunityResult,
    input: &CommunityInput,
    known: &[Option<usize>],
) -> Vec<Position3> {
    let old = |node: usize| known[node].map(|at| base.positions[at]);
    let mut near: Vec<Vec<Position3>> = vec![Vec::new(); input.nodes.len()];
    for &(a, b, _) in &input.edges {
        for (node, other) in [(a, b), (b, a)] {
            if known[node].is_none() {
                near[node].extend(old(other));
            }
        }
    }
    near.iter()
        .enumerate()
        .map(|(node, near)| {
            old(node).unwrap_or_else(|| {
                let share = 1.0 / near.len().max(1) as f64;
                near.iter().fold(Position3::default(), |sum, at| Position3 {
                    x: sum.x + at.x * share,
                    y: sum.y + at.y * share,
                    z: sum.z + at.z * share,
                })
            })
        })
        .collect()
}

/// The terms of the communities none of whose members reads differently now.
fn unchanged_terms<'a>(
    base: &'a CommunityResult,
    input: &CommunityInput,
    known: &[Option<usize>],
) -> HashMap<&'a str, &'a [String]> {
    let same: HashSet<&str> = known
        .iter()
        .enumerate()
        .filter_map(|(node, at)| at.map(|at| (&input.nodes[node], &base.input.nodes[at])))
        .filter(|(new, old)| new.title == old.title && new.summary == old.summary)
        .map(|(_, old)| old.id.as_str())
        .collect();
    base.summaries
        .iter()
        .filter(|group| group.member_ids.iter().all(|id| same.contains(id.as_str())))
        .map(|group| (group.community_id.as_str(), group.top_terms.as_slice()))
        .collect()
}

/// Brings `base` forward to `input`.
pub fn update(
    base: &CommunityResult,
    input: CommunityInput,
    computed_at: String,
) -> CommunityResult {
    let Some(finest) = base.levels.first() else {
        return compute(input, computed_at);
    };
    let places: HashMap<&str, usize> = base
        .input
        .nodes
        .iter()
        .enumerate()
        .map(|(at, node)| (node.id.as_str(), at))
        .collect();
    let known: Vec<Option<usize>> = input
        .nodes
        .iter()
        .map(|node| places.get(node.id.as_str()).copied())
        .collect();
    let mut touched: HashSet<usize> = ends_of_changes(&base.input, &input)
        .into_iter()
        .filter_map(|id| places.get(id))
        .map(|&at| finest.assignment[at])
        .collect();
    let mut next = finest.community_count;
    let previous: Vec<usize> = known
        .iter()
        .map(|at| {
            at.map_or_else(
                || {
                    next += 1;
                    touched.insert(next - 1);
                    next - 1
                },
                |at| finest.assignment[at],
            )
        })
        .collect();
    let graph = input.graph();
    let labels = leiden_within(&graph, &previous, &touched, LEVEL_RESOLUTIONS[0]);
    let drift = Drift {
        updates: base.drift.updates + 1,
        moved: base.drift.moved + moved(&known, &previous, &labels),
        modularity_at_start: base.drift.modularity_at_start,
    };
    let positions = placed(base, &input, &known);
    let levels = hierarchy_above(&graph, labels);
    let summaries = summarize(
        &input,
        &graph,
        &levels,
        &positions,
        &unchanged_terms(base, &input, &known),
    );
    CommunityResult {
        digest: input.digest(),
        input,
        levels,
        summaries,
        computed_at,
        positions,
        drift,
    }
}

/// Partitions the whole graph again for one result of this store that has drifted, if any.
///
/// Returns the new result. Call again until there is none.
pub fn recompute_drifted(
    conn: &Connection,
    computed_at: impl FnOnce() -> String,
) -> Result<Option<Arc<CommunityResult>>, CoreError> {
    let path = conn.path().unwrap_or_default().to_string();
    let drifted: Option<CacheKey> = cache()
        .lock()
        .unwrap_or_else(|held| held.into_inner())
        .iter()
        .rev()
        .find(|((store, _, _), result)| *store == path && result.has_drifted())
        .map(|(key, _)| key.clone());
    let Some((path, viewer, digest)) = drifted else {
        return Ok(None);
    };
    let workspace = {
        let mut held = cache().lock().unwrap_or_else(|held| held.into_inner());
        let old = (path.clone(), viewer.clone(), digest);
        let Some(at) = held.iter().position(|(key, _)| *key == old) else {
            return Ok(None);
        };
        let Some((_, result)) = held.remove(at) else {
            return Ok(None);
        };
        result.input.workspace_id.clone()
    };
    let reader = (!viewer.is_empty()).then_some(viewer.as_str());
    let input = load_input(conn, &workspace, reader)?;
    let key = (path, viewer.clone(), input.digest());
    let result = Arc::new(compute(input, computed_at()));
    remember(key, Arc::clone(&result));
    Ok(Some(result))
}

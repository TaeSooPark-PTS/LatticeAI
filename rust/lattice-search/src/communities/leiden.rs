use std::collections::{HashSet, VecDeque};

const EPSILON: f64 = 1e-12;
const MAX_PASSES: usize = 32;
pub const LEVEL_RESOLUTIONS: [f64; 3] = [1.0, 0.5, 0.25];

#[derive(Debug, Clone)]
pub struct WeightedGraph {
    adjacency: Vec<Vec<(usize, f64)>>,
    degree: Vec<f64>,
    total: f64,
}

impl WeightedGraph {
    pub fn from_edges(node_count: usize, edges: &[(usize, usize, f64)]) -> Self {
        let mut halves: Vec<Vec<(usize, f64)>> = vec![Vec::new(); node_count];
        for &(a, b, weight) in edges {
            if a >= node_count || b >= node_count || !(weight.is_finite() && weight > 0.0) {
                continue;
            }
            if a == b {
                halves[a].push((a, 2.0 * weight));
            } else {
                halves[a].push((b, weight));
                halves[b].push((a, weight));
            }
        }
        let halves = merged(halves);
        let degree: Vec<f64> = halves
            .iter()
            .map(|list| list.iter().map(|entry| entry.1).sum())
            .collect();
        let total = degree.iter().sum();
        Self {
            adjacency: halves,
            degree,
            total,
        }
    }

    pub fn node_count(&self) -> usize {
        self.adjacency.len()
    }

    pub fn total_weight(&self) -> f64 {
        self.total
    }

    pub fn neighbors(&self, node: usize) -> &[(usize, f64)] {
        &self.adjacency[node]
    }

    pub fn degree(&self, node: usize) -> f64 {
        self.degree[node]
    }

    fn aggregate(&self, membership: &[usize], groups: usize) -> Self {
        let mut halves: Vec<Vec<(usize, f64)>> = vec![Vec::new(); groups];
        let mut degree = vec![0.0; groups];
        for (node, list) in self.adjacency.iter().enumerate() {
            let from = membership[node];
            degree[from] += self.degree[node];
            for &(target, weight) in list {
                halves[from].push((membership[target], weight));
            }
        }
        Self {
            adjacency: merged(halves),
            degree,
            total: self.total,
        }
    }

    /// The part of the graph between `nodes`. Their degrees still count the edges that leave it,
    /// so the best partition of the part is best within the whole.
    fn part(&self, nodes: &[usize]) -> Self {
        let mut place = vec![usize::MAX; self.node_count()];
        for (index, &node) in nodes.iter().enumerate() {
            place[node] = index;
        }
        Self {
            adjacency: nodes
                .iter()
                .map(|&node| {
                    self.adjacency[node]
                        .iter()
                        .filter(|(target, _)| place[*target] != usize::MAX)
                        .map(|&(target, weight)| (place[target], weight))
                        .collect()
                })
                .collect(),
            degree: nodes.iter().map(|&node| self.degree[node]).collect(),
            total: self.total,
        }
    }
}

/// Sorts the neighbours of every node and adds up edges between the same two.
fn merged(mut halves: Vec<Vec<(usize, f64)>>) -> Vec<Vec<(usize, f64)>> {
    for list in &mut halves {
        list.sort_by_key(|entry| entry.0);
        let mut merged: Vec<(usize, f64)> = Vec::with_capacity(list.len());
        for &(target, weight) in list.iter() {
            match merged.last_mut() {
                Some(last) if last.0 == target => last.1 += weight,
                _ => merged.push((target, weight)),
            }
        }
        *list = merged;
    }
    halves
}

pub fn compact(labels: &[usize]) -> (Vec<usize>, usize) {
    let mut remap = vec![usize::MAX; labels.iter().copied().max().map_or(0, |m| m + 1)];
    let mut next = 0usize;
    let compacted = labels
        .iter()
        .map(|&label| {
            if remap[label] == usize::MAX {
                remap[label] = next;
                next += 1;
            }
            remap[label]
        })
        .collect();
    (compacted, next)
}

pub fn modularity(graph: &WeightedGraph, partition: &[usize], resolution: f64) -> f64 {
    if graph.total <= EPSILON {
        return 0.0;
    }
    let groups = partition.iter().copied().max().map_or(0, |m| m + 1);
    let mut internal = vec![0.0; groups];
    let mut totals = vec![0.0; groups];
    for node in 0..graph.node_count() {
        let community = partition[node];
        totals[community] += graph.degree[node];
        for &(target, weight) in &graph.adjacency[node] {
            if partition[target] == community {
                internal[community] += weight;
            }
        }
    }
    internal
        .iter()
        .zip(&totals)
        .map(|(inside, total)| inside / graph.total - resolution * (total / graph.total).powi(2))
        .sum()
}

struct Scratch {
    weight: Vec<f64>,
    touched: Vec<usize>,
}

impl Scratch {
    fn new(size: usize) -> Self {
        Self {
            weight: vec![0.0; size],
            touched: Vec::new(),
        }
    }

    fn collect(
        &mut self,
        graph: &WeightedGraph,
        node: usize,
        labels: &[usize],
        filter: impl Fn(usize) -> bool,
    ) {
        for &label in &self.touched {
            self.weight[label] = 0.0;
        }
        self.touched.clear();
        for &(target, weight) in graph.neighbors(node) {
            if target == node || !filter(target) {
                continue;
            }
            let label = labels[target];
            if self.weight[label] == 0.0 {
                self.touched.push(label);
            }
            self.weight[label] += weight;
        }
        self.touched.sort_unstable();
    }
}

/// Moves nodes to the neighbouring community that gains most, until none gains. Only the nodes in
/// `movable` move, or all of them.
fn local_moving(
    graph: &WeightedGraph,
    partition: &mut [usize],
    resolution: f64,
    movable: Option<&[bool]>,
) {
    let may_move = |node: usize| movable.is_none_or(|movable| movable[node]);
    let n = graph.node_count();
    let mut totals = vec![0.0; n];
    let mut sizes = vec![0usize; n];
    for node in 0..n {
        totals[partition[node]] += graph.degree[node];
        sizes[partition[node]] += 1;
    }
    let mut empty: Vec<usize> = (0..n).rev().filter(|label| sizes[*label] == 0).collect();
    let mut queue: VecDeque<usize> = (0..n).filter(|node| may_move(*node)).collect();
    let mut queued: Vec<bool> = (0..n).map(may_move).collect();
    let mut scratch = Scratch::new(n);
    let m2 = graph.total;
    while let Some(node) = queue.pop_front() {
        queued[node] = false;
        let current = partition[node];
        let k = graph.degree[node];
        scratch.collect(graph, node, partition, |_| true);
        totals[current] -= k;
        sizes[current] -= 1;
        let gain = |label: usize, weight: f64| weight - resolution * k * totals[label] / m2;
        let mut best = current;
        let mut best_gain = gain(current, scratch.weight[current]);
        for &label in &scratch.touched {
            let candidate = gain(label, scratch.weight[label]);
            if candidate > best_gain + EPSILON {
                best = label;
                best_gain = candidate;
            }
        }
        if best_gain < -EPSILON && sizes[current] > 0 {
            if let Some(&fresh) = empty.last() {
                best = fresh;
            }
        }
        if sizes[current] == 0 && best != current {
            empty.push(current);
        }
        if empty.last() == Some(&best) {
            empty.pop();
        }
        totals[best] += k;
        sizes[best] += 1;
        if best != current {
            partition[node] = best;
            for &(target, _) in graph.neighbors(node) {
                if partition[target] != best && !queued[target] && may_move(target) {
                    queued[target] = true;
                    queue.push_back(target);
                }
            }
        }
    }
}

fn refine(graph: &WeightedGraph, partition: &[usize], resolution: f64) -> Vec<usize> {
    let n = graph.node_count();
    let m2 = graph.total;
    let mut refined: Vec<usize> = (0..n).collect();
    let mut refined_total: Vec<f64> = graph.degree.clone();
    let mut refined_size = vec![1usize; n];
    let groups = partition.iter().copied().max().map_or(0, |m| m + 1);
    let mut members: Vec<Vec<usize>> = vec![Vec::new(); groups];
    let mut community_total = vec![0.0; groups];
    for node in 0..n {
        members[partition[node]].push(node);
        community_total[partition[node]] += graph.degree[node];
    }
    let mut outward = vec![0.0; n];
    for node in 0..n {
        outward[node] = graph
            .neighbors(node)
            .iter()
            .filter(|(target, _)| *target != node && partition[*target] == partition[node])
            .map(|entry| entry.1)
            .sum();
    }
    let mut boundary: Vec<f64> = outward.clone();
    let mut scratch = Scratch::new(n);
    for (community, nodes) in members.iter().enumerate() {
        let total = community_total[community];
        for &node in nodes {
            if refined_size[refined[node]] != 1 {
                continue;
            }
            let k = graph.degree[node];
            if outward[node] + EPSILON < resolution * k * (total - k) / m2 {
                continue;
            }
            scratch.collect(graph, node, &refined, |target| {
                partition[target] == community
            });
            let own = refined[node];
            refined_total[own] -= k;
            let mut best = own;
            let mut best_gain = 0.0;
            for &label in &scratch.touched {
                if label == own {
                    continue;
                }
                let connected = boundary[label] + EPSILON
                    >= resolution * refined_total[label] * (total - refined_total[label]) / m2;
                if !connected {
                    continue;
                }
                let candidate = scratch.weight[label] - resolution * k * refined_total[label] / m2;
                if candidate > best_gain + EPSILON {
                    best = label;
                    best_gain = candidate;
                }
            }
            refined_total[best] += k;
            if best != own {
                refined[node] = best;
                refined_size[own] -= 1;
                refined_size[best] += 1;
                boundary[best] += outward[node] - 2.0 * scratch.weight[best];
            }
        }
    }
    refined
}

pub fn leiden(graph: &WeightedGraph, resolution: f64) -> Vec<usize> {
    let n = graph.node_count();
    if n == 0 {
        return Vec::new();
    }
    if graph.total <= EPSILON {
        return (0..n).collect();
    }
    let mut working = graph.clone();
    let mut membership: Vec<usize> = (0..n).collect();
    let mut partition: Vec<usize> = (0..n).collect();
    for _ in 0..MAX_PASSES {
        local_moving(&working, &mut partition, resolution, None);
        let (compacted, groups) = compact(&partition);
        partition = compacted;
        if groups == working.node_count() {
            break;
        }
        let (refined, refined_groups) = compact(&refine(&working, &partition, resolution));
        if refined_groups == working.node_count() {
            break;
        }
        let mut seed = vec![0usize; refined_groups];
        for node in 0..working.node_count() {
            seed[refined[node]] = partition[node];
        }
        working = working.aggregate(&refined, refined_groups);
        membership = membership.iter().map(|&m| refined[m]).collect();
        partition = seed;
    }
    let assignment: Vec<usize> = membership.iter().map(|&m| partition[m]).collect();
    compact(&assignment).0
}

/// Partitions only the nodes of the `touched` communities again and leaves the others in place.
///
/// `previous` holds the community of every node. A node that has none yet carries a label of its
/// own, which has to be among the touched ones.
pub fn leiden_within(
    graph: &WeightedGraph,
    previous: &[usize],
    touched: &HashSet<usize>,
    resolution: f64,
) -> Vec<usize> {
    let movable: Vec<bool> = previous
        .iter()
        .map(|label| touched.contains(label))
        .collect();
    let nodes: Vec<usize> = (0..previous.len()).filter(|node| movable[*node]).collect();
    let mut labels = previous.to_vec();
    let above = previous.iter().copied().max().map_or(0, |label| label + 1);
    for (&node, group) in nodes.iter().zip(leiden(&graph.part(&nodes), resolution)) {
        labels[node] = above + group;
    }
    let mut partition = compact(&labels).0;
    if graph.total > EPSILON {
        local_moving(graph, &mut partition, resolution, Some(&movable));
    }
    compact(&partition).0
}

#[derive(Debug, Clone, PartialEq)]
pub struct HierarchyLevel {
    pub level: usize,
    pub resolution: f64,
    pub assignment: Vec<usize>,
    pub community_count: usize,
    pub modularity: f64,
}

pub fn hierarchy(graph: &WeightedGraph) -> Vec<HierarchyLevel> {
    hierarchy_above(graph, leiden(graph, LEVEL_RESOLUTIONS[0]))
}

/// Builds the coarser levels on a finest one that is already known.
pub fn hierarchy_above(graph: &WeightedGraph, finest: Vec<usize>) -> Vec<HierarchyLevel> {
    let mut levels: Vec<HierarchyLevel> = Vec::with_capacity(LEVEL_RESOLUTIONS.len());
    let mut current_graph = graph.clone();
    let mut local = finest;
    let mut assignment: Vec<usize> = (0..graph.node_count()).collect();
    for (level, resolution) in LEVEL_RESOLUTIONS.iter().copied().enumerate() {
        if level > 0 {
            local = leiden(&current_graph, resolution);
        }
        let groups = local.iter().copied().max().map_or(0, |m| m + 1);
        assignment = assignment.iter().map(|&a| local[a]).collect();
        let (compacted, count) = compact(&assignment);
        assignment = compacted;
        levels.push(HierarchyLevel {
            level,
            resolution,
            modularity: modularity(graph, &assignment, 1.0),
            assignment: assignment.clone(),
            community_count: count,
        });
        current_graph = current_graph.aggregate(&local, groups);
    }
    levels
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ring_of_cliques(cliques: usize, size: usize) -> WeightedGraph {
        let mut edges = Vec::new();
        for c in 0..cliques {
            let base = c * size;
            for a in 0..size {
                for b in (a + 1)..size {
                    edges.push((base + a, base + b, 1.0));
                }
            }
            edges.push((base, ((c + 1) % cliques) * size + 1, 1.0));
        }
        WeightedGraph::from_edges(cliques * size, &edges)
    }

    #[test]
    fn ring_of_cliques_resolves_one_community_per_clique() {
        let graph = ring_of_cliques(8, 6);
        let assignment = leiden(&graph, 1.0);
        for c in 0..8 {
            let first = assignment[c * 6];
            assert!((0..6).all(|i| assignment[c * 6 + i] == first), "clique {c}");
        }
        assert_eq!(assignment.iter().copied().max(), Some(7));
        assert!(modularity(&graph, &assignment, 1.0) > 0.7);
    }

    #[test]
    fn coarser_levels_never_split_a_finer_community() {
        let levels = hierarchy(&ring_of_cliques(16, 5));
        assert_eq!(levels.len(), 3);
        for pair in levels.windows(2) {
            assert!(pair[1].community_count <= pair[0].community_count);
            for a in 0..pair[0].assignment.len() {
                for b in 0..pair[0].assignment.len() {
                    if pair[0].assignment[a] == pair[0].assignment[b] {
                        assert_eq!(pair[1].assignment[a], pair[1].assignment[b]);
                    }
                }
            }
        }
    }

    #[test]
    fn edgeless_and_empty_graphs_keep_singletons() {
        assert!(leiden(&WeightedGraph::from_edges(0, &[]), 1.0).is_empty());
        let lonely = WeightedGraph::from_edges(3, &[(0, 0, 0.0), (1, 9, 1.0)]);
        assert_eq!(leiden(&lonely, 1.0), vec![0, 1, 2]);
        assert_eq!(modularity(&lonely, &[0, 1, 2], 1.0), 0.0);
        let looped = WeightedGraph::from_edges(2, &[(0, 0, 1.0), (0, 1, 1.0)]);
        assert_eq!(looped.degree(0), 3.0);
        assert_eq!(looped.total_weight(), 4.0);
    }
}

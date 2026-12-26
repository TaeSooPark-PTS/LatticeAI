pub mod global_search;
pub mod incremental;
pub mod leiden;
pub mod summaries;

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::{Arc, Mutex, OnceLock};

use lattice_base::store::CoreError;
use lattice_graph_store::read::read_tables;
use lattice_graph_store::viewer_scope::{foreign_conversation_ids, retain_visible_to_viewer};
use rusqlite::Connection;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use crate::graph_layout::Position3;
use crate::shape::GRAPH_VISIBLE_TYPES;

pub use global_search::{global_search, GlobalSearchRequest};
pub use incremental::{recompute_drifted, update, Drift};
pub use leiden::{hierarchy, leiden, modularity, HierarchyLevel, WeightedGraph, LEVEL_RESOLUTIONS};
pub use summaries::{
    load_persisted, persist_communities, positions, summarize, CommunitySummary, PersistOutcome,
    PersistedCommunity,
};

pub const MAX_COMMUNITY_NODES: usize = 10_000;
const CACHE_CAPACITY: usize = 8;
const SHARED_VIEWER: &str = "";
const PROVENANCE_EDGES: &str = "'INDEXED_FROM', 'HAS_SOURCE', 'DERIVED_FROM'";

#[derive(Debug, Clone, PartialEq)]
pub struct CommunityNode {
    pub id: String,
    pub title: String,
    pub node_type: String,
    pub summary: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct CommunityInput {
    pub workspace_id: String,
    pub nodes: Vec<CommunityNode>,
    pub edges: Vec<(usize, usize, f64)>,
    pub shared_only: bool,
}

impl CommunityInput {
    pub fn digest(&self) -> [u8; 32] {
        let mut digest = Sha256::new();
        digest.update(self.workspace_id.as_bytes());
        digest.update([0u8, u8::from(self.shared_only)]);
        for node in &self.nodes {
            for part in [&node.id, &node.title, &node.node_type, &node.summary] {
                digest.update((part.len() as u64).to_le_bytes());
                digest.update(part.as_bytes());
            }
        }
        for (a, b, w) in &self.edges {
            digest.update((*a as u64).to_le_bytes());
            digest.update((*b as u64).to_le_bytes());
            digest.update(w.to_le_bytes());
        }
        digest.finalize().into()
    }

    pub fn graph(&self) -> WeightedGraph {
        WeightedGraph::from_edges(self.nodes.len(), &self.edges)
    }
}

#[derive(Debug, Clone)]
pub struct CommunityResult {
    pub input: CommunityInput,
    pub levels: Vec<HierarchyLevel>,
    pub summaries: Vec<CommunitySummary>,
    pub computed_at: String,
    pub digest: [u8; 32],
    pub positions: Vec<Position3>,
    pub drift: Drift,
}

impl CommunityResult {
    pub fn at_level(&self, level: usize) -> impl Iterator<Item = &CommunitySummary> {
        self.summaries.iter().filter(move |s| s.level == level)
    }

    pub fn level_counts(&self) -> Value {
        let mut counts = serde_json::Map::new();
        for level in &self.levels {
            counts.insert(level.level.to_string(), json!(level.community_count));
        }
        Value::Object(counts)
    }

    pub fn modularity_at(&self, level: usize) -> f64 {
        self.levels
            .iter()
            .find(|l| l.level == level)
            .map_or(0.0, |l| l.modularity)
    }
}

fn workspace_nodes(conn: &Connection, workspace_id: &str) -> Result<Vec<CommunityNode>, CoreError> {
    let (nodes_table, _) = read_tables(conn);
    let visible = GRAPH_VISIBLE_TYPES
        .iter()
        .map(|name| format!("'{name}'"))
        .collect::<Vec<_>>()
        .join(",");
    let sql = format!(
        "SELECT n.id, COALESCE(n.title, n.id), COALESCE(n.type, ''), COALESCE(n.summary, '')
         FROM {nodes_table} n LEFT JOIN nodes_v2 v ON v.id = n.id
         WHERE COALESCE(NULLIF(TRIM(v.workspace_id), ''), 'personal') = ?1
           AND COALESCE(v.superseded_by, '') = ''
           AND n.type IN ({visible})
         ORDER BY n.id ASC LIMIT {MAX_COMMUNITY_NODES}"
    );
    let mut statement = conn.prepare(&sql)?;
    let rows = statement.query_map([workspace_id], |row| {
        Ok(CommunityNode {
            id: row.get(0)?,
            title: row.get(1)?,
            node_type: row.get(2)?,
            summary: row.get(3)?,
        })
    })?;
    let mut nodes = Vec::new();
    for row in rows {
        nodes.push(row?);
    }
    Ok(nodes)
}

fn with_provenance(
    conn: &Connection,
    mut hidden: HashSet<String>,
) -> Result<HashSet<String>, CoreError> {
    if hidden.is_empty() {
        return Ok(hidden);
    }
    let (_, edges_table) = read_tables(conn);
    let mut statement = conn.prepare(&format!(
        "SELECT from_node, to_node FROM {edges_table} WHERE type IN ({PROVENANCE_EDGES})"
    ))?;
    let rows = statement.query_map([], |row| {
        Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
    })?;
    let mut derived = Vec::new();
    for row in rows {
        let (from, to) = row?;
        if hidden.contains(&from) {
            derived.push(to);
        }
    }
    hidden.extend(derived);
    Ok(hidden)
}

pub fn load_input(
    conn: &Connection,
    workspace_id: &str,
    viewer: Option<&str>,
) -> Result<CommunityInput, CoreError> {
    let nodes = workspace_nodes(conn, workspace_id)?;
    let ids: Vec<String> = nodes.iter().map(|n| n.id.clone()).collect();
    let shared_hidden =
        with_provenance(conn, foreign_conversation_ids(conn, &ids, SHARED_VIEWER)?)?;
    let hidden = match viewer.filter(|v| !v.trim().is_empty()) {
        Some(viewer) => {
            let scope = lattice_graph_store::workspace_scope(Some(workspace_id), Some(viewer));
            let kept: HashSet<String> =
                retain_visible_to_viewer(conn, ids.clone(), scope.as_ref(), String::clone)?
                    .into_iter()
                    .collect();
            let removed = ids
                .iter()
                .filter(|id| !kept.contains(*id))
                .cloned()
                .collect();
            with_provenance(conn, removed)?
        }
        None => shared_hidden.clone(),
    };
    let visible: Vec<CommunityNode> = nodes
        .into_iter()
        .filter(|n| !hidden.contains(&n.id))
        .collect();
    let shared_only = visible.iter().all(|n| !shared_hidden.contains(&n.id));
    let index: HashMap<&str, usize> = visible
        .iter()
        .enumerate()
        .map(|(i, n)| (n.id.as_str(), i))
        .collect();
    let (_, edges_table) = read_tables(conn);
    let mut statement = conn.prepare(&format!(
        "SELECT from_node, to_node, COALESCE(weight, 1.0) FROM {edges_table}"
    ))?;
    let rows = statement.query_map([], |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, f64>(2)?,
        ))
    })?;
    let mut edges = Vec::new();
    let mut seen: HashSet<(usize, usize)> = HashSet::new();
    for row in rows {
        let (from, to, weight) = row?;
        let (Some(&a), Some(&b)) = (index.get(from.as_str()), index.get(to.as_str())) else {
            continue;
        };
        if a == b {
            continue;
        }
        let key = (a.min(b), a.max(b));
        let weight = if weight.is_finite() && weight > 0.0 {
            weight.min(100.0)
        } else {
            1.0
        };
        if seen.insert(key) {
            edges.push((key.0, key.1, weight));
        }
    }
    edges.sort_by_key(|edge| (edge.0, edge.1));
    Ok(CommunityInput {
        workspace_id: workspace_id.to_string(),
        nodes: visible,
        edges,
        shared_only,
    })
}

pub fn compute(input: CommunityInput, computed_at: String) -> CommunityResult {
    let graph = input.graph();
    let levels = hierarchy(&graph);
    let positions = positions(&input, &levels);
    let summaries = summarize(&input, &graph, &levels, &positions, &HashMap::new());
    let digest = input.digest();
    let drift = Drift {
        modularity_at_start: levels.first().map_or(0.0, |level| level.modularity),
        ..Drift::default()
    };
    CommunityResult {
        input,
        levels,
        summaries,
        computed_at,
        digest,
        positions,
        drift,
    }
}

type CacheKey = (String, String, [u8; 32]);

type CacheSlots = Mutex<VecDeque<(CacheKey, Arc<CommunityResult>)>>;

fn cache() -> &'static CacheSlots {
    static CACHE: OnceLock<CacheSlots> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(VecDeque::new()))
}

/// Keeps a result in place of the earlier ones of the same reader and workspace.
fn remember(key: CacheKey, result: Arc<CommunityResult>) {
    let mut held = cache().lock().unwrap_or_else(|p| p.into_inner());
    held.retain(|((path, viewer, _), old)| {
        (path, viewer, &old.input.workspace_id) != (&key.0, &key.1, &result.input.workspace_id)
    });
    if held.len() >= CACHE_CAPACITY {
        held.pop_front();
    }
    held.push_back((key, result));
}

/// The communities a reader sees, and whether they had to be worked out.
///
/// After a change only the communities it touches are worked out again. `recompute` partitions the
/// whole graph.
pub fn communities_for(
    conn: &Connection,
    workspace_id: &str,
    viewer: Option<&str>,
    recompute: bool,
    computed_at: impl FnOnce() -> String,
) -> Result<(Arc<CommunityResult>, bool), CoreError> {
    let input = load_input(conn, workspace_id, viewer)?;
    let key: CacheKey = (
        conn.path().unwrap_or_default().to_string(),
        viewer.unwrap_or_default().to_string(),
        input.digest(),
    );
    let earlier = {
        let held = cache().lock().unwrap_or_else(|p| p.into_inner());
        held.iter()
            .find(|((path, viewer, _), old)| {
                (path, viewer) == (&key.0, &key.1) && old.input.workspace_id == workspace_id
            })
            .map(|(_, result)| Arc::clone(result))
            .filter(|_| !recompute && !key.0.is_empty())
    };
    let (result, fresh) = match earlier {
        Some(same) if same.digest == key.2 => (same, false),
        Some(base) => (Arc::new(update(&base, input, computed_at())), true),
        None => (Arc::new(compute(input, computed_at())), true),
    };
    remember(key, Arc::clone(&result));
    Ok((result, fresh))
}

pub fn communities_payload(result: &CommunityResult, level: usize, limit: usize) -> Value {
    let mut chosen: Vec<&CommunitySummary> = result.at_level(level).collect();
    chosen.sort_by(|a, b| {
        b.member_count
            .cmp(&a.member_count)
            .then_with(|| a.community_id.cmp(&b.community_id))
    });
    chosen.truncate(limit);
    json!({
        "workspace_id": result.input.workspace_id,
        "level": level,
        "communities": chosen,
        "modularity": result.modularity_at(level),
        "node_count": result.input.nodes.len(),
        "edge_count": result.input.edges.len(),
        "level_counts": result.level_counts(),
        "computed_at": result.computed_at,
        "shared_scope": result.input.shared_only,
        "updates_since_full": result.drift.updates,
        "algorithm": "leiden",
    })
}

#[cfg(test)]
mod tests;

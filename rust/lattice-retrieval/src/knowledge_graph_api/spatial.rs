//! The whole knowledge graph with a place in space for every node, in a form that stays small.

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::{Arc, Mutex, PoisonError};

use axum::body::{Body, Bytes};
use axum::extract::{RawQuery, State};
use axum::http::{header, HeaderMap};
use axum::response::{IntoResponse, Response};
use lattice_base::pytext::truncate_chars;
use lattice_base::store::CoreError;
use lattice_graph_store::graph_write::spatial_schema::graph_revision;
use lattice_graph_store::read::read_tables;
use lattice_search::communities::{leiden, WeightedGraph};
use lattice_search::graph_layout::{
    compute_snapshot_id, layout_3d, CommunityGroup, CommunityHull3D, LAYOUT_VERSION,
};
use lattice_search::service::Scope;
use rusqlite::types::Value as Sql;
use rusqlite::{params_from_iter, Connection};
use serde::Serialize;
use serde_json::json;

use super::reads::{filter_scoped, scope_sql};
use super::{read, GRAPH_VISIBLE_TYPES};
use crate::search_api::{engine_error, Query, RetrievalApiState};

/// The largest node budget that the 3D view offers.
pub const MAX_SPATIAL_NODES: i64 = 100_000;
const MAX_SPATIAL_LINKS: usize = 300_000;
const MAX_HULLS: usize = 200;
const MAX_LABEL_CHARS: usize = 120;
const DEFAULT_NODES: i64 = 10_000;
const CACHED_GRAPHS: usize = 3;

/// The graph in columns: entry `n` of each node column belongs to node `n`.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SpatialGraph {
    pub snapshot_id: String,
    pub graph_revision: String,
    pub layout_version: u32,
    pub truncated: bool,
    pub ids: Vec<String>,
    pub labels: Vec<String>,
    pub types: Vec<String>,
    /// Position in `types`.
    pub node_types: Vec<u32>,
    pub updated_at: Vec<String>,
    /// Position of the community in order of size. `community_hulls` describes the largest.
    pub communities: Vec<u32>,
    pub importance: Vec<f32>,
    /// Nodes that something newer replaced.
    pub superseded: Vec<u32>,
    /// `x, y, z` of every node.
    pub positions: Vec<f32>,
    /// Two node numbers for every link.
    pub links: Vec<u32>,
    pub community_hulls: Vec<CommunityHull3D>,
}

/// The last answers, already serialized. A changed graph has another snapshot id.
#[derive(Default)]
pub struct SpatialCache(Mutex<VecDeque<(String, Bytes)>>);

impl SpatialCache {
    fn get(&self, snapshot: &str) -> Option<Bytes> {
        let mut entries = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let index = entries.iter().position(|(id, _)| id == snapshot)?;
        let entry = entries.remove(index)?;
        let bytes = entry.1.clone();
        entries.push_back(entry);
        Some(bytes)
    }

    fn put(&self, snapshot: String, bytes: Bytes) {
        let mut entries = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if entries.len() == CACHED_GRAPHS {
            entries.pop_front();
        }
        entries.push_back((snapshot, bytes));
    }
}

fn index(value: usize) -> u32 {
    u32::try_from(value).unwrap_or(u32::MAX)
}

fn snapshot_of(conn: &Connection, scope: &Scope, limit: i64) -> (String, String) {
    let revision = graph_revision(conn).to_string();
    let scope_key = json!([scope.allowed_workspaces, scope.include_legacy_global]).to_string();
    let snapshot = compute_snapshot_id(LAYOUT_VERSION, &revision, &scope_key, limit, "3d-columns");
    (snapshot, revision)
}

struct Row {
    id: String,
    node_type: String,
    label: String,
    updated_at: String,
    superseded: bool,
}

/// The newest nodes that the viewer may see, and whether there are more.
fn nodes(conn: &Connection, scope: &Scope, limit: i64) -> Result<(Vec<Row>, bool), CoreError> {
    let (table, _) = read_tables(conn);
    let visible = GRAPH_VISIBLE_TYPES
        .iter()
        .map(|name| format!("'{name}'"))
        .collect::<Vec<_>>()
        .join(",");
    let (clause, params) = scope_sql(scope).map_or_else(Default::default, |(clause, params)| {
        (
            format!(" AND id IN (SELECT id FROM nodes_v2 WHERE {clause})"),
            params,
        )
    });
    let superseded = if table.starts_with("kgv2_") {
        "superseded_by IS NOT NULL"
    } else {
        "0"
    };
    let mut values: Vec<Sql> = params.into_iter().map(Sql::Text).collect();
    values.push(Sql::Integer(limit + 1));
    let mut rows = conn
        .prepare(&format!(
            "SELECT id, type, title, updated_at, {superseded} FROM {table} \
             WHERE type IN ({visible}){clause} ORDER BY updated_at DESC, id ASC LIMIT ?"
        ))?
        .query_map(params_from_iter(values), |row| {
            Ok(Row {
                id: row.get(0)?,
                node_type: row.get(1)?,
                label: row.get::<_, Option<String>>(2)?.unwrap_or_default(),
                updated_at: row.get::<_, Option<String>>(3)?.unwrap_or_default(),
                superseded: row.get(4)?,
            })
        })?
        .collect::<Result<Vec<_>, _>>()?;
    let limit = usize::try_from(limit).unwrap_or(usize::MAX);
    let truncated = rows.len() > limit;
    rows.truncate(limit);
    if scope.allowed_workspaces.is_some() {
        let asked = rows.iter().map(|row| json!({ "id": row.id })).collect();
        let kept: HashSet<String> = filter_scoped(conn, asked, scope)?
            .iter()
            .filter_map(|item| Some(item.get("id")?.as_str()?.to_string()))
            .collect();
        rows.retain(|row| kept.contains(&row.id));
    }
    Ok((rows, truncated))
}

/// The strongest links between the nodes, each pair once, and whether there are more.
fn links(conn: &Connection, rows: &[Row]) -> Result<(Vec<(usize, usize)>, bool), CoreError> {
    let (_, table) = read_tables(conn);
    let numbers: HashMap<&str, usize> = rows
        .iter()
        .enumerate()
        .map(|(number, row)| (row.id.as_str(), number))
        .collect();
    let mut seen = HashSet::new();
    let mut links = Vec::new();
    let mut statement = conn.prepare(&format!(
        "SELECT from_node, to_node FROM {table} ORDER BY weight DESC, created_at DESC, id ASC"
    ))?;
    let mut found = statement.query([])?;
    while let Some(row) = found.next()? {
        let end = |column: usize| -> rusqlite::Result<Option<usize>> {
            Ok(row
                .get_ref(column)?
                .as_str()
                .ok()
                .and_then(|id| numbers.get(id).copied()))
        };
        let (Some(from), Some(to)) = (end(0)?, end(1)?) else {
            continue;
        };
        let pair = (from.min(to), from.max(to));
        if from == to || !seen.insert(pair) {
            continue;
        }
        if links.len() == MAX_SPATIAL_LINKS {
            return Ok((links, true));
        }
        links.push(pair);
    }
    Ok((links, false))
}

fn communities(rows: &[Row], links: &[(usize, usize)], degree: &[u32]) -> Vec<CommunityGroup> {
    let weighted: Vec<(usize, usize, f64)> = links.iter().map(|(a, b)| (*a, *b, 1.0)).collect();
    let assignment = leiden(&WeightedGraph::from_edges(rows.len(), &weighted), 1.0);
    let count = assignment.iter().max().map_or(0, |last| last + 1);
    let mut members: Vec<Vec<usize>> = vec![Vec::new(); count];
    for (node, group) in assignment.into_iter().enumerate() {
        members[group].push(node);
    }
    members
        .into_iter()
        .filter_map(|members| {
            let anchor = members
                .iter()
                .copied()
                .max_by(|a, b| degree[*a].cmp(&degree[*b]).then_with(|| b.cmp(a)))?;
            Some(CommunityGroup {
                id: format!("community:{}", rows[anchor].id),
                label: truncate_chars(&rows[anchor].label, MAX_LABEL_CHARS),
                members,
            })
        })
        .collect()
}

/// Reads the newest `limit` nodes and gives each one a place next to its community.
pub fn spatial_graph(
    conn: &Connection,
    scope: &Scope,
    limit: i64,
) -> Result<SpatialGraph, CoreError> {
    let limit = limit.clamp(1, MAX_SPATIAL_NODES);
    let _transaction = if conn.is_autocommit() {
        Some(conn.unchecked_transaction()?)
    } else {
        None
    };
    let (snapshot_id, graph_revision) = snapshot_of(conn, scope, limit);
    let (rows, more_nodes) = nodes(conn, scope, limit)?;
    let (links, more_links) = links(conn, &rows)?;
    let mut degree = vec![0u32; rows.len()];
    for (from, to) in &links {
        degree[*from] += 1;
        degree[*to] += 1;
    }
    let layout = layout_3d(rows.len(), &links, &communities(&rows, &links, &degree));
    let most = f64::from(degree.iter().copied().max().unwrap_or(0)).ln_1p();
    let mut types: Vec<String> = Vec::new();
    let mut numbers: HashMap<String, u32> = HashMap::new();
    let mut node_types = Vec::with_capacity(rows.len());
    for row in &rows {
        let number = *numbers.entry(row.node_type.clone()).or_insert_with(|| {
            types.push(row.node_type.clone());
            index(types.len() - 1)
        });
        node_types.push(number);
    }
    let places = |value: f64| (value * 100.0).round() as f32 / 100.0;
    Ok(SpatialGraph {
        snapshot_id,
        graph_revision,
        layout_version: LAYOUT_VERSION,
        truncated: more_nodes || more_links,
        types,
        node_types,
        communities: layout
            .community_of
            .iter()
            .map(|group| group.map_or(0, index))
            .collect(),
        importance: degree
            .iter()
            .map(|links| places(0.12 + 0.88 * f64::from(*links).ln_1p() / most.max(1.0)))
            .collect(),
        superseded: rows
            .iter()
            .enumerate()
            .filter(|(_, row)| row.superseded)
            .map(|(number, _)| index(number))
            .collect(),
        positions: layout
            .positions
            .iter()
            .flat_map(|point| [places(point.x), places(point.y), places(point.z)])
            .collect(),
        links: links
            .iter()
            .flat_map(|(from, to)| [index(*from), index(*to)])
            .collect(),
        community_hulls: layout.hulls.into_iter().take(MAX_HULLS).collect(),
        labels: rows
            .iter()
            .map(|row| truncate_chars(&row.label, MAX_LABEL_CHARS))
            .collect(),
        updated_at: rows.iter().map(|row| row.updated_at.clone()).collect(),
        ids: rows.into_iter().map(|row| row.id).collect(),
    })
}

pub(crate) async fn spatial_route(
    State(state): State<Arc<RetrievalApiState>>,
    headers: HeaderMap,
    RawQuery(raw): RawQuery,
) -> Result<Response, Response> {
    let (_, scope, _) = state.spatial_scope(&headers, raw.as_deref(), None)?;
    let limit = Query::parse(raw.as_deref())
        .int_or("limit", DEFAULT_NODES)?
        .clamp(1, MAX_SPATIAL_NODES);
    let cache = Arc::clone(&state.spatial_graphs);
    let bytes = read(&state, move |conn| {
        let (snapshot, _) = snapshot_of(conn, &scope, limit);
        if let Some(bytes) = cache.get(&snapshot) {
            return Ok(Ok(bytes));
        }
        let graph = spatial_graph(conn, &scope, limit)?;
        Ok(serde_json::to_vec(&graph).map(|bytes| {
            let bytes = Bytes::from(bytes);
            cache.put(graph.snapshot_id, bytes.clone());
            bytes
        }))
    })
    .await?
    .map_err(|error| engine_error(CoreError::InvalidRequest(error.to_string())))?;
    Ok((
        [(header::CONTENT_TYPE, "application/json")],
        Body::from(bytes),
    )
        .into_response())
}

#[cfg(test)]
mod tests;

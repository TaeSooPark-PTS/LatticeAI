use std::path::Path;

use crate::storage_status::{backup_health_payload, postgres_capabilities, sqlite_capabilities};
use axum::extract::{Query, State};
use axum::http::HeaderMap;
use axum::response::Response;
use lattice_base::pyjson::OrderedMap;
use lattice_base::store::RuntimeConfig;
use serde_json::{json, Value};

use lattice_auth::http_reply::{json_ok, message_detail};

use super::*;

pub(crate) fn graph_refusal(state: &PortabilityState, headers: &HeaderMap) -> Option<Response> {
    (!state.graph_available()).then(|| message_detail(503, "common.graph_disabled", headers))
}

pub(crate) fn brain_network_on() -> bool {
    matches!(
        std::env::var(BRAIN_NETWORK_ENV)
            .unwrap_or_default()
            .trim()
            .to_ascii_lowercase()
            .as_str(),
        "1" | "true" | "yes" | "on"
    )
}

fn embed_dim() -> u64 {
    std::env::var("LATTICEAI_VECTOR_DIM")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(384)
}

pub(crate) fn schema_versions() -> OrderedMap {
    let mut map = OrderedMap::new();
    map.insert("graph_schema_version", json!(GRAPH_SCHEMA_VERSION));
    map.insert(
        "db_format_version",
        json!(lattice_graph_store::graph_write::schema::KG_DB_FORMAT_VERSION),
    );
    map.insert("kg_v2_schema_version", json!(KG_V2_SCHEMA_VERSION));
    map.insert("projection_version", json!(PROJECTION_VERSION));
    map.insert("embed_dim", json!(embed_dim()));
    map
}

fn graph_stats(config: &RuntimeConfig) -> OrderedMap {
    let path = config.graph_db_path();
    let mut map = OrderedMap::new();
    map.insert("db_path", json!(path.to_string_lossy().to_string()));
    map.insert("schema_version", json!(GRAPH_SCHEMA_VERSION));
    map.insert("v2_schema_available", json!(true));
    let (nodes, edges) = count_graph(&path);
    map.insert("nodes", json!(nodes));
    map.insert("edges", json!(edges));
    map.insert("local_sources", json!(0));
    map.insert("local_file_status", json!({}));
    let mut v2 = OrderedMap::new();
    v2.insert("schema_version", json!(KG_V2_SCHEMA_VERSION));
    v2.insert("embed_dim", json!(embed_dim()));
    let node_total: u64 = nodes.values().copied().sum();
    let edge_total: u64 = edges.values().copied().sum();
    v2.insert("nodes", json!(node_total));
    v2.insert("edges", json!(edge_total));
    v2.insert("by_node_type", json!(uppercase_keys(&nodes)));
    v2.insert("by_edge_type", json!(edges));
    map.insert("v2", json!(v2));
    map
}

fn count_graph(
    path: &Path,
) -> (
    std::collections::BTreeMap<String, u64>,
    std::collections::BTreeMap<String, u64>,
) {
    let mut nodes = std::collections::BTreeMap::new();
    let mut edges = std::collections::BTreeMap::new();
    if !path.exists() {
        return (nodes, edges);
    }
    let Ok(conn) = lattice_base::store::open_read_only(path) else {
        return (nodes, edges);
    };
    if let Ok(mut stmt) = conn.prepare("SELECT type, COUNT(*) FROM nodes GROUP BY type") {
        if let Ok(rows) = stmt.query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?))
        }) {
            for row in rows.flatten() {
                nodes.insert(row.0, row.1 as u64);
            }
        }
    }
    if let Ok(mut stmt) = conn.prepare("SELECT type, COUNT(*) FROM edges GROUP BY type") {
        if let Ok(rows) = stmt.query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?))
        }) {
            for row in rows.flatten() {
                edges.insert(row.0, row.1 as u64);
            }
        }
    }
    (nodes, edges)
}

fn uppercase_keys(
    map: &std::collections::BTreeMap<String, u64>,
) -> std::collections::BTreeMap<String, u64> {
    map.iter()
        .map(|(k, v)| (k.to_ascii_uppercase(), *v))
        .collect()
}

pub(crate) async fn portability_status(
    State(state): State<PortabilityState>,
    headers: HeaderMap,
) -> Response {
    if let Err(refusal) = state.auth.require_user(&headers) {
        return refusal;
    }
    if let Some(refusal) = graph_refusal(&state, &headers) {
        return refusal;
    }
    let mut map = OrderedMap::new();
    map.insert("available", json!(true));
    for (k, v) in schema_versions().iter() {
        map.insert(k, v.clone());
    }
    map.insert("stats", json!(graph_stats(&state.config)));
    let mut provenance = OrderedMap::new();
    provenance.insert("total", json!(0));
    provenance.insert("by_source_type", json!({}));
    provenance.insert("embedded", json!(0));
    provenance.insert("duplicates", json!(0));
    provenance.insert("last_ingested_at", Value::Null);
    map.insert("provenance", json!(provenance));
    map.insert(
        "storage",
        json!(sqlite_capabilities(&state.config.graph_db_path())),
    );
    json_ok(map)
}

pub(crate) async fn brain_storage(
    State(state): State<PortabilityState>,
    headers: HeaderMap,
) -> Response {
    if let Err(refusal) = state.auth.require_user(&headers) {
        return refusal;
    }
    if let Some(refusal) = graph_refusal(&state, &headers) {
        return refusal;
    }
    let mut map = OrderedMap::new();
    map.insert("available", json!(true));
    map.insert(
        "active",
        json!(sqlite_capabilities(&state.config.graph_db_path())),
    );
    map.insert("postgres", json!(postgres_capabilities()));
    map.insert(
        "backup_health",
        json!(backup_health_payload(&state.exports_dir())),
    );
    json_ok(map)
}

pub(crate) async fn backup_health(
    State(state): State<PortabilityState>,
    headers: HeaderMap,
) -> Response {
    if let Err(refusal) = state.auth.require_user(&headers) {
        return refusal;
    }
    if let Some(refusal) = graph_refusal(&state, &headers) {
        return refusal;
    }
    json_ok(backup_health_payload(&state.exports_dir()))
}

pub(crate) async fn provenance(
    State(state): State<PortabilityState>,
    headers: HeaderMap,
    Query(_query): Query<std::collections::HashMap<String, String>>,
) -> Response {
    if let Err(refusal) = state.auth.require_admin(&headers) {
        return refusal;
    }
    if let Some(refusal) = graph_refusal(&state, &headers) {
        return refusal;
    }
    let mut map = OrderedMap::new();
    map.insert("items", json!([]));
    map.insert("count", json!(0));
    json_ok(map)
}

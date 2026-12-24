use lattice_base::pyjson::OrderedMap;
use lattice_base::pytext::{clean_text, recency_score, round_to, safe_loads};
use lattice_base::store::CoreError;
use lattice_graph_store::read::{column_json, read_tables};
use rusqlite::Connection;
use serde_json::{json, Value};

use crate::knowledge_graph_api::reads::{filter_scoped, list_documents, scope_sql, stats};
use crate::knowledge_graph_api::GRAPH_VISIBLE_TYPES;
use lattice_search::graph_layout::{CommunityGroup, LayoutCache, LayoutDim};
use lattice_search::service::Scope;

pub fn graph_view(
    conn: &Connection,
    limit: i64,
    scope: &Scope,
    now: f64,
) -> Result<Value, CoreError> {
    graph_view_with_layout(conn, limit, scope, now, None, LayoutDim::Flat)
}

pub fn graph_view_with_layout(
    conn: &Connection,
    limit: i64,
    scope: &Scope,
    now: f64,
    layout: Option<&LayoutCache>,
    dim: LayoutDim,
) -> Result<Value, CoreError> {
    let spatial = dim == LayoutDim::Spatial;
    let _transaction = if spatial && conn.is_autocommit() {
        Some(conn.unchecked_transaction()?)
    } else {
        None
    };
    let fallback = LayoutCache::default();
    let layout = layout.or_else(|| spatial.then_some(&fallback));
    let max_limit = if layout.is_some() {
        lattice_search::graph_layout::MAX_NODES
    } else {
        2000
    };
    let limit = if limit == 0 { 300 } else { limit }.clamp(1, max_limit);
    let (nodes_table, edges_table) = read_tables(conn);
    let visible = GRAPH_VISIBLE_TYPES
        .iter()
        .map(|name| format!("'{name}'"))
        .collect::<Vec<_>>()
        .join(",");
    let predicate = scope_sql(scope);
    let (scope_clause, scope_params) = match &predicate {
        Some((clause, params)) => (
            format!(" AND id IN (SELECT id FROM nodes_v2 WHERE {clause})"),
            params.clone(),
        ),
        None => (String::new(), Vec::new()),
    };

    let mut node_params: Vec<rusqlite::types::Value> = scope_params
        .iter()
        .cloned()
        .map(rusqlite::types::Value::Text)
        .collect();
    node_params.push(rusqlite::types::Value::Integer(limit + i64::from(spatial)));
    let superseded = |table: &str| {
        if spatial && table.starts_with("kgv2_") {
            ", superseded_by IS NOT NULL AS superseded"
        } else {
            ", 0 AS superseded"
        }
    };
    let node_state = superseded(nodes_table);
    let edge_state = superseded(edges_table);
    let mut statement = conn.prepare(&format!(
        "SELECT id, type, title, summary, metadata_json, updated_at{node_state} FROM {nodes_table} \
         WHERE type IN ({visible}){scope_clause} ORDER BY updated_at DESC, id ASC LIMIT ?"
    ))?;
    let rows = statement.query_map(rusqlite::params_from_iter(node_params.iter()), |row| {
        let mut node = OrderedMap::new();
        if spatial {
            node.insert("superseded", json!(row.get::<_, bool>("superseded")?));
        }
        node.insert("id", column_json(row, "id")?);
        node.insert("type", column_json(row, "type")?);
        node.insert("title", column_json(row, "title")?);
        node.insert("summary", column_json(row, "summary")?);
        node.insert(
            "metadata",
            Value::Object(safe_loads(
                row.get::<_, Option<String>>("metadata_json")?.as_deref(),
            )),
        );
        node.insert("updated_at", column_json(row, "updated_at")?);
        Ok(node)
    })?;
    let mut nodes: Vec<OrderedMap> = rows.filter_map(Result::ok).collect();

    let mut truncated = nodes.len() > limit as usize;
    nodes.truncate(limit as usize);
    node_params.pop();
    node_params.push(limit.into());
    let edge_limit = if !spatial && scope.allowed_workspaces.is_some() {
        -1
    } else {
        layout.map_or(-1, |_| {
            lattice_search::graph_layout::MAX_EDGES as i64 + i64::from(spatial)
        })
    };
    let mut edges: Vec<Value> = Vec::new();
    if !nodes.is_empty() {
        let mut edge_params = node_params.clone();
        edge_params.extend(node_params);
        edge_params.push(rusqlite::types::Value::Integer(edge_limit));
        let mut statement = conn.prepare(&format!(
            "SELECT id, from_node, to_node, type, weight, metadata_json{edge_state} FROM {edges_table} \
             WHERE from_node IN (SELECT id FROM {nodes_table} WHERE type IN ({visible}){scope_clause} \
                                 ORDER BY updated_at DESC, id ASC LIMIT ?) \
             AND to_node IN (SELECT id FROM {nodes_table} WHERE type IN ({visible}){scope_clause} \
                             ORDER BY updated_at DESC, id ASC LIMIT ?) \
             ORDER BY weight DESC, created_at DESC, id ASC LIMIT ?"
        ))?;
        let rows = statement.query_map(rusqlite::params_from_iter(edge_params.iter()), |row| {
            let mut edge = OrderedMap::new();
            if spatial {
                edge.insert("superseded", json!(row.get::<_, bool>("superseded")?));
            }
            edge.insert("id", column_json(row, "id")?);
            edge.insert("from", column_json(row, "from_node")?);
            edge.insert("to", column_json(row, "to_node")?);
            edge.insert("type", column_json(row, "type")?);
            edge.insert("weight", column_json(row, "weight")?);
            edge.insert(
                "metadata",
                Value::Object(safe_loads(
                    row.get::<_, Option<String>>("metadata_json")?.as_deref(),
                )),
            );
            Ok(serde_json::to_value(edge).unwrap_or(Value::Null))
        })?;
        edges = rows.filter_map(Result::ok).collect();
    }

    if scope.allowed_workspaces.is_some() {
        let as_values: Vec<Value> = nodes
            .iter()
            .map(|node| serde_json::to_value(node).unwrap_or(Value::Null))
            .collect();
        let kept = filter_scoped(conn, as_values, scope)?;
        let kept_ids: std::collections::HashSet<&str> = kept
            .iter()
            .filter_map(|node| node.get("id").and_then(Value::as_str))
            .collect();
        nodes.retain(|node| {
            node.get("id")
                .and_then(Value::as_str)
                .is_some_and(|id| kept_ids.contains(id))
        });
        edges.retain(|edge| {
            let endpoint = |key: &str| edge.get(key).and_then(Value::as_str).unwrap_or_default();
            kept_ids.contains(endpoint("from")) && kept_ids.contains(endpoint("to"))
        });
    }
    if layout.is_some() {
        truncated |= edges.len() > lattice_search::graph_layout::MAX_EDGES;
        edges.truncate(lattice_search::graph_layout::MAX_EDGES);
    }
    let mut hulls: Option<Value> = None;
    if let Some(layout) = layout {
        let ids = nodes
            .iter()
            .filter_map(|node| node.get("id").and_then(Value::as_str))
            .collect();
        let endpoints = edges
            .iter()
            .filter_map(|edge| Some((edge["from"].as_str()?, edge["to"].as_str()?)))
            .collect();
        let positions = layout.positions(scope, limit, ids, endpoints);
        if dim == LayoutDim::Spatial {
            hulls = Some(attach_spatial(&mut nodes, &edges, layout, scope, limit));
        }
        for node in &mut nodes {
            if let Some(position) = node
                .get("id")
                .and_then(Value::as_str)
                .and_then(|id| positions.get(id))
            {
                node.insert("position", json!(position));
            }
        }
    }

    let mut degrees: std::collections::HashMap<String, i64> = std::collections::HashMap::new();
    for edge in &edges {
        for key in ["from", "to"] {
            if let Some(id) = edge.get(key).and_then(Value::as_str) {
                *degrees.entry(id.to_string()).or_insert(0) += 1;
            }
        }
    }

    let mut raw_importance: Vec<f64> = Vec::with_capacity(nodes.len());
    let mut type_max: std::collections::HashMap<String, f64> = std::collections::HashMap::new();
    for node in nodes.iter_mut() {
        let node_id = node
            .get("id")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        let node_type = node
            .get("type")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        let degree = *degrees.get(&node_id).unwrap_or(&0);
        let recency = recency_score(node.get("updated_at").and_then(Value::as_str), now, 14.0);
        let importance = (degree.max(0) as f64).ln_1p() * 1.4 + recency * 0.9;
        raw_importance.push(importance);

        let mut metrics = OrderedMap::new();
        metrics.insert("degree", json!(degree));
        metrics.insert("recency_score", json!(round_to(recency, 4)));
        metrics.insert("importance_raw", json!(round_to(importance, 4)));

        let mut metadata = node
            .get("metadata")
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default();
        metadata.insert(
            "graph_metrics".into(),
            serde_json::to_value(metrics).unwrap_or(Value::Null),
        );
        node.insert("metadata", Value::Object(metadata));
        node.insert("importance", json!(round_to(importance, 4)));

        let slot = type_max.entry(node_type).or_insert(0.0);
        if importance > *slot {
            *slot = importance;
        }
    }

    let mut out = Vec::with_capacity(nodes.len());
    for (node, importance) in nodes.into_iter().zip(raw_importance) {
        let mut node = node;
        let node_type = node
            .get("type")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        let max_raw = type_max.get(&node_type).copied().unwrap_or(0.0).max(0.0001);
        let normalised = round_to((importance / max_raw).min(1.0), 4);
        node.insert("importance_norm", json!(normalised));
        if let Some(Value::Object(metadata)) = node.get("metadata").cloned().as_mut() {
            if let Some(Value::Object(metrics)) = metadata.get_mut("graph_metrics") {
                metrics.insert("importance_norm".into(), json!(normalised));
            }
            node.insert("metadata", Value::Object(metadata.clone()));
        }
        out.push(serde_json::to_value(node).unwrap_or(Value::Null));
    }

    let mut payload = OrderedMap::new();
    payload.insert("nodes", Value::Array(out));
    payload.insert("edges", Value::Array(edges));
    if let Some(hulls) = hulls {
        use lattice_search::graph_layout::{compute_snapshot_id, LAYOUT_VERSION};
        let revision =
            lattice_graph_store::graph_write::spatial_schema::graph_revision(conn).to_string();
        let scope_key = json!([scope.allowed_workspaces, scope.include_legacy_global]).to_string();
        payload.insert(
            "snapshot_id",
            json!(compute_snapshot_id(
                LAYOUT_VERSION,
                &revision,
                &scope_key,
                limit,
                "3d"
            )),
        );
        payload.insert("graph_revision", json!(revision));
        payload.insert("layout_version", json!(LAYOUT_VERSION));
        payload.insert("truncated", json!(truncated));
        payload.insert("community_hulls", hulls);
    }
    Ok(serde_json::to_value(payload).unwrap_or(Value::Null))
}

fn attach_spatial(
    nodes: &mut [OrderedMap],
    edges: &[Value],
    layout: &LayoutCache,
    scope: &Scope,
    limit: i64,
) -> Value {
    let ids: Vec<String> = nodes
        .iter()
        .map(|node| {
            node.get("id")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string()
        })
        .collect();
    let index: std::collections::HashMap<&str, usize> = ids
        .iter()
        .enumerate()
        .map(|(i, id)| (id.as_str(), i))
        .collect();
    let pairs: Vec<(usize, usize)> = edges
        .iter()
        .filter_map(|edge| {
            let a = *index.get(edge["from"].as_str()?)?;
            let b = *index.get(edge["to"].as_str()?)?;
            (a != b).then_some((a.min(b), a.max(b)))
        })
        .collect();
    let weighted: Vec<(usize, usize, f64)> = pairs.iter().map(|(a, b)| (*a, *b, 1.0)).collect();
    let graph = lattice_search::communities::WeightedGraph::from_edges(ids.len(), &weighted);
    let assignment = lattice_search::communities::leiden(&graph, 1.0);
    let groups_count = assignment.iter().copied().max().map_or(0, |m| m + 1);
    let mut members: Vec<Vec<usize>> = vec![Vec::new(); groups_count];
    for (node, group) in assignment.iter().enumerate() {
        members[*group].push(node);
    }
    let groups: Vec<CommunityGroup> = members
        .into_iter()
        .map(|members| {
            let anchor = members
                .iter()
                .copied()
                .max_by(|a, b| {
                    let degree =
                        |n: usize| pairs.iter().filter(|(x, y)| *x == n || *y == n).count();
                    degree(*a).cmp(&degree(*b)).then_with(|| b.cmp(a))
                })
                .unwrap_or(0);
            let label = nodes
                .get(anchor)
                .and_then(|node| node.get("title"))
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string();
            CommunityGroup {
                id: format!("community:{}", ids.get(anchor).cloned().unwrap_or_default()),
                label,
                members,
            }
        })
        .collect();
    let spatial = layout
        .spatial()
        .layout(scope, limit, ids.len(), &pairs, &groups);
    for (position, node) in nodes.iter_mut().enumerate() {
        node.insert("position3d", json!(spatial.positions[position]));
        node.insert("community_index", json!(spatial.community_of[position]));
        if let Some(group) = spatial.community_of[position] {
            node.insert("community_id", json!(spatial.hulls[group].community_id));
        }
    }
    json!(spatial.hulls)
}

pub fn get_node(conn: &Connection, node_id: &str, scope: &Scope) -> Result<Value, CoreError> {
    let node_id = node_id.trim();
    if node_id.is_empty() {
        return Err(CoreError::InvalidRequest("node_id required".into()));
    }
    let (nodes_table, edges_table) = read_tables(conn);
    let mut statement = conn.prepare(&format!(
        "SELECT id, type, title, summary, metadata_json, updated_at FROM {nodes_table} WHERE id=?"
    ))?;
    let mut rows = statement.query([node_id])?;
    let Some(row) = rows.next()? else {
        return Err(CoreError::InvalidRequest(format!(
            "graph node not found: {node_id}"
        )));
    };
    let mut node = OrderedMap::new();
    node.insert("id", column_json(row, "id")?);
    node.insert("type", column_json(row, "type")?);
    node.insert("title", column_json(row, "title")?);
    node.insert("summary", column_json(row, "summary")?);
    node.insert(
        "metadata",
        Value::Object(safe_loads(
            row.get::<_, Option<String>>("metadata_json")?.as_deref(),
        )),
    );
    node.insert("updated_at", column_json(row, "updated_at")?);
    drop(rows);

    let degree: i64 = conn
        .query_row(
            &format!("SELECT COUNT(*) FROM {edges_table} WHERE from_node=? OR to_node=?"),
            [node_id, node_id],
            |row| row.get(0),
        )
        .unwrap_or(0);
    node.insert("degree", json!(degree));

    let value = serde_json::to_value(node).unwrap_or(Value::Null);
    if scope.allowed_workspaces.is_some()
        && filter_scoped(conn, vec![value.clone()], scope)?.is_empty()
    {
        return Err(CoreError::InvalidRequest(format!(
            "graph node not found: {node_id}"
        )));
    }
    Ok(value)
}

pub fn format_context(matches: &[Value], limit: i64) -> String {
    let take = limit.max(0) as usize;
    matches
        .iter()
        .take(take)
        .map(|item| {
            let metadata = item.get("metadata").and_then(Value::as_object);
            let pick = |key: &str| {
                metadata
                    .and_then(|object| object.get(key))
                    .filter(|value| lattice_search::shape::truthy(value))
                    .map(lattice_search::shape::py_str)
            };
            let source = pick("relative_path")
                .or_else(|| pick("filename"))
                .or_else(|| pick("conversation_id"))
                .or_else(|| pick("source"))
                .unwrap_or_else(|| {
                    item.get("id")
                        .map(lattice_search::shape::py_str)
                        .unwrap_or_else(|| "None".into())
                });
            let summary = lattice_base::pytext::truncate_chars(
                &clean_text(
                    &item
                        .get("summary")
                        .filter(|value| lattice_search::shape::truthy(value))
                        .map(lattice_search::shape::py_str)
                        .unwrap_or_default(),
                ),
                700,
            );
            let node_type = render(item.get("type"));
            let title = render(item.get("title"));
            format!("- [{node_type}] {title} | source={source} | {summary}")
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn render(value: Option<&Value>) -> String {
    match value {
        None | Some(Value::Null) => "None".into(),
        Some(value) => lattice_search::shape::py_str(value),
    }
}

pub fn context_for_query(
    conn: &Connection,
    query: &str,
    limit: i64,
    scope: &Scope,
) -> Result<String, CoreError> {
    let payload = lattice_search::keyword::search(
        conn,
        query,
        limit,
        scope.allowed_workspaces.as_ref(),
        scope.include_legacy_global,
    )?;
    let matches = payload
        .get("matches")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let matches = if scope.allowed_workspaces.is_some() {
        filter_scoped(conn, matches, scope)?
    } else {
        matches
    };
    Ok(format_context(&matches, limit))
}

pub fn stage_view(count: i64, pending: i64) -> Value {
    let count = count.max(0);
    let pending = pending.max(0);
    let status = if pending > 0 {
        "working"
    } else if count > 0 {
        "done"
    } else {
        "waiting"
    };
    let mut view = OrderedMap::new();
    view.insert("count", json!(count));
    view.insert("pending", json!(pending));
    view.insert("status", json!(status));
    serde_json::to_value(view).unwrap_or(Value::Null)
}

pub fn pipeline_payload(conn: &Connection, scope: &Scope, now: f64) -> Result<Value, CoreError> {
    let mut received: Option<i64> = None;
    let mut extracted: Option<i64> = None;
    let mut connected: Option<i64> = None;

    if let Ok(payload) = list_documents(conn, 10_000) {
        let documents = payload
            .get("documents")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        let documents = if scope.allowed_workspaces.is_some() {
            filter_scoped(conn, documents, scope).unwrap_or_default()
        } else {
            documents
        };
        received = Some(documents.len() as i64);
        extracted = Some(
            documents
                .iter()
                .filter(|doc| {
                    doc.get("indexed")
                        .is_some_and(lattice_search::shape::truthy)
                        || doc.get("chunks").and_then(Value::as_i64).unwrap_or(0) > 0
                })
                .count() as i64,
        );
    }

    if let Ok(stats) = stats(conn, scope) {
        if let Some(edges) = stats.get("edges").and_then(Value::as_object) {
            connected = Some(edges.values().filter_map(Value::as_i64).sum());
        }
        if received.is_none() {
            if let Some(nodes) = stats.get("nodes").and_then(Value::as_object) {
                received = Some(
                    nodes
                        .iter()
                        .filter(|(key, _)| key.to_lowercase() != "chunk")
                        .filter_map(|(_, value)| value.as_i64())
                        .sum(),
                );
            }
        }
    }
    let _ = now;

    let mut payload = OrderedMap::new();
    if let Some(value) = received {
        payload.insert("received", json!(value.max(0)));
    }
    if let Some(value) = extracted {
        payload.insert("extracted", json!(value.max(0)));
    }
    if let Some(value) = connected {
        payload.insert("connected", json!(value.max(0)));
    }
    if payload.is_empty() {
        return Ok(serde_json::to_value(payload).unwrap_or(Value::Null));
    }

    let mut stages = OrderedMap::new();
    if let Some(count) = payload.get("received").and_then(Value::as_i64) {
        stages.insert("received", stage_view(count, 0));
    }
    if let Some(count) = payload.get("extracted").and_then(Value::as_i64) {
        let backlog = payload
            .get("received")
            .and_then(Value::as_i64)
            .map(|received| (received - count).max(0))
            .unwrap_or(0);
        stages.insert("extracted", stage_view(count, backlog));
    }
    if let Some(count) = payload.get("connected").and_then(Value::as_i64) {
        stages.insert("connected", stage_view(count, 0));
    }
    payload.insert(
        "stages",
        serde_json::to_value(stages).unwrap_or(Value::Null),
    );
    payload.insert("updated_at", json!(naive_local_iso_seconds()));
    Ok(serde_json::to_value(payload).unwrap_or(Value::Null))
}

pub fn naive_local_iso_seconds() -> String {
    let seconds = crate::routes::naive_local_now().floor() as i64;
    let days = seconds.div_euclid(86_400);
    let time = seconds.rem_euclid(86_400);
    let (year, month, day) = civil_from_days(days);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}",
        time / 3600,
        (time % 3600) / 60,
        time % 60
    )
}

pub fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn graph_view_applies_workspace_scope_before_limit() {
        let mut conn = Connection::open_in_memory().expect("db");
        let txn = conn.transaction().expect("txn");
        lattice_graph_store::graph_write::schema::bootstrap(&txn, "2026-01-01T00:00:00")
            .expect("schema");
        txn.commit().expect("commit");
        for i in 0..5 {
            let id = format!("other-{i}");
            let ts = format!("2026-05-0{}T00:00:00", i + 1);
            conn.execute(
                "INSERT INTO nodes(id, type, title, summary, metadata_json, raw_json, created_at, updated_at) \
                 VALUES (?1, 'Document', ?1, 's', '{\"workspace_id\":\"other\"}', '{}', ?2, ?2)",
                rusqlite::params![id, ts],
            )
            .expect("node");
            conn.execute(
                "INSERT INTO nodes_v2(id, label, type, workspace_id, created_at, updated_at) \
                 VALUES (?1, ?1, 'Document', 'other', ?2, ?2)",
                rusqlite::params![id, ts],
            )
            .expect("node_v2");
        }
        for i in 0..2 {
            let id = format!("team-{i}");
            let ts = format!("2026-01-0{}T00:00:00", i + 1);
            conn.execute(
                "INSERT INTO nodes(id, type, title, summary, metadata_json, raw_json, created_at, updated_at) \
                 VALUES (?1, 'Document', ?1, 's', '{\"workspace_id\":\"team\"}', '{}', ?2, ?2)",
                rusqlite::params![id, ts],
            )
            .expect("node");
            conn.execute(
                "INSERT INTO nodes_v2(id, label, type, workspace_id, created_at, updated_at) \
                 VALUES (?1, ?1, 'Document', 'team', ?2, ?2)",
                rusqlite::params![id, ts],
            )
            .expect("node_v2");
        }

        let scope = Scope::for_workspace("team");
        let view = graph_view(&conn, 2, &scope, 1_780_000_000.0).expect("view");
        let nodes = view["nodes"].as_array().expect("nodes");
        assert_eq!(nodes.len(), 2);
        let ids: Vec<&str> = nodes.iter().filter_map(|n| n["id"].as_str()).collect();
        assert!(ids.contains(&"team-0"));
        assert!(ids.contains(&"team-1"));
    }
}

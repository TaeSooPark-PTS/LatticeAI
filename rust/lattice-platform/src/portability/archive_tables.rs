use std::path::Path;

use base64::engine::general_purpose::STANDARD as B64_STANDARD;
use base64::Engine;
use lattice_base::store::CoreError;
use lattice_graph_store::graph_write::chunk_parents::{clear_chunk_parents, CHUNK_PARENTS_SQL};
use rusqlite::{params, Connection, TransactionBehavior};
use serde_json::{json, Value};

use super::archive_merge::{import_row, MergeReport, MergeScopes};
use super::graph::{export_parents, query_values, table_count};

#[derive(Debug, Clone, Copy, serde::Serialize)]
pub(super) struct LiveTableCounts {
    pub(super) nodes: u64,
    pub(super) edges: u64,
    pub(super) chunks: u64,
    pub(super) vector_embeddings: u64,
    pub(super) ingestion_provenance: u64,
    pub(super) knowledge_sources: u64,
    pub(super) chunk_parents: u64,
    pub(super) nodes_v2: u64,
    pub(super) edges_v2: u64,
}

pub(super) fn verify_post_restore_counts(
    manifest: &Value,
    live: &LiveTableCounts,
) -> Result<(), String> {
    let Some(expected) = manifest.get("counts").and_then(Value::as_object) else {
        return Ok(());
    };
    let check = |label: &str, actual: u64| -> Result<(), String> {
        let Some(exp) = expected.get(label).and_then(Value::as_u64) else {
            return Ok(());
        };
        if actual != exp {
            return Err(format!(
                "Post-restore equivalence check failed for {label}: expected {exp}, found {actual}"
            ));
        }
        Ok(())
    };
    check("nodes", live.nodes)?;
    check("edges", live.edges)?;
    check("chunks", live.chunks)?;
    check("nodes_v2", live.nodes_v2)?;
    check("edges_v2", live.edges_v2)?;
    if expected.contains_key("vector_embeddings") {
        check("vector_embeddings", live.vector_embeddings)?;
    }
    if expected.contains_key("ingestion_provenance") {
        check("ingestion_provenance", live.ingestion_provenance)?;
    }
    if expected.contains_key("knowledge_sources") {
        check("knowledge_sources", live.knowledge_sources)?;
    }
    if expected.contains_key("chunk_parents") {
        check("chunk_parents", live.chunk_parents)?;
    }
    Ok(())
}

pub(super) fn check_sqlite_integrity(path: &Path) -> Result<String, String> {
    if !path.exists() {
        return Err("SQLite database file missing during integrity check.".into());
    }
    let conn = lattice_base::store::open_read_only(path).map_err(|e| e.to_string())?;
    conn.execute_batch("PRAGMA trusted_schema=OFF")
        .map_err(|err| err.to_string())?;
    let status: String = conn
        .query_row("PRAGMA integrity_check", [], |row| row.get(0))
        .map_err(|e| format!("PRAGMA integrity_check failed: {e}"))?;
    if !status.eq_ignore_ascii_case("ok") {
        return Err(format!("SQLite integrity check failed: {status}"));
    }
    Ok(status)
}

pub(super) fn query_live_counts(path: &Path) -> Result<LiveTableCounts, String> {
    let conn = lattice_base::store::open_read_only(path).map_err(|e| e.to_string())?;
    Ok(LiveTableCounts {
        nodes: table_count(&conn, "nodes"),
        edges: table_count(&conn, "edges"),
        chunks: table_count(&conn, "chunks"),
        vector_embeddings: table_count(&conn, "vector_embeddings"),
        ingestion_provenance: table_count(&conn, "ingestion_provenance"),
        knowledge_sources: table_count(&conn, "knowledge_sources"),
        chunk_parents: table_count(&conn, "chunk_parents"),
        nodes_v2: table_count(&conn, "nodes_v2"),
        edges_v2: table_count(&conn, "edges_v2"),
    })
}

pub(super) fn export_full_tables(path: &Path) -> Value {
    if !path.exists() {
        return json!({
            "nodes": [],
            "edges": [],
            "chunks": [],
            "knowledge_sources": [],
            "vector_embeddings": [],
            "ingestion_provenance": [],
            "nodes_v2": [],
            "edges_v2": [],
        });
    }
    let Ok(conn) = lattice_base::store::open_read_only(path) else {
        return json!({});
    };
    let nodes = query_values(
        &conn,
        "SELECT id, type, title, summary, metadata_json, raw_json, created_at, updated_at FROM nodes",
        |row| {
            Ok(json!({
                "id": row.get::<_, String>(0)?,
                "type": row.get::<_, String>(1)?,
                "title": row.get::<_, String>(2).unwrap_or_default(),
                "summary": row.get::<_, Option<String>>(3)?,
                "metadata_json": row.get::<_, String>(4).unwrap_or_else(|_| "{}".into()),
                "raw_json": row.get::<_, String>(5).unwrap_or_else(|_| "{}".into()),
                "created_at": row.get::<_, String>(6).unwrap_or_default(),
                "updated_at": row.get::<_, String>(7).unwrap_or_default(),
            }))
        },
    );
    let edges = query_values(
        &conn,
        "SELECT id, from_node, to_node, type, weight, metadata_json, created_at FROM edges",
        |row| {
            Ok(json!({
                "id": row.get::<_, String>(0)?,
                "from_node": row.get::<_, String>(1).unwrap_or_default(),
                "to_node": row.get::<_, String>(2).unwrap_or_default(),
                "type": row.get::<_, String>(3).unwrap_or_default(),
                "weight": row.get::<_, f64>(4).unwrap_or(1.0),
                "metadata_json": row.get::<_, String>(5).unwrap_or_else(|_| "{}".into()),
                "created_at": row.get::<_, String>(6).unwrap_or_default(),
            }))
        },
    );
    let chunks = query_values(
        &conn,
        "SELECT id, source_node, text, metadata_json, created_at FROM chunks",
        |row| {
            Ok(json!({
                "id": row.get::<_, String>(0)?,
                "source_node": row.get::<_, String>(1).unwrap_or_default(),
                "text": row.get::<_, String>(2).unwrap_or_default(),
                "metadata_json": row.get::<_, String>(3).unwrap_or_else(|_| "{}".into()),
                "created_at": row.get::<_, String>(4).unwrap_or_default(),
            }))
        },
    );
    let knowledge_sources = query_values(
        &conn,
        "SELECT id, root_path, os_type, drive_id, label, status, include_ocr, watch_enabled, consent_json, created_at, updated_at, last_scanned_at FROM knowledge_sources",
        |row| {
            Ok(json!({
                "id": row.get::<_, String>(0)?,
                "root_path": row.get::<_, String>(1)?,
                "os_type": row.get::<_, String>(2)?,
                "drive_id": row.get::<_, Option<String>>(3)?,
                "label": row.get::<_, Option<String>>(4)?,
                "status": row.get::<_, String>(5)?,
                "include_ocr": row.get::<_, i64>(6).unwrap_or(0),
                "watch_enabled": row.get::<_, i64>(7).unwrap_or(0),
                "consent_json": row.get::<_, String>(8).unwrap_or_else(|_| "{}".into()),
                "created_at": row.get::<_, String>(9)?,
                "updated_at": row.get::<_, String>(10)?,
                "last_scanned_at": row.get::<_, Option<String>>(11)?,
            }))
        },
    );
    let vector_embeddings = query_values(
        &conn,
        "SELECT item_id, item_type, source_node, text_hash, embedding, embedding_dim, embedding_model, metadata_json, indexed_at FROM vector_embeddings",
        |row| {
            let blob: Vec<u8> = row.get(4).unwrap_or_default();
            Ok(json!({
                "item_id": row.get::<_, String>(0)?,
                "item_type": row.get::<_, String>(1)?,
                "source_node": row.get::<_, String>(2)?,
                "text_hash": row.get::<_, String>(3)?,
                "embedding_b64": B64_STANDARD.encode(&blob),
                "embedding_dim": row.get::<_, i64>(5)?,
                "embedding_model": row.get::<_, String>(6)?,
                "metadata_json": row.get::<_, String>(7).unwrap_or_else(|_| "{}".into()),
                "indexed_at": row.get::<_, String>(8)?,
            }))
        },
    );
    let ingestion_provenance = query_values(
        &conn,
        "SELECT id, node_id, source_type, source_uri, content_hash, title, pipeline, owner, workspace_id, captured_at, modified_at, embedded, linked, duplicate, agent_used, chunk_count, permissions_json, metadata_json, created_at FROM ingestion_provenance",
        |row| {
            Ok(json!({
                "id": row.get::<_, String>(0)?,
                "node_id": row.get::<_, String>(1)?,
                "source_type": row.get::<_, String>(2)?,
                "source_uri": row.get::<_, Option<String>>(3)?,
                "content_hash": row.get::<_, Option<String>>(4)?,
                "title": row.get::<_, Option<String>>(5)?,
                "pipeline": row.get::<_, String>(6)?,
                "owner": row.get::<_, Option<String>>(7)?,
                "workspace_id": row.get::<_, Option<String>>(8)?,
                "captured_at": row.get::<_, Option<String>>(9)?,
                "modified_at": row.get::<_, Option<String>>(10)?,
                "embedded": row.get::<_, i64>(11).unwrap_or(0),
                "linked": row.get::<_, i64>(12).unwrap_or(0),
                "duplicate": row.get::<_, i64>(13).unwrap_or(0),
                "agent_used": row.get::<_, Option<String>>(14)?,
                "chunk_count": row.get::<_, i64>(15).unwrap_or(0),
                "permissions_json": row.get::<_, String>(16).unwrap_or_else(|_| "{}".into()),
                "metadata_json": row.get::<_, String>(17).unwrap_or_else(|_| "{}".into()),
                "created_at": row.get::<_, String>(18)?,
            }))
        },
    );
    let nodes_v2 = query_values(
        &conn,
        "SELECT id, type, legacy_type, label, summary, attrs, embedding, owner_id, workspace_id, visibility, superseded_by, valid_from, valid_to, created_at, updated_at, style, tone, importance_score, last_used FROM nodes_v2",
        |row| {
            let emb: Option<Vec<u8>> = row.get(6).ok().flatten();
            Ok(json!({
                "id": row.get::<_, String>(0)?,
                "type": row.get::<_, String>(1)?,
                "legacy_type": row.get::<_, Option<String>>(2)?,
                "label": row.get::<_, String>(3)?,
                "summary": row.get::<_, Option<String>>(4)?,
                "attrs": row.get::<_, String>(5).unwrap_or_else(|_| "{}".into()),
                "embedding_b64": emb.map(|b| B64_STANDARD.encode(&b)),
                "owner_id": row.get::<_, Option<String>>(7)?,
                "workspace_id": row.get::<_, Option<String>>(8)?,
                "visibility": row.get::<_, String>(9).unwrap_or_else(|_| "private".into()),
                "superseded_by": row.get::<_, Option<String>>(10)?,
                "valid_from": row.get::<_, Option<String>>(11)?,
                "valid_to": row.get::<_, Option<String>>(12)?,
                "created_at": row.get::<_, String>(13)?,
                "updated_at": row.get::<_, String>(14)?,
                "style": row.get::<_, Option<String>>(15)?,
                "tone": row.get::<_, Option<String>>(16)?,
                "importance_score": row.get::<_, f64>(17).unwrap_or(0.0),
                "last_used": row.get::<_, Option<String>>(18)?,
            }))
        },
    );
    let edges_v2 = query_values(
        &conn,
        "SELECT id, source, target, type, legacy_type, weight, confidence, evidence, metadata, created_by, created_at, valid_from, valid_to, superseded_by FROM edges_v2",
        |row| {
            Ok(json!({
                "id": row.get::<_, String>(0)?,
                "source": row.get::<_, String>(1)?,
                "target": row.get::<_, String>(2)?,
                "type": row.get::<_, String>(3)?,
                "legacy_type": row.get::<_, String>(4).unwrap_or_default(),
                "weight": row.get::<_, f64>(5).unwrap_or(1.0),
                "confidence": row.get::<_, f64>(6).unwrap_or(1.0),
                "evidence": row.get::<_, String>(7).unwrap_or_else(|_| "[]".into()),
                "metadata": row.get::<_, String>(8).unwrap_or_else(|_| "{}".into()),
                "created_by": row.get::<_, String>(9).unwrap_or_else(|_| "user".into()),
                "created_at": row.get::<_, String>(10)?,
                "valid_from": row.get::<_, Option<String>>(11)?,
                "valid_to": row.get::<_, Option<String>>(12)?,
                "superseded_by": row.get::<_, Option<String>>(13)?,
            }))
        },
    );

    let mut payload = json!({
        "nodes": nodes,
        "edges": edges,
        "chunks": chunks,
        "knowledge_sources": knowledge_sources,
        "vector_embeddings": vector_embeddings,
        "ingestion_provenance": ingestion_provenance,
        "nodes_v2": nodes_v2,
        "edges_v2": edges_v2,
    });
    let parents = export_parents(path);
    if !parents.is_empty() {
        payload["chunk_parents"] = Value::Array(parents);
    }
    payload
}

pub(super) fn export_counts_json(export_payload: &Value, blob_count: usize) -> Value {
    let len = |k: &str| {
        export_payload
            .get(k)
            .and_then(Value::as_array)
            .map(|a| a.len())
            .unwrap_or(0)
    };
    let vectors = len("vector_embeddings");
    let provenance = len("ingestion_provenance");
    let mut counts = json!({
        "nodes": len("nodes"),
        "edges": len("edges"),
        "chunks": len("chunks"),
        "vectors": vectors,
        "vector_embeddings": vectors,
        "provenance": provenance,
        "ingestion_provenance": provenance,
        "knowledge_sources": len("knowledge_sources"),
        "nodes_v2": len("nodes_v2"),
        "edges_v2": len("edges_v2"),
        "blobs": blob_count,
    });
    if len("chunk_parents") > 0 {
        counts["chunk_parents"] = json!(len("chunk_parents"));
    }
    counts
}

pub(super) fn restore_tables_transactionally(
    conn: &mut Connection,
    data: &Value,
    clear_existing: bool,
) -> Result<MergeReport, CoreError> {
    if !data.is_object()
        || [
            "nodes",
            "edges",
            "chunks",
            "chunk_parents",
            "knowledge_sources",
            "vector_embeddings",
            "ingestion_provenance",
            "nodes_v2",
            "edges_v2",
        ]
        .iter()
        .any(|key| data.get(key).is_some_and(|value| !value.is_array()))
    {
        return Err(CoreError::InvalidRequest(
            "Corrupt graph_export.json tables.".into(),
        ));
    }
    let txn = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let scopes = if clear_existing {
        None
    } else {
        Some(MergeScopes::new(&txn, data)?)
    };
    let mut report = MergeReport::default();
    if clear_existing {
        clear_chunk_parents(&txn)?;
        for tbl in [
            "vector_embeddings",
            "chunks",
            "edges",
            "ingestion_provenance",
            "knowledge_sources",
            "nodes",
            "edges_v2",
            "nodes_v2",
        ] {
            txn.execute(&format!("DELETE FROM {tbl}"), [])?;
        }
    }
    for row in array_rows(data, "nodes") {
        let id = str_col(row, "id");
        let tally = report.tally("nodes");
        if scopes
            .as_ref()
            .is_some_and(|scopes| !scopes.permits_node(&id))
        {
            tally.conflicts.push(id);
            continue;
        }
        import_row(
            &txn,
            tally,
            "nodes",
            "id, type, title, summary, metadata_json, raw_json, created_at, updated_at",
            &id,
            params![
                str_col(row, "id"),
                str_col(row, "type"),
                str_col(row, "title"),
                opt_str_col(row, "summary"),
                str_col_or(row, "metadata_json", "{}"),
                str_col_or(row, "raw_json", "{}"),
                str_col(row, "created_at"),
                str_col(row, "updated_at"),
            ],
        )?;
    }
    for row in array_rows(data, "nodes_v2") {
        let emb = row
            .get("embedding_b64")
            .and_then(Value::as_str)
            .and_then(|s| B64_STANDARD.decode(s).ok());
        let id = str_col(row, "id");
        let tally = report.tally("nodes_v2");
        if let Some(scopes) = &scopes {
            let crosses_scope = opt_str_col(row, "superseded_by").is_some()
                && !scopes.permits_binding(&txn, row, &["id", "superseded_by"])?;
            if !scopes.permits_node(&id) || crosses_scope {
                tally.conflicts.push(id);
                continue;
            }
        }
        import_row(
                    &txn, tally, "nodes_v2",
                    "id, type, legacy_type, label, summary, attrs, embedding, owner_id, workspace_id, visibility, superseded_by, valid_from, valid_to, created_at, updated_at, style, tone, importance_score, last_used",
                    &id,
                    params![
                        str_col(row, "id"),
                        str_col(row, "type"),
                        opt_str_col(row, "legacy_type"),
                        str_col(row, "label"),
                        opt_str_col(row, "summary"),
                        str_col_or(row, "attrs", "{}"),
                        emb,
                        opt_str_col(row, "owner_id"),
                        opt_str_col(row, "workspace_id"),
                        str_col_or(row, "visibility", "private"),
                        opt_str_col(row, "superseded_by"),
                        opt_str_col(row, "valid_from"),
                        opt_str_col(row, "valid_to"),
                        str_col(row, "created_at"),
                        str_col(row, "updated_at"),
                        opt_str_col(row, "style"),
                        opt_str_col(row, "tone"),
                        row.get("importance_score").and_then(Value::as_f64).unwrap_or(0.0),
                        opt_str_col(row, "last_used"),
                    ],
                )?;
    }
    for row in array_rows(data, "edges") {
        let id = str_col(row, "id");
        let tally = report.tally("edges");
        if let Some(scopes) = &scopes {
            if !scopes.permits_binding(&txn, row, &["from_node", "to_node"])? {
                tally.conflicts.push(id);
                continue;
            }
        }
        import_row(
            &txn,
            tally,
            "edges",
            "id, from_node, to_node, type, weight, metadata_json, created_at",
            &id,
            params![
                str_col(row, "id"),
                str_col(row, "from_node"),
                str_col(row, "to_node"),
                str_col(row, "type"),
                row.get("weight").and_then(Value::as_f64).unwrap_or(1.0),
                str_col_or(row, "metadata_json", "{}"),
                str_col(row, "created_at"),
            ],
        )?;
    }
    if !array_rows(data, "chunk_parents").is_empty() {
        txn.execute_batch(CHUNK_PARENTS_SQL)?;
    }
    for row in array_rows(data, "chunk_parents") {
        let metadata = str_col(row, "metadata_json");
        let metadata = if serde_json::from_str::<Value>(&metadata).is_ok() {
            metadata
        } else {
            "{}".into()
        };
        let id = str_col(row, "id");
        let tally = report.tally("chunk_parents");
        if let Some(scopes) = &scopes {
            if !scopes.permits_binding(&txn, row, &["source_node"])? {
                tally.conflicts.push(id);
                continue;
            }
        }
        import_row(
            &txn,
            tally,
            "chunk_parents",
            "id, source_node, parent_index, text, metadata_json, created_at",
            &id,
            params![
                id,
                str_col(row, "source_node"),
                row.get("parent_index").and_then(Value::as_i64).unwrap_or(0),
                str_col(row, "text"),
                metadata,
                str_col(row, "created_at"),
            ],
        )?;
    }
    for row in array_rows(data, "chunks") {
        let id = str_col(row, "id");
        let tally = report.tally("chunks");
        if let Some(scopes) = &scopes {
            if !scopes.permits_binding(&txn, row, &["source_node"])?
                || !super::archive_merge::permits_parent(&txn, row)?
            {
                tally.conflicts.push(id);
                continue;
            }
        }
        import_row(
            &txn,
            tally,
            "chunks",
            "id, source_node, text, metadata_json, created_at",
            &id,
            params![
                str_col(row, "id"),
                str_col(row, "source_node"),
                str_col(row, "text"),
                str_col_or(row, "metadata_json", "{}"),
                str_col(row, "created_at"),
            ],
        )?;
    }
    for row in array_rows(data, "knowledge_sources") {
        let id = str_col(row, "id");
        let tally = report.tally("knowledge_sources");
        let status = if clear_existing {
            str_col(row, "status")
        } else {
            "pending".to_string()
        };
        let watch_enabled = if clear_existing {
            row.get("watch_enabled")
                .and_then(Value::as_i64)
                .unwrap_or(0)
        } else {
            0
        };
        let consent_json = if clear_existing {
            str_col_or(row, "consent_json", "{}")
        } else {
            "{}".to_string()
        };
        import_row(
            &txn,
            tally,
            "knowledge_sources",
            "id, root_path, os_type, drive_id, label, status, include_ocr, watch_enabled, consent_json, created_at, updated_at, last_scanned_at",
            &id,
            params![
                str_col(row, "id"),
                str_col(row, "root_path"),
                str_col(row, "os_type"),
                opt_str_col(row, "drive_id"),
                opt_str_col(row, "label"),
                status,
                row.get("include_ocr").and_then(Value::as_i64).unwrap_or(0),
                watch_enabled,
                consent_json,
                str_col(row, "created_at"),
                str_col(row, "updated_at"),
                opt_str_col(row, "last_scanned_at"),
            ],
        )?;
    }
    for row in array_rows(data, "vector_embeddings") {
        let blob = row
            .get("embedding_b64")
            .and_then(Value::as_str)
            .and_then(|s| B64_STANDARD.decode(s).ok())
            .unwrap_or_default();
        let id = str_col(row, "item_id");
        let tally = report.tally("vector_embeddings");
        if let Some(scopes) = &scopes {
            if !scopes.permits_binding(&txn, row, &["source_node"])?
                || !scopes.permits_node(&id)
                || !super::archive_merge::permits_vector_item(&txn, row)?
            {
                tally.conflicts.push(id);
                continue;
            }
        }
        import_row(
                    &txn, tally, "vector_embeddings",
                    "item_id, item_type, source_node, text_hash, embedding, embedding_dim, embedding_model, metadata_json, indexed_at",
                    &id,
                    params![
                        str_col(row, "item_id"),
                        str_col(row, "item_type"),
                        str_col(row, "source_node"),
                        str_col(row, "text_hash"),
                        blob,
                        row.get("embedding_dim").and_then(Value::as_i64).unwrap_or(0),
                        str_col(row, "embedding_model"),
                        str_col_or(row, "metadata_json", "{}"),
                        str_col(row, "indexed_at"),
                    ],
                )?;
    }
    for row in array_rows(data, "ingestion_provenance") {
        let id = str_col(row, "id");
        let tally = report.tally("ingestion_provenance");
        if let Some(scopes) = &scopes {
            if !scopes.permits_binding(&txn, row, &["node_id"])? {
                tally.conflicts.push(id);
                continue;
            }
        }
        import_row(
                    &txn, tally, "ingestion_provenance",
                    "id, node_id, source_type, source_uri, content_hash, title, pipeline, owner, workspace_id, captured_at, modified_at, embedded, linked, duplicate, agent_used, chunk_count, permissions_json, metadata_json, created_at",
                    &id,
                    params![
                        str_col(row, "id"),
                        str_col(row, "node_id"),
                        str_col(row, "source_type"),
                        opt_str_col(row, "source_uri"),
                        opt_str_col(row, "content_hash"),
                        opt_str_col(row, "title"),
                        str_col(row, "pipeline"),
                        opt_str_col(row, "owner"),
                        opt_str_col(row, "workspace_id"),
                        opt_str_col(row, "captured_at"),
                        opt_str_col(row, "modified_at"),
                        row.get("embedded").and_then(Value::as_i64).unwrap_or(0),
                        row.get("linked").and_then(Value::as_i64).unwrap_or(0),
                        row.get("duplicate").and_then(Value::as_i64).unwrap_or(0),
                        opt_str_col(row, "agent_used"),
                        row.get("chunk_count").and_then(Value::as_i64).unwrap_or(0),
                        str_col_or(row, "permissions_json", "{}"),
                        str_col_or(row, "metadata_json", "{}"),
                        str_col(row, "created_at"),
                    ],
                )?;
    }
    for row in array_rows(data, "edges_v2") {
        let id = str_col(row, "id");
        let tally = report.tally("edges_v2");
        if let Some(scopes) = &scopes {
            if !scopes.permits_binding(&txn, row, &["source", "target"])? {
                tally.conflicts.push(id);
                continue;
            }
        }
        import_row(
                    &txn, tally, "edges_v2",
                    "id, source, target, type, legacy_type, weight, confidence, evidence, metadata, created_by, created_at, valid_from, valid_to, superseded_by",
                    &id,
                    params![
                        str_col(row, "id"),
                        str_col(row, "source"),
                        str_col(row, "target"),
                        str_col(row, "type"),
                        str_col(row, "legacy_type"),
                        row.get("weight").and_then(Value::as_f64).unwrap_or(1.0),
                        row.get("confidence").and_then(Value::as_f64).unwrap_or(1.0),
                        str_col_or(row, "evidence", "[]"),
                        str_col_or(row, "metadata", "{}"),
                        str_col_or(row, "created_by", "user"),
                        str_col(row, "created_at"),
                        opt_str_col(row, "valid_from"),
                        opt_str_col(row, "valid_to"),
                        opt_str_col(row, "superseded_by"),
                    ],
                )?;
    }
    txn.commit()?;
    report.summarize();
    if clear_existing && report.conflicts != 0 {
        return Err(CoreError::InvalidRequest(
            "Replacement contains conflicting rows.".into(),
        ));
    }
    Ok(report)
}

pub(super) fn array_rows<'a>(val: &'a Value, key: &str) -> &'a [Value] {
    val.get(key)
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[])
}

pub(super) fn str_col(row: &Value, key: &str) -> String {
    row.get(key)
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string()
}

fn str_col_or(row: &Value, key: &str, default: &str) -> String {
    row.get(key)
        .and_then(Value::as_str)
        .unwrap_or(default)
        .to_string()
}

pub(super) fn opt_str_col(row: &Value, key: &str) -> Option<String> {
    row.get(key).and_then(Value::as_str).map(str::to_string)
}

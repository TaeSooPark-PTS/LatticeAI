use super::merge::node_effective_workspace;

use super::*;

pub fn rollback_entity_merge(
    conn: &mut Connection,
    merge_id: &str,
    add_do_not_merge: bool,
) -> Result<EntityMergeAuditRecord, CoreError> {
    rollback_entity_merge_inner(conn, None, merge_id, add_do_not_merge)
}

pub fn rollback_entity_merge_in_workspace(
    conn: &mut Connection,
    workspace_id: &str,
    merge_id: &str,
    add_do_not_merge: bool,
) -> Result<EntityMergeAuditRecord, CoreError> {
    let ws = workspace_id.trim();
    if ws.is_empty() {
        return Err(CoreError::InvalidRequest(
            "workspace_id is required for entity merge rollback".to_string(),
        ));
    }
    rollback_entity_merge_inner(conn, Some(ws), merge_id, add_do_not_merge)
}

pub fn list_entity_merges(
    conn: &Connection,
    workspace_id: &str,
) -> Result<Vec<EntityMergeAuditRecord>, CoreError> {
    ensure_entity_resolution_tables(conn)?;
    let ws = workspace_id.trim();
    let mut stmt = conn.prepare(
        "SELECT merge_id, workspace_id, canonical_id, duplicate_id, actor, rationale,
                signals_json, migrated_edges_json, created_at, rolled_back_at
         FROM entity_merge_audit
         WHERE workspace_id = ?1
         ORDER BY created_at DESC
         LIMIT 100",
    )?;
    let rows = stmt
        .query_map(params![ws], |r| {
            let signals_raw: String = r.get(6)?;
            let migrated_raw: String = r.get(7)?;
            Ok(EntityMergeAuditRecord {
                merge_id: r.get(0)?,
                workspace_id: r.get(1)?,
                canonical_id: r.get(2)?,
                duplicate_id: r.get(3)?,
                actor: r.get(4)?,
                rationale: r.get(5)?,
                signals: serde_json::from_str(&signals_raw).unwrap_or_else(|_| json!({})),
                migrated_edges: serde_json::from_str(&migrated_raw).unwrap_or_default(),
                created_at: r.get(8)?,
                rolled_back_at: r.get(9)?,
            })
        })?
        .filter_map(Result::ok)
        .collect();
    Ok(rows)
}

fn rollback_entity_merge_inner(
    conn: &mut Connection,
    expected_workspace: Option<&str>,
    merge_id: &str,
    add_do_not_merge: bool,
) -> Result<EntityMergeAuditRecord, CoreError> {
    ensure_entity_resolution_tables(conn)?;
    struct AuditRow {
        workspace_id: String,
        canonical_id: String,
        duplicate_id: String,
        actor: String,
        rationale: String,
        signals_json: String,
        migrated_json: String,
        created_at: String,
        existing_rb: Option<String>,
    }
    let rec: Option<AuditRow> = conn
        .query_row(
            "SELECT workspace_id, canonical_id, duplicate_id, actor, rationale,
                    signals_json, migrated_edges_json, created_at, rolled_back_at
             FROM entity_merge_audit WHERE merge_id = ?1",
            params![merge_id],
            |r| {
                Ok(AuditRow {
                    workspace_id: r.get(0)?,
                    canonical_id: r.get(1)?,
                    duplicate_id: r.get(2)?,
                    actor: r.get(3)?,
                    rationale: r.get(4)?,
                    signals_json: r.get(5)?,
                    migrated_json: r.get(6)?,
                    created_at: r.get(7)?,
                    existing_rb: r.get(8)?,
                })
            },
        )
        .optional()?;
    let Some(AuditRow {
        workspace_id,
        canonical_id,
        duplicate_id,
        actor,
        rationale,
        signals_json,
        migrated_json,
        created_at,
        existing_rb,
    }) = rec
    else {
        return Err(CoreError::InvalidRequest(format!(
            "unknown merge_id: {merge_id}"
        )));
    };
    if let Some(expected_ws) = expected_workspace {
        if workspace_id.trim() != expected_ws {
            return Err(CoreError::InvalidRequest(format!(
                "cross-workspace rollback forbidden: merge {merge_id} does not belong to workspace {expected_ws}"
            )));
        }
        let ws_a = node_effective_workspace(conn, &canonical_id)?;
        let ws_b = node_effective_workspace(conn, &duplicate_id)?;
        if ws_a != expected_ws || ws_b != expected_ws {
            return Err(CoreError::InvalidRequest(format!(
                "cross-workspace rollback forbidden: target nodes do not belong to workspace {expected_ws}"
            )));
        }
    }
    if existing_rb.is_some() {
        return Err(CoreError::InvalidRequest(format!(
            "merge {merge_id} was already rolled back"
        )));
    }
    let migrated: Vec<MigratedEdgeSnapshot> =
        serde_json::from_str(&migrated_json).unwrap_or_default();
    let now = utc_now_iso();
    crate::graph_write::seal::register_graph_writer_functions(conn)?;
    let tx = conn.transaction()?;

    for snap in &migrated {
        tx.execute(
            "UPDATE edges SET from_node = ?1, to_node = ?2 WHERE id = ?3",
            params![snap.original_from, snap.original_to, snap.edge_id],
        )?;
    }
    tx.execute(
        "DELETE FROM edges WHERE id = ?1",
        params![format!("er_same_as:{duplicate_id}->{canonical_id}")],
    )?;
    tx.execute(
        "DELETE FROM entity_aliases WHERE source = ?1",
        params![merge_id],
    )?;
    if add_do_not_merge {
        let (a, b) = if canonical_id <= duplicate_id {
            (&canonical_id, &duplicate_id)
        } else {
            (&duplicate_id, &canonical_id)
        };
        tx.execute(
            "INSERT INTO entity_do_not_merge(node_a, node_b, workspace_id, reason, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT(node_a, node_b) DO UPDATE SET workspace_id = excluded.workspace_id,
                 reason = excluded.reason, created_at = excluded.created_at",
            params![
                a,
                b,
                workspace_id,
                format!("rolled back merge {merge_id}"),
                now
            ],
        )?;
    }
    tx.execute(
        "UPDATE entity_merge_audit SET rolled_back_at = ?2 WHERE merge_id = ?1",
        params![merge_id, now],
    )?;
    crate::graph_write::seal::touch_graph(&tx, "edges", Some(&workspace_id), false)?;
    tx.commit()?;

    Ok(EntityMergeAuditRecord {
        merge_id: merge_id.to_string(),
        workspace_id,
        canonical_id,
        duplicate_id,
        actor,
        rationale,
        signals: serde_json::from_str(&signals_json).unwrap_or_else(|_| json!({})),
        migrated_edges: migrated,
        created_at,
        rolled_back_at: Some(now),
    })
}

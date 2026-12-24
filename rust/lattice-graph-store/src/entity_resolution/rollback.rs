use super::merge::{node_effective_workspace, titles};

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
        "SELECT m.merge_id, m.workspace_id, m.canonical_id, m.duplicate_id, m.actor, m.rationale,
                m.signals_json, m.migrated_edges_json, m.created_at, m.rolled_back_at,
                COALESCE(c.title, m.canonical_id), COALESCE(d.title, m.duplicate_id)
         FROM entity_merge_audit m
         LEFT JOIN nodes c ON c.id = m.canonical_id
         LEFT JOIN nodes d ON d.id = m.duplicate_id
         WHERE m.workspace_id = ?1
         ORDER BY m.created_at DESC, m.rowid DESC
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
                canonical_title: r.get(10)?,
                duplicate_title: r.get(11)?,
                actor: r.get(4)?,
                rationale: r.get(5)?,
                signals: serde_json::from_str(&signals_raw).unwrap_or_else(|_| json!({})),
                migrated_edges: serde_json::from_str(&migrated_raw).unwrap_or_default(),
                created_at: r.get(8)?,
                rolled_back_at: r.get(9)?,
            })
        })?
        .collect::<Result<_, _>>()?;
    Ok(rows)
}

/// Whether a merge after this one, still in force, moved a relationship this one had moved. Undoing
/// this one first would tear that relationship away from the later merge.
fn moved_on_by_a_later_merge(
    conn: &Connection,
    position: i64,
    moved: &[MigratedEdgeSnapshot],
) -> Result<bool, CoreError> {
    let mine: BTreeSet<(&str, &str)> = moved
        .iter()
        .map(|edge| (edge.layer.as_str(), edge.edge_id.as_str()))
        .collect();
    let mut statement = conn.prepare(
        "SELECT migrated_edges_json FROM entity_merge_audit
         WHERE rowid > ?1 AND rolled_back_at IS NULL",
    )?;
    for raw in statement.query_map(params![position], |row| row.get::<_, String>(0))? {
        let later: Vec<MigratedEdgeSnapshot> =
            serde_json::from_str(&raw?).map_err(|error| CoreError::Runtime(error.to_string()))?;
        if later
            .iter()
            .any(|edge| mine.contains(&(edge.layer.as_str(), edge.edge_id.as_str())))
        {
            return Ok(true);
        }
    }
    Ok(false)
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
        earlier_link: Option<String>,
        position: i64,
    }
    let rec: Option<AuditRow> = conn
        .query_row(
            "SELECT workspace_id, canonical_id, duplicate_id, actor, rationale,
                    signals_json, migrated_edges_json, created_at, rolled_back_at,
                    earlier_link_json, rowid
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
                    earlier_link: r.get(9)?,
                    position: r.get(10)?,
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
        earlier_link,
        position,
    }) = rec
    else {
        return Err(CoreError::InvalidRequest("entity.merge_not_found".into()));
    };
    if let Some(expected_ws) = expected_workspace {
        if workspace_id.trim() != expected_ws {
            return Err(CoreError::InvalidRequest("entity.other_workspace".into()));
        }
        let ws_a = node_effective_workspace(conn, &canonical_id)?;
        let ws_b = node_effective_workspace(conn, &duplicate_id)?;
        if ws_a != expected_ws || ws_b != expected_ws {
            return Err(CoreError::InvalidRequest("entity.other_workspace".into()));
        }
    }
    if existing_rb.is_some() {
        return Err(CoreError::InvalidRequest("entity.undone_already".into()));
    }
    let migrated: Vec<MigratedEdgeSnapshot> = serde_json::from_str(&migrated_json)
        .map_err(|error| CoreError::Runtime(error.to_string()))?;
    if moved_on_by_a_later_merge(conn, position, &migrated)? {
        return Err(CoreError::InvalidRequest("entity.later_merge".into()));
    }
    let now = utc_now_iso();
    crate::graph_write::seal::register_graph_writer_functions(conn)?;
    let tx = conn.transaction()?;

    relink::restore_edges(&tx, &migrated, &duplicate_id, &canonical_id)?;
    relink::unlink_same(&tx, &duplicate_id, &canonical_id, earlier_link.as_deref())?;
    tx.execute(
        "DELETE FROM entity_aliases WHERE source = ?1",
        params![merge_id],
    )?;
    if add_do_not_merge {
        separation::keep_apart(
            &tx,
            &workspace_id,
            &canonical_id,
            &duplicate_id,
            &format!("rolled back merge {merge_id}"),
            &now,
        )?;
    }
    tx.execute(
        "UPDATE entity_merge_audit SET rolled_back_at = ?2 WHERE merge_id = ?1",
        params![merge_id, now],
    )?;
    crate::graph_write::seal::touch_graph(&tx, "edges", Some(&workspace_id), false)?;
    tx.commit()?;

    let (canonical_title, duplicate_title) = titles(conn, &canonical_id, &duplicate_id)?;
    Ok(EntityMergeAuditRecord {
        merge_id: merge_id.to_string(),
        workspace_id,
        canonical_id,
        duplicate_id,
        canonical_title,
        duplicate_title,
        actor,
        rationale,
        signals: serde_json::from_str(&signals_json).unwrap_or_else(|_| json!({})),
        migrated_edges: migrated,
        created_at,
        rolled_back_at: Some(now),
    })
}

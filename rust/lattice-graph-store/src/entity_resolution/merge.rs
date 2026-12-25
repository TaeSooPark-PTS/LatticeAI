use super::separation::check_pair;
use super::*;
use lattice_base::runtime::sha256_text;

pub(super) fn node_effective_workspace(
    conn: &Connection,
    node_id: &str,
) -> Result<String, CoreError> {
    let row: Option<(Option<String>, Option<String>)> = conn
        .query_row(
            "SELECT v.workspace_id, json_extract(n.metadata_json, '$.workspace_id')
             FROM nodes n LEFT JOIN nodes_v2 v ON v.id = n.id
             WHERE n.id = ?1",
            params![node_id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    let Some((v_ws, m_ws)) = row else {
        return Err(CoreError::InvalidRequest("entity.not_found".into()));
    };
    Ok(v_ws
        .or(m_ws)
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "personal".to_string()))
}

pub(super) fn titles(
    conn: &Connection,
    canonical_id: &str,
    duplicate_id: &str,
) -> Result<(String, String), CoreError> {
    let title = |id: &str| -> Result<String, CoreError> {
        Ok(conn
            .query_row(
                "SELECT title FROM nodes WHERE id = ?1",
                params![id],
                |row| row.get(0),
            )
            .optional()?
            .unwrap_or_else(|| id.to_string()))
    };
    Ok((title(canonical_id)?, title(duplicate_id)?))
}

/// Moves the relationships of the duplicate to the canonical entity and records exactly what
/// moved, so that the merge can be undone. A pair that a person rejected is refused.
pub fn execute_audited_entity_merge(
    conn: &mut Connection,
    workspace_id: &str,
    canonical_id: &str,
    duplicate_id: &str,
    actor: &str,
    rationale: &str,
    signals: Value,
) -> Result<EntityMergeAuditRecord, CoreError> {
    ensure_entity_resolution_tables(conn)?;
    check_pair(conn, workspace_id, canonical_id, duplicate_id)?;
    let separations = Separations::load(conn)?;
    if separations.is_merged_away(canonical_id) || separations.is_merged_away(duplicate_id) {
        return Err(CoreError::InvalidRequest("entity.merged_already".into()));
    }
    if separations.keeps_apart(canonical_id, duplicate_id) {
        return Err(CoreError::InvalidRequest("entity.rejected_before".into()));
    }

    let now = utc_now_iso();
    let merge_id = format!(
        "emerge:{}",
        &sha256_text(&format!(
            "{workspace_id}|{canonical_id}|{duplicate_id}|{now}"
        ))[..20]
    );
    crate::graph_write::seal::register_graph_writer_functions(conn)?;
    let tx = conn.transaction()?;

    let migrated = relink::move_edges(&tx, duplicate_id, canonical_id)?;

    if let Some(dup_title) = tx
        .query_row(
            "SELECT title FROM nodes WHERE id = ?1",
            params![duplicate_id],
            |r| r.get::<_, String>(0),
        )
        .optional()?
    {
        let akey = canonical_entity_key(&dup_title);
        if !akey.is_empty() {
            let _ = tx.execute(
                "INSERT OR IGNORE INTO entity_aliases(workspace_id, canonical_id, alias, alias_key, source, created_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                params![workspace_id, canonical_id, dup_title, akey, merge_id, now],
            );
        }
    }

    let earlier_link = relink::link_same(
        &tx,
        duplicate_id,
        canonical_id,
        &json!({"merge_id": merge_id, "actor": actor}),
        &now,
    )?;

    let migrated_json =
        serde_json::to_string(&migrated).map_err(|error| CoreError::Runtime(error.to_string()))?;
    let signals_json = serde_json::to_string(&signals).unwrap_or_else(|_| "{}".to_string());
    tx.execute(
        "INSERT INTO entity_merge_audit(
            merge_id, workspace_id, canonical_id, duplicate_id, actor, rationale,
            signals_json, migrated_edges_json, created_at, earlier_link_json
         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
        params![
            merge_id,
            workspace_id,
            canonical_id,
            duplicate_id,
            actor,
            rationale,
            signals_json,
            migrated_json,
            now,
            earlier_link
        ],
    )?;
    crate::graph_write::seal::touch_graph(&tx, "edges", Some(workspace_id), false)?;
    tx.commit()?;

    let (canonical_title, duplicate_title) = titles(conn, canonical_id, duplicate_id)?;
    Ok(EntityMergeAuditRecord {
        merge_id,
        workspace_id: workspace_id.to_string(),
        canonical_id: canonical_id.to_string(),
        duplicate_id: duplicate_id.to_string(),
        canonical_title,
        duplicate_title,
        actor: actor.to_string(),
        rationale: rationale.to_string(),
        signals,
        migrated_edges: migrated,
        created_at: now,
        rolled_back_at: None,
    })
}

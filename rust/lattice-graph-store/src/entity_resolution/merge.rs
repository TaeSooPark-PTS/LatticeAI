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
        return Err(CoreError::InvalidRequest(format!(
            "unknown entity node: {node_id}"
        )));
    };
    Ok(v_ws
        .or(m_ws)
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "personal".to_string()))
}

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
    if canonical_id == duplicate_id {
        return Err(CoreError::InvalidRequest(
            "cannot merge entity with itself".to_string(),
        ));
    }
    let ws_a = node_effective_workspace(conn, canonical_id)?;
    let ws_b = node_effective_workspace(conn, duplicate_id)?;
    if ws_a != ws_b || ws_a != workspace_id.trim() {
        return Err(CoreError::InvalidRequest(format!(
            "cross-workspace entity merge prohibited: canonical={ws_a}, duplicate={ws_b}, requested={workspace_id}"
        )));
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

    let mut migrated = Vec::new();
    let incident: Vec<(String, String, String)> = {
        let mut stmt = tx.prepare(
            "SELECT id, from_node, to_node FROM edges
             WHERE UPPER(type) != 'SAME_AS'
               AND (from_node = ?1 OR to_node = ?1)",
        )?;
        let out = stmt
            .query_map(params![duplicate_id], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?))
            })?
            .filter_map(Result::ok)
            .collect();
        out
    };

    for (eid, orig_from, orig_to) in incident {
        let new_from = if orig_from == duplicate_id {
            canonical_id
        } else {
            orig_from.as_str()
        };
        let new_to = if orig_to == duplicate_id {
            canonical_id
        } else {
            orig_to.as_str()
        };
        if new_from == new_to {
            continue;
        }
        if tx.execute(
            "UPDATE OR IGNORE edges SET from_node = ?1, to_node = ?2 WHERE id = ?3",
            params![new_from, new_to, eid],
        )? > 0
        {
            migrated.push(MigratedEdgeSnapshot {
                edge_id: eid,
                original_from: orig_from,
                original_to: orig_to,
            });
        }
    }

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

    let same_edge_id = format!("er_same_as:{duplicate_id}->{canonical_id}");
    tx.execute(
        "INSERT INTO edges(id, from_node, to_node, type, weight, metadata_json, created_at)
         VALUES (?1, ?2, ?3, 'SAME_AS', 1.0, ?4, ?5)
         ON CONFLICT(from_node, to_node, type) DO UPDATE SET metadata_json = excluded.metadata_json",
        params![
            same_edge_id,
            duplicate_id,
            canonical_id,
            json!({"merge_id": merge_id, "actor": actor}).to_string(),
            now
        ],
    )?;

    let migrated_json = serde_json::to_string(&migrated).unwrap_or_else(|_| "[]".to_string());
    let signals_json = serde_json::to_string(&signals).unwrap_or_else(|_| "{}".to_string());
    tx.execute(
        "INSERT INTO entity_merge_audit(
            merge_id, workspace_id, canonical_id, duplicate_id, actor, rationale,
            signals_json, migrated_edges_json, created_at
         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
        params![
            merge_id,
            workspace_id,
            canonical_id,
            duplicate_id,
            actor,
            rationale,
            signals_json,
            migrated_json,
            now
        ],
    )?;
    crate::graph_write::seal::touch_graph(&tx, "edges", Some(workspace_id), false)?;
    tx.commit()?;

    Ok(EntityMergeAuditRecord {
        merge_id,
        workspace_id: workspace_id.to_string(),
        canonical_id: canonical_id.to_string(),
        duplicate_id: duplicate_id.to_string(),
        actor: actor.to_string(),
        rationale: rationale.to_string(),
        signals,
        migrated_edges: migrated,
        created_at: now,
        rolled_back_at: None,
    })
}

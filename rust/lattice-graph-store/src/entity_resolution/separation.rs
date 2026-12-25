use std::collections::HashMap;

use super::merge::node_effective_workspace;
use super::*;

/// Two entities a person said are different, with the names they have now.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct RejectedPair {
    pub node_a: String,
    pub node_b: String,
    pub title_a: String,
    pub title_b: String,
    pub reason: String,
    pub created_at: String,
}

/// Which entities stand for another one, and which pairs must stay apart.
#[derive(Debug, Clone, Default)]
pub struct Separations {
    merged_into: HashMap<String, String>,
    rejected: BTreeSet<(String, String)>,
}

fn ordered<'a>(a: &'a str, b: &'a str) -> (&'a str, &'a str) {
    if a <= b {
        (a, b)
    } else {
        (b, a)
    }
}

pub(super) fn table_exists(conn: &Connection, name: &str) -> Result<bool, CoreError> {
    Ok(conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ?1)",
        params![name],
        |row| row.get(0),
    )?)
}

impl Separations {
    /// Reads the active merges and the rejected pairs. A graph without either table has none.
    pub fn load(conn: &Connection) -> Result<Self, CoreError> {
        let mut merged_into = HashMap::new();
        if table_exists(conn, "entity_merge_audit")? {
            let mut statement = conn.prepare(
                "SELECT duplicate_id, canonical_id FROM entity_merge_audit
                 WHERE rolled_back_at IS NULL ORDER BY rowid",
            )?;
            for row in statement.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))? {
                let (duplicate, canonical): (String, String) = row?;
                merged_into.insert(duplicate, canonical);
            }
        }
        let mut separations = Self {
            merged_into,
            rejected: BTreeSet::new(),
        };
        for (a, b) in load_do_not_merge_pairs(conn)? {
            let (low, high) = ordered(separations.stands_for(&a), separations.stands_for(&b));
            let rooted = (low.to_string(), high.to_string());
            separations.rejected.insert(rooted);
            separations.rejected.insert((a, b));
        }
        Ok(separations)
    }

    /// The entity that `id` was merged into, or `id` itself.
    pub fn stands_for<'a>(&'a self, id: &'a str) -> &'a str {
        let mut current = id;
        for _ in 0..=self.merged_into.len() {
            match self.merged_into.get(current) {
                Some(next) => current = next,
                None => break,
            }
        }
        current
    }

    pub fn is_merged_away(&self, id: &str) -> bool {
        self.merged_into.contains_key(id)
    }

    /// Whether a person rejected this pair, also through an entity that was merged into one of them.
    pub fn keeps_apart(&self, a: &str, b: &str) -> bool {
        let direct = ordered(a, b);
        let rooted = ordered(self.stands_for(a), self.stands_for(b));
        [direct, rooted].iter().any(|(low, high)| {
            self.rejected
                .contains(&((*low).to_string(), (*high).to_string()))
        })
    }

    pub(crate) fn rejected(&self) -> &BTreeSet<(String, String)> {
        &self.rejected
    }
}

/// Checks that both exist, differ, are entities and belong to `workspace_id`.
pub(super) fn check_pair(
    conn: &Connection,
    workspace_id: &str,
    a: &str,
    b: &str,
) -> Result<(), CoreError> {
    let refuse = |reason: &str| Err(CoreError::InvalidRequest(format!("entity.{reason}")));
    if a == b {
        return refuse("same_entity");
    }
    for id in [a, b] {
        if node_effective_workspace(conn, id)? != workspace_id.trim() {
            return refuse("other_workspace");
        }
        let kind: String =
            conn.query_row("SELECT type FROM nodes WHERE id = ?1", params![id], |row| {
                row.get(0)
            })?;
        if !crate::entity_resolution::ENTITY_NODE_TYPES.contains(&kind.as_str()) {
            return refuse("not_an_entity");
        }
    }
    Ok(())
}

/// Stores that the two are different and takes back the automatic link between them.
pub(super) fn keep_apart(
    conn: &Connection,
    workspace_id: &str,
    a: &str,
    b: &str,
    reason: &str,
    now: &str,
) -> Result<(), CoreError> {
    let (low, high) = ordered(a, b);
    conn.execute(
        "INSERT INTO entity_do_not_merge(node_a, node_b, workspace_id, reason, created_at)
         VALUES (?1, ?2, ?3, ?4, ?5)
         ON CONFLICT(node_a, node_b) DO UPDATE SET workspace_id = excluded.workspace_id,
             reason = excluded.reason, created_at = excluded.created_at",
        params![low, high, workspace_id, reason, now],
    )?;
    conn.execute(
        "DELETE FROM edges WHERE type = 'SAME_AS' AND id LIKE 'er_same_as:%'
           AND ((from_node = ?1 AND to_node = ?2) OR (from_node = ?2 AND to_node = ?1))",
        params![low, high],
    )?;
    conn.execute(
        "UPDATE nodes SET metadata_json = json_remove(metadata_json, '$.entity_resolution')
         WHERE id IN (?1, ?2) AND (
             SELECT COUNT(DISTINCT json_extract(metadata_json, '$.entity_resolution.canonical_id')) = 1
                AND COUNT(json_extract(metadata_json, '$.entity_resolution.canonical_id')) = 2
             FROM nodes WHERE id IN (?1, ?2))",
        params![low, high],
    )?;
    Ok(())
}

/// Records that a proposed pair is not the same thing. It is never proposed or linked again until
/// the rejection is withdrawn.
pub fn reject_entity_pair(
    conn: &mut Connection,
    workspace_id: &str,
    a: &str,
    b: &str,
    reason: &str,
) -> Result<(), CoreError> {
    ensure_entity_resolution_tables(conn)?;
    check_pair(conn, workspace_id, a, b)?;
    let separations = Separations::load(conn)?;
    if separations.is_merged_away(a) || separations.is_merged_away(b) {
        return Err(CoreError::InvalidRequest("entity.merged_already".into()));
    }
    crate::graph_write::seal::register_graph_writer_functions(conn)?;
    let tx = conn.transaction()?;
    keep_apart(&tx, workspace_id.trim(), a, b, reason, &utc_now_iso())?;
    crate::graph_write::seal::touch_graph(&tx, "edges", Some(workspace_id), false)?;
    tx.commit()?;
    Ok(())
}

/// Lets a rejected pair be proposed again.
pub fn withdraw_entity_rejection(
    conn: &mut Connection,
    workspace_id: &str,
    a: &str,
    b: &str,
) -> Result<(), CoreError> {
    ensure_entity_resolution_tables(conn)?;
    crate::graph_write::seal::register_graph_writer_functions(conn)?;
    let (low, high) = ordered(a, b);
    let removed = conn.execute(
        "DELETE FROM entity_do_not_merge WHERE node_a = ?1 AND node_b = ?2 AND workspace_id = ?3",
        params![low, high, workspace_id.trim()],
    )?;
    if removed == 0 {
        return Err(CoreError::InvalidRequest("entity.not_rejected".into()));
    }
    Ok(())
}

/// The rejected pairs of a workspace, newest first.
pub fn list_rejected_pairs(
    conn: &Connection,
    workspace_id: &str,
) -> Result<Vec<RejectedPair>, CoreError> {
    let mut statement = conn.prepare(
        "SELECT d.node_a, d.node_b, COALESCE(a.title, d.node_a), COALESCE(b.title, d.node_b),
                d.reason, d.created_at
         FROM entity_do_not_merge d
         LEFT JOIN nodes a ON a.id = d.node_a
         LEFT JOIN nodes b ON b.id = d.node_b
         WHERE d.workspace_id = ?1
         ORDER BY d.created_at DESC, d.node_a, d.node_b
         LIMIT 100",
    )?;
    let rows = statement.query_map(params![workspace_id.trim()], |row| {
        Ok(RejectedPair {
            node_a: row.get(0)?,
            node_b: row.get(1)?,
            title_a: row.get(2)?,
            title_b: row.get(3)?,
            reason: row.get(4)?,
            created_at: row.get(5)?,
        })
    })?;
    Ok(rows.collect::<Result<_, _>>()?)
}

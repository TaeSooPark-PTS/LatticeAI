use crate::entity_resolution::canonical_entity_key;

mod candidates;
mod merge;
mod rollback;
pub use candidates::{evaluate_merge_candidates, normalized_levenshtein};
pub use merge::execute_audited_entity_merge;
pub use rollback::{list_entity_merges, rollback_entity_merge, rollback_entity_merge_in_workspace};
use std::collections::BTreeSet;

use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::graph_write::clock::{Clock, SystemClock};
use lattice_store::CoreError;

fn utc_now_iso() -> String {
    SystemClock.now_iso()
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum MergeDecisionBand {
    AutoMerge,
    ReviewCandidate,
    RejectedHomonym,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct DisambiguationSignals {
    pub exact_key_match: bool,
    pub surface_similarity: f64,
    pub token_jaccard: f64,
    pub same_type: bool,
    pub provenance_overlap: f64,
    pub relational_overlap: f64,
    pub temporal_proximity: f64,
    pub combined_score: f64,
    pub homonym_risk: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct EntityMergeCandidate {
    pub canonical_id: String,
    pub duplicate_id: String,
    pub canonical_title: String,
    pub duplicate_title: String,
    pub node_type: String,
    pub workspace_id: String,
    pub decision: MergeDecisionBand,
    pub signals: DisambiguationSignals,
    pub rationale: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct EntityMergeAuditRecord {
    pub merge_id: String,
    pub workspace_id: String,
    pub canonical_id: String,
    pub duplicate_id: String,
    pub actor: String,
    pub rationale: String,
    pub signals: Value,
    pub migrated_edges: Vec<MigratedEdgeSnapshot>,
    pub created_at: String,
    pub rolled_back_at: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct MigratedEdgeSnapshot {
    pub edge_id: String,
    pub original_from: String,
    pub original_to: String,
}

pub fn ensure_entity_resolution_tables(conn: &Connection) -> Result<(), CoreError> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS entity_aliases (
            workspace_id TEXT NOT NULL,
            canonical_id TEXT NOT NULL,
            alias TEXT NOT NULL,
            alias_key TEXT NOT NULL,
            source TEXT NOT NULL DEFAULT 'user',
            created_at TEXT NOT NULL,
            PRIMARY KEY (workspace_id, canonical_id, alias_key)
        );
        CREATE TABLE IF NOT EXISTS entity_merge_audit (
            merge_id TEXT PRIMARY KEY,
            workspace_id TEXT NOT NULL,
            canonical_id TEXT NOT NULL,
            duplicate_id TEXT NOT NULL,
            actor TEXT NOT NULL,
            rationale TEXT NOT NULL,
            signals_json TEXT NOT NULL DEFAULT '{}',
            migrated_edges_json TEXT NOT NULL DEFAULT '[]',
            created_at TEXT NOT NULL,
            rolled_back_at TEXT
        );
        CREATE TABLE IF NOT EXISTS entity_do_not_merge (
            node_a TEXT NOT NULL,
            node_b TEXT NOT NULL,
            workspace_id TEXT NOT NULL,
            reason TEXT NOT NULL DEFAULT '',
            created_at TEXT NOT NULL,
            PRIMARY KEY (node_a, node_b)
        );",
    )?;
    Ok(())
}

pub fn load_do_not_merge_pairs(conn: &Connection) -> Result<BTreeSet<(String, String)>, CoreError> {
    let exists: bool = conn
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='entity_do_not_merge')",
            [],
            |r| r.get(0),
        )
        .unwrap_or(false);
    if !exists {
        return Ok(BTreeSet::new());
    }
    let mut stmt = conn.prepare("SELECT node_a, node_b FROM entity_do_not_merge")?;
    let pairs = stmt
        .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?
        .filter_map(Result::ok)
        .map(|(a, b)| if a <= b { (a, b) } else { (b, a) })
        .collect();
    Ok(pairs)
}

pub fn register_persistent_alias(
    conn: &Connection,
    workspace_id: &str,
    canonical_id: &str,
    alias: &str,
    source: &str,
) -> Result<(), CoreError> {
    ensure_entity_resolution_tables(conn)?;
    let key = canonical_entity_key(alias);
    if key.is_empty() {
        return Err(CoreError::InvalidRequest(
            "alias cannot be empty".to_string(),
        ));
    }
    conn.execute(
        "INSERT OR REPLACE INTO entity_aliases(workspace_id, canonical_id, alias, alias_key, source, created_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        params![workspace_id, canonical_id, alias.trim(), key, source, utc_now_iso()],
    )?;
    Ok(())
}

pub fn list_persistent_aliases(
    conn: &Connection,
    workspace_id: &str,
    canonical_id: Option<&str>,
) -> Result<Vec<(String, String, String)>, CoreError> {
    ensure_entity_resolution_tables(conn)?;
    let mut out = Vec::new();
    if let Some(cid) = canonical_id {
        let mut stmt = conn.prepare(
            "SELECT canonical_id, alias, source FROM entity_aliases
             WHERE workspace_id = ?1 AND canonical_id = ?2 ORDER BY alias ASC",
        )?;
        for row in stmt.query_map(params![workspace_id, cid], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?))
        })? {
            out.push(row?);
        }
    } else {
        let mut stmt = conn.prepare(
            "SELECT canonical_id, alias, source FROM entity_aliases
             WHERE workspace_id = ?1 ORDER BY canonical_id ASC, alias ASC",
        )?;
        for row in stmt.query_map(params![workspace_id], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?))
        })? {
            out.push(row?);
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::entity_resolution::{resolve_entities_in_conn, EntityAliasBook};
    use crate::graph_write::schema::bootstrap;

    #[test]
    fn homonym_guard_fuzzy_scoring_cross_workspace_block_and_selective_rollback() {
        let mut conn = Connection::open_in_memory().unwrap();
        {
            let tx = conn.transaction().unwrap();
            bootstrap(&tx, "2026-01-01T00:00:00").unwrap();
            tx.commit().unwrap();
        }

        conn.execute_batch(
            "INSERT INTO nodes(id, type, title, summary, raw_json, metadata_json, created_at, updated_at) VALUES
                ('p-apple', 'Person', 'Apple', 'Singer', '{}', '{\"workspace_id\":\"ws-1\"}', '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z'),
                ('o-apple', 'Organization', 'Apple', 'Tech corp', '{}', '{\"workspace_id\":\"ws-1\"}', '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z'),
                ('o-apple-inc', 'Organization', 'Apple Inc', 'Tech corp', '{}', '{\"workspace_id\":\"ws-1\"}', '2026-01-02T00:00:00Z', '2026-01-02T00:00:00Z'),
                ('doc-1', 'Document', 'Report', 'Mentions Apple', '{}', '{\"workspace_id\":\"ws-1\"}', '2026-01-02T00:00:00Z', '2026-01-02T00:00:00Z'),
                ('o-apple-ws2', 'Organization', 'Apple', 'Other workspace', '{}', '{\"workspace_id\":\"ws-2\"}', '2026-01-02T00:00:00Z', '2026-01-02T00:00:00Z');
             INSERT INTO nodes_v2(id, type, label, summary, attrs, workspace_id, importance_score, created_at, updated_at) VALUES
                ('p-apple', 'Person', 'Apple', 'Singer', '{}', 'ws-1', 0.5, '2026-01-01', '2026-01-01'),
                ('o-apple', 'Organization', 'Apple', 'Tech corp', '{}', 'ws-1', 0.7, '2026-01-01', '2026-01-01'),
                ('o-apple-inc', 'Organization', 'Apple Inc', 'Tech corp', '{}', 'ws-1', 0.6, '2026-01-02', '2026-01-02'),
                ('doc-1', 'Document', 'Report', 'Mentions Apple', '{}', 'ws-1', 0.6, '2026-01-02', '2026-01-02'),
                ('o-apple-ws2', 'Organization', 'Apple', 'Other workspace', '{}', 'ws-2', 0.6, '2026-01-02', '2026-01-02');
             INSERT INTO edges(id, from_node, to_node, type, weight, metadata_json, created_at) VALUES
                ('e-mention', 'doc-1', 'o-apple-inc', 'MENTIONS', 1.0, '{}', '2026-01-02');",
        )
        .unwrap();

        let clusters =
            resolve_entities_in_conn(&conn, Some("ws-1"), &EntityAliasBook::new()).unwrap();
        assert!(!clusters
            .iter()
            .any(|c| c.member_node_ids.contains(&"p-apple".to_string())
                && c.member_node_ids.contains(&"o-apple".to_string())));

        let cands = evaluate_merge_candidates(&conn, "ws-1").unwrap();
        assert!(cands
            .iter()
            .any(|c| c.decision == MergeDecisionBand::RejectedHomonym));

        let cross = execute_audited_entity_merge(
            &mut conn,
            "ws-1",
            "o-apple",
            "o-apple-ws2",
            "tester",
            "should fail",
            json!({}),
        );
        assert!(cross.is_err());

        let merged = execute_audited_entity_merge(
            &mut conn,
            "ws-1",
            "o-apple",
            "o-apple-inc",
            "tester",
            "verified alias",
            json!({"surface_similarity": 0.72}),
        )
        .unwrap();
        assert_eq!(merged.migrated_edges.len(), 1);
        let target: String = conn
            .query_row(
                "SELECT to_node FROM edges WHERE id = 'e-mention'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(target, "o-apple");

        assert!(
            rollback_entity_merge_in_workspace(&mut conn, "ws-2", &merged.merge_id, true).is_err()
        );

        let rolled =
            rollback_entity_merge_in_workspace(&mut conn, "ws-1", &merged.merge_id, true).unwrap();
        assert!(rolled.rolled_back_at.is_some());
        let restored_target: String = conn
            .query_row(
                "SELECT to_node FROM edges WHERE id = 'e-mention'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(restored_target, "o-apple-inc");
        let blocked = load_do_not_merge_pairs(&conn).unwrap();
        assert!(blocked.contains(&("o-apple".to_string(), "o-apple-inc".to_string())));
    }
}

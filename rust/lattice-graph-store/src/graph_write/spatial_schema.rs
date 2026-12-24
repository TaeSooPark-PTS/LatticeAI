use lattice_base::store::CoreError;
use rusqlite::{Connection, Transaction};

pub fn ensure_spatial_schema(tx: &Transaction<'_>) -> Result<(), CoreError> {
    tx.execute_batch("
 CREATE TABLE IF NOT EXISTS spatial_bookmarks(
 id TEXT PRIMARY KEY, owner TEXT NOT NULL, workspace TEXT NOT NULL, name TEXT NOT NULL,
 scope TEXT NOT NULL, camera_json TEXT NOT NULL, focus_node_ids_json TEXT NOT NULL,
 filters_json TEXT NOT NULL, snapshot_id TEXT, layout_version INTEGER NOT NULL,
 created_at TEXT NOT NULL, updated_at TEXT NOT NULL, deleted_at TEXT);
 CREATE INDEX IF NOT EXISTS spatial_bookmarks_recent ON spatial_bookmarks(owner,workspace,updated_at DESC);
 CREATE TABLE IF NOT EXISTS spatial_export_jobs(
 id TEXT PRIMARY KEY, owner TEXT NOT NULL, workspace TEXT NOT NULL,
 format TEXT NOT NULL CHECK(format IN ('glb','blend')),
 engine TEXT NOT NULL CHECK(engine IN ('native','blender')),
 snapshot_id TEXT NOT NULL, layout_version INTEGER NOT NULL, request_sha256 TEXT NOT NULL,
 idempotency_key TEXT, status TEXT NOT NULL CHECK(status IN ('waiting_approval','queued','running','completed','failed','cancelled','expired')),
 progress INTEGER NOT NULL DEFAULT 0, approval_token_hash TEXT, node_count INTEGER, edge_count INTEGER,
 artifact_relpath TEXT, artifact_bytes INTEGER, artifact_sha256 TEXT, engine_version TEXT,
 sandbox_report_json TEXT, error_json TEXT, created_at TEXT NOT NULL, started_at TEXT, finished_at TEXT, expires_at TEXT);
 CREATE UNIQUE INDEX IF NOT EXISTS spatial_export_key ON spatial_export_jobs(owner,idempotency_key) WHERE idempotency_key IS NOT NULL;
 CREATE INDEX IF NOT EXISTS spatial_export_recent ON spatial_export_jobs(owner,created_at DESC);
 INSERT OR IGNORE INTO kg_meta(key,value) VALUES('graph_revision','0');")?;
    for table in ["nodes", "edges", "nodes_v2", "edges_v2"] {
        for op in ["INSERT", "UPDATE", "DELETE"] {
            tx.execute_batch(&format!(
                "DROP TRIGGER IF EXISTS spatial_revision_{table}_{op};"
            ))?;
        }
    }
    Ok(())
}

/// Reads an opaque revision that changes with every graph commit, in constant time.
///
/// It is derived from the store lineage and the last `graph_outbox` sequence, so a restored
/// store never repeats a revision it handed out before. Compare revisions for equality only.
pub fn graph_revision(conn: &Connection) -> i64 {
    match super::outbox::read_epoch(conn) {
        Ok(Some(epoch)) => {
            let [a, b, c, d, e, f, g, h, ..] = epoch.lineage;
            let base = i64::from_be_bytes([a, b, c, d, e, f, g, h]);
            let seq = i64::try_from(epoch.seq).unwrap_or(i64::MAX);
            base.wrapping_add(seq) & i64::MAX
        }
        _ => 0,
    }
}

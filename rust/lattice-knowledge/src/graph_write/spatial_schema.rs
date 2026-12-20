use lattice_base::{runtime::sha256_bytes, store::CoreError};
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

fn append_rows(conn: &Connection, sql: &str, buf: &mut Vec<u8>) {
    let Ok(mut stmt) = conn.prepare(sql) else {
        return;
    };
    let Ok(rows) = stmt.query_map([], |row| row.get::<_, String>(0)) else {
        return;
    };
    for line in rows.flatten() {
        buf.extend_from_slice(line.as_bytes());
        buf.push(b'\n');
    }
}

pub fn graph_revision(conn: &Connection) -> i64 {
    let mut buf = Vec::new();
    let stored = conn
        .query_row(
            "SELECT value FROM kg_meta WHERE key='graph_revision'",
            [],
            |r| r.get::<_, String>(0),
        )
        .unwrap_or_default();
    buf.extend_from_slice(stored.as_bytes());
    buf.push(b'|');
    append_rows(
        conn,
        "SELECT id||'|'||title||'|'||COALESCE(summary,'')||'|'||updated_at FROM nodes ORDER BY id",
        &mut buf,
    );
    buf.push(b'|');
    append_rows(
        conn,
        "SELECT id||'|'||from_node||'|'||to_node||'|'||type||'|'||weight FROM edges ORDER BY id",
        &mut buf,
    );
    buf.push(b'|');
    append_rows(
        conn,
        "SELECT id||'|'||label||'|'||COALESCE(summary,'')||'|'||COALESCE(superseded_by,'')||'|'||updated_at FROM nodes_v2 ORDER BY id",
        &mut buf,
    );
    buf.push(b'|');
    append_rows(
        conn,
        "SELECT id||'|'||source||'|'||target||'|'||type||'|'||weight||'|'||COALESCE(superseded_by,'') FROM edges_v2 ORDER BY id",
        &mut buf,
    );
    let hex = sha256_bytes(&buf);
    u64::from_str_radix(&hex[..15], 16).unwrap_or_default() as i64
}

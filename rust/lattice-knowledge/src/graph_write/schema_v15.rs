use rusqlite::Transaction;

use lattice_base::store::CoreError;

pub const V15_TABLES: [&str; 5] = [
    "hnsw_snapshots",
    "graph_communities",
    "durable_workflow_runs",
    "cloud_budget_ledger",
    "audit_events",
];

pub const V15_INDEXES: [&str; 3] = [
    "idx_graph_communities_ws_level",
    "idx_durable_workflow_runs_ws_status",
    "idx_audit_events_ws_time",
];

pub const V15_SCHEMA_SQL: &str = "
CREATE TABLE IF NOT EXISTS hnsw_snapshots (
    snapshot_key TEXT PRIMARY KEY,
    workspace_id TEXT NOT NULL,
    model_id TEXT NOT NULL,
    dimension INTEGER NOT NULL,
    watermark TEXT NOT NULL,
    node_count INTEGER NOT NULL,
    payload_blob BLOB NOT NULL,
    updated_at TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS graph_communities (
    community_id TEXT PRIMARY KEY,
    workspace_id TEXT NOT NULL,
    level INTEGER NOT NULL,
    parent_id TEXT,
    title TEXT NOT NULL,
    summary TEXT NOT NULL,
    member_count INTEGER NOT NULL,
    modularity_gain REAL NOT NULL,
    member_ids_json TEXT NOT NULL,
    bridge_ids_json TEXT NOT NULL,
    centroid_json TEXT NOT NULL,
    updated_at TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_graph_communities_ws_level
    ON graph_communities(workspace_id, level);
CREATE TABLE IF NOT EXISTS durable_workflow_runs (
    run_id TEXT PRIMARY KEY,
    workflow_id TEXT NOT NULL,
    workspace_id TEXT NOT NULL,
    owner_id TEXT NOT NULL,
    status TEXT NOT NULL,
    payload_json TEXT NOT NULL,
    updated_at TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_durable_workflow_runs_ws_status
    ON durable_workflow_runs(workspace_id, status, updated_at);
CREATE TABLE IF NOT EXISTS cloud_budget_ledger (
    scope_key TEXT PRIMARY KEY,
    turn_tokens INTEGER NOT NULL,
    session_tokens INTEGER NOT NULL,
    reserved_tokens INTEGER NOT NULL,
    daily_tokens INTEGER NOT NULL,
    window_date TEXT NOT NULL,
    updated_at TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS audit_events (
    event_id TEXT PRIMARY KEY,
    workspace_id TEXT NOT NULL,
    actor_id TEXT NOT NULL,
    action TEXT NOT NULL,
    target TEXT NOT NULL,
    outcome TEXT NOT NULL,
    detail_json TEXT NOT NULL,
    created_at TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_audit_events_ws_time
    ON audit_events(workspace_id, created_at);
";

pub fn apply_v15_migrations(txn: &Transaction<'_>) -> Result<(), CoreError> {
    txn.execute_batch(V15_SCHEMA_SQL)?;
    Ok(())
}

pub fn is_v15_object(name: &str) -> bool {
    V15_TABLES.contains(&name)
        || V15_INDEXES.contains(&name)
        || V15_TABLES
            .iter()
            .any(|table| name.starts_with(&format!("sqlite_autoindex_{table}_")))
}

#[cfg(test)]
mod tests {
    use super::*;
    use rusqlite::Connection;

    fn migrated() -> Connection {
        let mut conn = Connection::open_in_memory().expect("open memory db");
        let txn = conn.transaction().expect("begin");
        apply_v15_migrations(&txn).expect("first migration");
        apply_v15_migrations(&txn).expect("second migration is idempotent");
        txn.commit().expect("commit");
        conn
    }

    fn object_names(conn: &Connection, kind: &str) -> Vec<String> {
        let mut statement = conn
            .prepare("SELECT name FROM sqlite_master WHERE type = ?1 ORDER BY name")
            .expect("prepare");
        let rows = statement
            .query_map([kind], |row| row.get::<_, String>(0))
            .expect("query");
        rows.collect::<Result<Vec<_>, _>>().expect("collect")
    }

    #[test]
    fn every_v15_table_and_index_exists_after_migration() {
        let conn = migrated();
        let tables = object_names(&conn, "table");
        let indexes = object_names(&conn, "index");
        for table in V15_TABLES {
            assert!(tables.iter().any(|name| name == table), "missing {table}");
        }
        for index in V15_INDEXES {
            assert!(indexes.iter().any(|name| name == index), "missing {index}");
        }
        for name in tables.iter().chain(indexes.iter()) {
            assert!(is_v15_object(name), "unexpected {name}");
        }
    }

    #[test]
    fn migration_preserves_existing_rows() {
        let mut conn = migrated();
        conn.execute(
            "INSERT INTO audit_events VALUES ('e1','ws','u','login','session','ok','{}','2026-11-29T00:00:00Z')",
            [],
        )
        .expect("insert");
        let txn = conn.transaction().expect("begin");
        apply_v15_migrations(&txn).expect("re-run");
        txn.commit().expect("commit");
        let count: i64 = conn
            .query_row("SELECT COUNT(*) FROM audit_events", [], |row| row.get(0))
            .expect("count");
        assert_eq!(count, 1);
    }

    #[test]
    fn foreign_names_are_not_v15_objects() {
        assert!(is_v15_object("sqlite_autoindex_audit_events_1"));
        assert!(!is_v15_object("nodes"));
        assert!(!is_v15_object("sqlite_autoindex_nodes_1"));
    }
}

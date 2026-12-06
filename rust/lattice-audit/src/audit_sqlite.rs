use std::path::{Path, PathBuf};

use lattice_core::graph_write::schema_v15::apply_v15_migrations;
use rusqlite::{params, Connection};
use serde_json::{Map, Value};

pub fn sqlite_path(data_dir: &Path) -> PathBuf {
    data_dir.join("audit_events.sqlite")
}

fn open_connection(data_dir: &Path) -> Result<Connection, String> {
    if let Some(parent) = sqlite_path(data_dir).parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let mut conn = Connection::open(sqlite_path(data_dir)).map_err(|e| e.to_string())?;
    let tx = conn.transaction().map_err(|e| e.to_string())?;
    apply_v15_migrations(&tx).map_err(|e| e.to_string())?;
    tx.commit().map_err(|e| e.to_string())?;
    Ok(conn)
}

pub fn record_event(data_dir: &Path, event: &Map<String, Value>) {
    let Ok(conn) = open_connection(data_dir) else {
        return;
    };
    let event_id = event.get("event_id").and_then(Value::as_str).unwrap_or("");
    if event_id.is_empty() {
        return;
    }
    let workspace_id = event
        .get("workspace_id")
        .and_then(Value::as_str)
        .unwrap_or("personal");
    let actor_id = event
        .get("user_email")
        .or_else(|| event.get("actor"))
        .and_then(Value::as_str)
        .unwrap_or("system");
    let action = event
        .get("event_type")
        .and_then(Value::as_str)
        .unwrap_or("event");
    let target = event
        .get("target_email")
        .or_else(|| event.get("scope"))
        .or_else(|| event.get("conversation_id"))
        .and_then(Value::as_str)
        .unwrap_or("");
    let outcome = event
        .get("outcome")
        .or_else(|| event.get("sensitivity"))
        .and_then(Value::as_str)
        .unwrap_or("ok");
    let created_at = event.get("timestamp").and_then(Value::as_str).unwrap_or("");
    let detail_json =
        serde_json::to_string(&Value::Object(event.clone())).unwrap_or_else(|_| "{}".into());
    let _ = conn.execute(
        "INSERT OR REPLACE INTO audit_events
         (event_id, workspace_id, actor_id, action, target, outcome, detail_json, created_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
        params![
            event_id,
            workspace_id,
            actor_id,
            action,
            target,
            outcome,
            detail_json,
            created_at
        ],
    );
}

pub fn query_events(data_dir: &Path, limit: usize) -> Vec<Value> {
    let path = sqlite_path(data_dir);
    if !path.exists() {
        return Vec::new();
    }
    let Ok(conn) = Connection::open(path) else {
        return Vec::new();
    };
    let Ok(mut stmt) =
        conn.prepare("SELECT detail_json FROM audit_events ORDER BY created_at ASC LIMIT ?1")
    else {
        return Vec::new();
    };
    let Ok(rows) = stmt.query_map(params![limit.max(1) as i64], |row| row.get::<_, String>(0))
    else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for item in rows.flatten() {
        if let Ok(v) = serde_json::from_str::<Value>(&item) {
            out.push(v);
        }
    }
    out
}

use std::path::Path;

use axum::body::Bytes;
use axum::extract::State;
use axum::http::HeaderMap;
use axum::response::Response;
use lattice_base::pyjson::OrderedMap;
use serde_json::{json, Value};

use lattice_auth::http_reply::{detail, json_ok, now_iso_utc, parse_json_object};

use super::status::graph_refusal;
use super::*;

pub(crate) async fn postgres_docker(
    State(state): State<PortabilityState>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    if let Err(refusal) = state.auth.require_admin(&headers) {
        return refusal;
    }
    if let Some(refusal) = graph_refusal(&state, &headers) {
        return refusal;
    }
    let object = if body.is_empty() {
        serde_json::Map::new()
    } else {
        match parse_json_object(&body) {
            Ok(v) => v,
            Err(refusal) => return refusal,
        }
    };
    let consent = object
        .get("consent")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let dry_run = object
        .get("dry_run")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let port = object.get("port").and_then(Value::as_i64).unwrap_or(5432);
    let compose_dir = state.config.data_dir().join("postgres");
    if !(1..=65535).contains(&port) {
        return detail(
            axum::http::StatusCode::BAD_REQUEST,
            "Invalid PostgreSQL port.",
        );
    }
    let compose_path = compose_dir.join("postgres.compose.yml");
    let compose_str = compose_path.to_string_lossy().to_string();
    let command = json!([
        "docker",
        "compose",
        "-p",
        "lattice-brain",
        "-f",
        compose_str,
        "up",
        "-d",
        "postgres"
    ]);
    if !consent {
        let mut map = OrderedMap::new();
        map.insert("status", json!("consent_required"));
        map.insert("started", json!(false));
        map.insert("compose_path", json!(compose_str));
        map.insert("command", command);
        return json_ok(map);
    }
    if let Err(error) = write_compose_plan(&compose_dir, port, consent, dry_run) {
        return detail(
            axum::http::StatusCode::CONFLICT,
            &format!("Cannot create compose plan: {error}"),
        );
    }
    let mut map = OrderedMap::new();
    map.insert("status", json!("planned"));
    map.insert("started", json!(false));
    map.insert("executed", json!(false));
    map.insert("dry_run", json!(dry_run));
    map.insert("live_orchestration_supported", json!(false));
    map.insert("compose_path", json!(compose_str));
    map.insert("command", command);
    map.insert(
        "detail",
        json!(
            "PostgreSQL Docker compose plan available; container startup is planned only and was not executed automatically."
        ),
    );
    json_ok(map)
}

pub(crate) async fn migrate_postgres(
    State(state): State<PortabilityState>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    if let Err(refusal) = state.auth.require_admin(&headers) {
        return refusal;
    }
    if let Some(refusal) = graph_refusal(&state, &headers) {
        return refusal;
    }
    let object = match parse_json_object(&body) {
        Ok(v) => v,
        Err(refusal) => return refusal,
    };
    let dsn = object.get("dsn").and_then(Value::as_str).unwrap_or("");
    if dsn.is_empty() {
        return detail(
            axum::http::StatusCode::BAD_REQUEST,
            "Postgres DSN is required for SQLite to Postgres migration.",
        );
    }
    let requested_dry_run = object
        .get("dry_run")
        .and_then(Value::as_bool)
        .unwrap_or(true);
    let schema = object
        .get("schema_name")
        .and_then(Value::as_str)
        .unwrap_or("lattice_brain");
    let tables = plan_sqlite_tables(&state.config.graph_db_path());
    let total_rows: i64 = tables
        .iter()
        .filter_map(|t| t.get("rows").and_then(Value::as_i64))
        .sum();
    let mut map = OrderedMap::new();
    map.insert("status", json!("planned"));
    map.insert("executed", json!(false));
    map.insert("migrated", json!(false));
    map.insert("dry_run", json!(true));
    map.insert("requested_dry_run", json!(requested_dry_run));
    map.insert("live_migration_supported", json!(false));
    map.insert(
        "source",
        json!(state.config.graph_db_path().to_string_lossy().to_string()),
    );
    map.insert("target_engine", json!("postgres"));
    map.insert("target_schema", json!(schema));
    map.insert("total_rows", json!(total_rows));
    map.insert("tables", json!(tables));
    map.insert(
        "detail",
        json!(
            "SQLite-to-PostgreSQL schema and row assessment completed in planned dry-run mode; live database migration is planned and was not executed."
        ),
    );
    json_ok(map)
}

fn plan_sqlite_tables(path: &Path) -> Vec<OrderedMap> {
    let mut tables = Vec::new();
    if !path.exists() {
        return tables;
    }
    let Ok(conn) = lattice_base::store::open_read_only(path) else {
        return tables;
    };
    let Ok(mut stmt) = conn.prepare(
        "SELECT name FROM sqlite_master WHERE type='table' AND name NOT LIKE 'sqlite_%' ORDER BY name",
    ) else {
        return tables;
    };
    let names: Vec<String> = stmt
        .query_map([], |row| row.get::<_, String>(0))
        .into_iter()
        .flatten()
        .flatten()
        .collect();
    for name in names {
        let mut columns = Vec::new();
        if let Ok(mut info) = conn.prepare(&format!("PRAGMA table_info(\"{name}\")")) {
            if let Ok(rows) = info.query_map([], |row| {
                Ok(json!({
                    "name": row.get::<_, String>(1)?,
                    "type": row.get::<_, String>(2).unwrap_or_else(|_| "TEXT".into()),
                }))
            }) {
                columns.extend(rows.flatten());
            }
        }
        let rows = conn
            .query_row(&format!("SELECT COUNT(*) FROM \"{name}\""), [], |row| {
                row.get::<_, i64>(0)
            })
            .unwrap_or(0);
        let mut table = OrderedMap::new();
        table.insert("name", json!(name));
        table.insert("columns", json!(columns));
        table.insert("rows", json!(rows));
        table.insert("conflict_key", json!("id"));
        table.insert("conflict_columns", json!(["id"]));
        table.insert("rowid_available", json!(true));
        tables.push(table);
    }
    tables
}

pub(crate) fn stamp() -> String {
    now_iso_utc()
        .replace([':', '-', '.'], "")
        .chars()
        .take(15)
        .collect()
}

fn write_compose_plan(
    directory: &Path,
    port: i64,
    consent: bool,
    dry_run: bool,
) -> std::io::Result<()> {
    use std::io::Write;
    if !consent || dry_run {
        return Ok(());
    }
    let manifest = format!(
            "services:\n  postgres:\n    image: pgvector/pgvector:pg16\n    restart: unless-stopped\n    environment:\n      POSTGRES_DB: lattice_brain\n      POSTGRES_USER: lattice\n      POSTGRES_PASSWORD: ${{POSTGRES_PASSWORD:?Set POSTGRES_PASSWORD}}\n    ports:\n      - \"127.0.0.1:{port}:5432\"\n    volumes:\n      - ./postgres-data:/var/lib/postgresql/data\n"
        );
    std::fs::create_dir_all(directory)?;
    std::fs::File::create_new(directory.join("postgres.compose.yml"))?
        .write_all(manifest.as_bytes())
}

#[test]
fn postgres_plan_requires_consent_and_never_replaces_a_manifest() -> std::io::Result<()> {
    let root = tempfile::tempdir()?;
    let dir = root.path().join("postgres");
    write_compose_plan(&dir, 5432, false, false)?;
    write_compose_plan(&dir, 5432, true, true)?;
    assert!(!dir.exists());
    write_compose_plan(&dir, 5433, true, false)?;
    let path = dir.join("postgres.compose.yml");
    let first = std::fs::read_to_string(&path)?;
    assert!(first.contains("127.0.0.1:5433:5432"));
    assert!(first.contains("${POSTGRES_PASSWORD:?"));
    assert!(
        matches!(write_compose_plan(&dir, 5434, true, false), Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists)
    );
    assert_eq!(std::fs::read_to_string(path)?, first);
    Ok(())
}

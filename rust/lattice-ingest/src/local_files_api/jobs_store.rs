use std::sync::Arc;

use lattice_base::pyjson::OrderedMap;
use lattice_base::store::CoreError;
use lattice_graph_store::graph_write::clock::{Clock, SystemClock};
use serde_json::{json, Value};

use super::LocalFilesState;

const GIT_UNAVAILABLE: &str = "reading a repository's history needs git on this machine and none was found; nothing was ingested";

pub(super) async fn create_job(
    store: &Arc<lattice_base::store::Store>,
    plan: super::jobs_checkpoint::JobPlan,
    total: i64,
    report: Value,
    now: String,
) -> Result<String, String> {
    let store = Arc::clone(store);
    tokio::task::spawn_blocking(move || {
        store.with_write_txn(|txn| {
            ensure_jobs_table(txn)?;
            let last: i64 = txn.query_row(
                "SELECT COALESCE(MAX(CAST(substr(job_id,11) AS INTEGER)),0)
                 FROM ingestion_jobs WHERE job_id GLOB 'bg_ingest_[0-9]*'",
                [],
                |row| row.get(0),
            )?;
            let next = last
                .checked_add(1)
                .ok_or_else(|| CoreError::Runtime("Job number exhausted".into()))?;
            let id = format!("bg_ingest_{next:04}");
            txn.execute(
                "INSERT INTO ingestion_jobs(job_id,status,total,processed,failed,errors_json,
                 created_at,updated_at,items_json,done_indices_json,owner_email,workspace_id)
                 VALUES (?1,'running',?2,0,0,'[]',?3,?3,?4,'[]',?5,?6)",
                rusqlite::params![
                    id,
                    total,
                    now,
                    report.to_string(),
                    plan.owner.as_deref().unwrap_or_default(),
                    plan.workspace_id.as_deref().unwrap_or("personal")
                ],
            )?;
            super::jobs_checkpoint::save_plan(txn, &id, &plan)?;
            Ok(id)
        })
    })
    .await
    .map_err(|error| error.to_string())?
    .map_err(|error| error.to_string())
}

#[allow(clippy::too_many_arguments)]
pub(super) async fn write_job(
    store: &Arc<lattice_base::store::Store>,
    job_id: &str,
    status: &str,
    total: i64,
    processed: i64,
    failed: i64,
    errors: &Value,
    report: &Value,
    updated_at: &str,
) -> Result<(), String> {
    let store = Arc::clone(store);
    let job_id = job_id.to_string();
    let status = status.to_string();
    let errors = errors.to_string();
    let report = report.to_string();
    let updated_at = updated_at.to_string();
    tokio::task::spawn_blocking(move || {
        store.with_write_conn(|conn| {
            ensure_jobs_table(conn)?;
            conn.execute(
                "UPDATE ingestion_jobs SET status=?2, total=?3, processed=?4, failed=?5,
                 errors_json=?6, updated_at=?7, items_json=?8 WHERE job_id=?1",
                rusqlite::params![
                    job_id, status, total, processed, failed, errors, updated_at, report
                ],
            )?;
            Ok(())
        })
    })
    .await
    .map_err(|error| error.to_string())?
    .map_err(|error: CoreError| error.to_string())
}

fn ensure_jobs_table(conn: &rusqlite::Connection) -> Result<(), CoreError> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS ingestion_jobs (
            job_id TEXT PRIMARY KEY,
            status TEXT,
            total INTEGER,
            processed INTEGER,
            failed INTEGER,
            errors_json TEXT,
            created_at TEXT,
            updated_at TEXT,
            items_json TEXT,
            done_indices_json TEXT,
            workspace_id TEXT NOT NULL DEFAULT 'personal',
            owner_email TEXT NOT NULL DEFAULT ''
        )",
    )?;
    let cols: Vec<String> = conn
        .prepare("PRAGMA table_info(ingestion_jobs)")?
        .query_map([], |r| r.get::<_, String>(1))?
        .filter_map(Result::ok)
        .collect();
    if !cols.iter().any(|c| c == "workspace_id") {
        conn.execute(
            "ALTER TABLE ingestion_jobs ADD COLUMN workspace_id TEXT NOT NULL DEFAULT 'personal'",
            [],
        )?;
    }
    if !cols.iter().any(|c| c == "owner_email") {
        conn.execute(
            "ALTER TABLE ingestion_jobs ADD COLUMN owner_email TEXT NOT NULL DEFAULT ''",
            [],
        )?;
    }
    Ok(())
}

pub(super) fn now_stamp(state: &LocalFilesState) -> String {
    match state.graph() {
        Some(graph) => graph.clock().now_iso(),
        None => SystemClock.now_iso(),
    }
}

pub(super) struct JobScope {
    owner: String,
    workspace: String,
    admin: bool,
    single_user: bool,
}

impl JobScope {
    pub(super) fn resolve(
        state: &LocalFilesState,
        headers: &axum::http::HeaderMap,
    ) -> Result<Self, axum::response::Response> {
        let identity = state.auth.require_user(headers)?;
        let workspace = state
            .watch_workspace(headers, None, &identity.email)?
            .unwrap_or_else(|| "personal".into());
        Ok(Self {
            workspace,
            admin: identity.can("admin:users"),
            single_user: !state.auth.effective_require_auth(),
            owner: identity.email,
        })
    }

    fn predicate(conn: &rusqlite::Connection) -> Result<String, CoreError> {
        let columns = conn
            .prepare("PRAGMA table_info(ingestion_jobs)")?
            .query_map([], |row| row.get::<_, String>(1))?
            .collect::<Result<std::collections::HashSet<_>, _>>()?;
        let column = |name: &'static str| if columns.contains(name) { name } else { "NULL" };
        let owner = column("owner_email");
        let workspace = column("workspace_id");
        let plan = column("plan_json");
        Ok(format!("(?1 OR (
            COALESCE(CASE WHEN json_valid({plan}) THEN json_extract({plan}, '$.workspace_id') END,
                     NULLIF({workspace},''), 'personal') = ?2
            AND COALESCE(NULLIF({owner},''), CASE WHEN json_valid({plan}) THEN json_extract({plan}, '$.owner') END, '') IN (?3, CASE WHEN ?4 THEN '' END)
        ))"))
    }
}

pub(super) fn list_jobs(
    conn: &rusqlite::Connection,
    limit: i64,
    scope: &JobScope,
) -> Result<Vec<Value>, CoreError> {
    let predicate = JobScope::predicate(conn)?;
    let mut statement = conn.prepare(&format!(
        "SELECT job_id, status, total, processed, failed, errors_json, created_at, updated_at
         FROM ingestion_jobs WHERE {predicate} ORDER BY created_at DESC, job_id DESC LIMIT ?5"
    ))?;
    let rows = statement.query_map(
        rusqlite::params![
            scope.single_user,
            scope.workspace,
            scope.owner,
            scope.admin,
            limit
        ],
        job_from_row,
    )?;
    Ok(rows.collect::<Result<_, _>>()?)
}

pub(super) fn load_job(
    conn: &rusqlite::Connection,
    job_id: &str,
    scope: &JobScope,
) -> Result<Option<Value>, CoreError> {
    use rusqlite::OptionalExtension;
    let predicate = JobScope::predicate(conn)?;
    Ok(conn
        .query_row(
            &format!(
        "SELECT job_id, status, total, processed, failed, errors_json, created_at, updated_at,
                items_json, done_indices_json
         FROM ingestion_jobs WHERE {predicate} AND job_id=?5"
    ),
            rusqlite::params![
                scope.single_user,
                scope.workspace,
                scope.owner,
                scope.admin,
                job_id
            ],
            job_from_row,
        )
        .optional()?)
}

fn job_from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<Value> {
    let mut job = OrderedMap::new();
    job.insert("job_id", json!(row.get::<_, String>(0)?));
    job.insert("status", json!(row.get::<_, String>(1)?));
    job.insert("total", json!(row.get::<_, i64>(2).unwrap_or(0)));
    job.insert("processed", json!(row.get::<_, i64>(3).unwrap_or(0)));
    job.insert("failed", json!(row.get::<_, i64>(4).unwrap_or(0)));
    let errors: Value = row
        .get::<_, Option<String>>(5)
        .ok()
        .flatten()
        .and_then(|raw| serde_json::from_str(&raw).ok())
        .unwrap_or_else(|| json!([]));
    job.insert("errors", errors);
    job.insert(
        "created_at",
        json!(row.get::<_, Option<String>>(6)?.unwrap_or_default()),
    );
    job.insert(
        "updated_at",
        json!(row.get::<_, Option<String>>(7)?.unwrap_or_default()),
    );
    if let Ok(Some(raw)) = row.get::<_, Option<String>>(8) {
        if let Ok(Value::Object(report)) = serde_json::from_str::<Value>(&raw) {
            for key in [
                "scanned",
                "skipped",
                "skipped_unchanged",
                "reingested",
                "ingested",
                "deleted",
            ] {
                if let Some(value) = report.get(key) {
                    job.insert(key, value.clone());
                }
            }
            if let Some(processed) = report.get("processed") {
                job.insert("processed", processed.clone());
            }
        }
    }
    Ok(serde_json::to_value(job).unwrap_or(Value::Null))
}

pub(super) fn remaining_of(job: &Value) -> i64 {
    let total = job.get("total").and_then(Value::as_i64).unwrap_or(0);
    let processed = job.get("processed").and_then(Value::as_i64).unwrap_or(0);
    (total - processed).max(0)
}

pub(super) fn bridge_status() -> Value {
    let git = which_git();
    json!({
        "sources": {
            "notion": {
                "available": true,
                "accepts": ["directory", ".zip"],
                "detail": "a Notion export you downloaded — never the Notion API"
            },
            "git": {
                "available": git,
                "accepts": ["repository directory"],
                "detail": if git { Value::Null } else { json!(GIT_UNAVAILABLE) }
            },
            "mail": {
                "available": true,
                "accepts": [".eml", ".ics", "a folder of either"],
                "detail": "local files only; connecting a live mailbox or system calendar is deliberately out of scope"
            }
        }
    })
}

fn which_git() -> bool {
    std::process::Command::new("git")
        .arg("--version")
        .output()
        .map(|out| out.status.success())
        .unwrap_or(false)
}

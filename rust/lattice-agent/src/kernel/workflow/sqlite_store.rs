use std::path::{Path, PathBuf};

use super::dag::WorkflowStatus;
use super::recovery::WorkflowRunRecord;

pub const RUNS_TABLE_SQL: &str = "CREATE TABLE IF NOT EXISTS durable_workflow_runs (
    run_id TEXT PRIMARY KEY,
    workflow_id TEXT NOT NULL,
    workspace_id TEXT NOT NULL,
    owner_id TEXT NOT NULL,
    status TEXT NOT NULL,
    payload_json TEXT NOT NULL,
    updated_at TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_durable_workflow_runs_ws_status
    ON durable_workflow_runs(workspace_id, status, updated_at);";
pub use lattice_base::paths::DURABLE_WORKFLOW_DB_FILE_NAME as DATABASE_FILE_NAME;
pub const MIGRATED_SUFFIX: &str = "migrated";

#[derive(Debug, Clone, PartialEq)]
pub struct WorkflowRunSummary {
    pub run_id: String,
    pub workspace_id: String,
    pub owner_id: String,
    pub status: String,
    pub updated_at: f64,
}

macro_rules! connect {
    ($db:expr) => {{
        let conn = lattice_core::db::open_read_write($db).map_err(|e| e.to_string())?;
        conn.execute_batch(RUNS_TABLE_SQL)
            .map_err(|e| e.to_string())?;
        conn
    }};
}

pub(super) fn validate_id(workflow_id: &str) -> Result<&str, String> {
    let trimmed = workflow_id.trim();
    if trimmed.is_empty()
        || !trimmed
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    {
        return Err(format!("invalid workflow_id '{workflow_id}'"));
    }
    Ok(trimmed)
}

pub fn status_label(status: WorkflowStatus) -> String {
    serde_json::to_value(status)
        .ok()
        .and_then(|value| value.as_str().map(str::to_string))
        .unwrap_or_else(|| "unknown".into())
}

fn workspace_of(record: &WorkflowRunRecord) -> String {
    record
        .spec
        .workspace_id
        .as_deref()
        .map(str::trim)
        .filter(|ws| !ws.is_empty())
        .unwrap_or("personal")
        .to_string()
}

#[derive(Debug, Clone)]
pub(super) struct SqliteRuns {
    pub(super) db: PathBuf,
    pub(super) legacy_dir: PathBuf,
}

impl SqliteRuns {
    pub(super) fn legacy_path(&self, workflow_id: &str) -> Result<PathBuf, String> {
        Ok(self
            .legacy_dir
            .join(format!("workflow_{}.json", validate_id(workflow_id)?)))
    }

    pub(super) fn write(&self, record: &WorkflowRunRecord, create: bool) -> Result<(), String> {
        let run_id = validate_id(&record.spec.workflow_id)?.to_string();
        let payload = serde_json::to_string(record).map_err(|e| e.to_string())?;
        let workspace = workspace_of(record);
        let owner = record.spec.user_email.clone().unwrap_or_default();
        let status = status_label(record.status);
        let updated = format!("{:.6}", record.updated_at);
        if create && self.legacy_path(&run_id)?.exists() {
            return Err(format!("workflow '{run_id}' checkpoint already exists"));
        }
        let conn = connect!(&self.db);
        let sql = if create {
            "INSERT INTO durable_workflow_runs
                (run_id, workflow_id, workspace_id, owner_id, status, payload_json, updated_at)
             VALUES (?1, ?1, ?2, ?3, ?4, ?5, ?6)"
        } else {
            "INSERT INTO durable_workflow_runs
                (run_id, workflow_id, workspace_id, owner_id, status, payload_json, updated_at)
             VALUES (?1, ?1, ?2, ?3, ?4, ?5, ?6)
             ON CONFLICT(run_id) DO UPDATE SET
                workspace_id = excluded.workspace_id,
                owner_id = excluded.owner_id,
                status = excluded.status,
                payload_json = excluded.payload_json,
                updated_at = excluded.updated_at"
        };
        conn.execute(
            sql,
            [
                run_id.as_str(),
                workspace.as_str(),
                owner.as_str(),
                status.as_str(),
                payload.as_str(),
                updated.as_str(),
            ],
        )
        .map_err(|e| {
            let text = e.to_string();
            if create && text.contains("UNIQUE") {
                format!("workflow '{run_id}' checkpoint already exists")
            } else {
                text
            }
        })?;
        Ok(())
    }

    pub(super) fn read(&self, workflow_id: &str) -> Result<Option<WorkflowRunRecord>, String> {
        let run_id = validate_id(workflow_id)?;
        let conn = connect!(&self.db);
        let mut statement = conn
            .prepare("SELECT payload_json FROM durable_workflow_runs WHERE run_id = ?1")
            .map_err(|e| e.to_string())?;
        let rows = statement
            .query_map([run_id], |row| row.get::<_, String>(0))
            .map_err(|e| e.to_string())?;
        let mut payloads = Vec::new();
        for row in rows {
            payloads.push(row.map_err(|e| e.to_string())?);
        }
        if let Some(payload) = payloads.into_iter().next() {
            return serde_json::from_str(&payload)
                .map(Some)
                .map_err(|e| e.to_string());
        }
        self.upgrade_legacy(run_id)
    }

    fn upgrade_legacy(&self, workflow_id: &str) -> Result<Option<WorkflowRunRecord>, String> {
        let path = self.legacy_path(workflow_id)?;
        let bytes = match std::fs::read(&path) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error.to_string()),
        };
        let record: WorkflowRunRecord =
            serde_json::from_slice(&bytes).map_err(|e| e.to_string())?;
        self.write(&record, false)?;
        std::fs::rename(
            &path,
            path.with_extension(format!("json.{MIGRATED_SUFFIX}")),
        )
        .map_err(|e| e.to_string())?;
        Ok(Some(record))
    }

    pub(super) fn list(
        &self,
        workspace_id: Option<&str>,
    ) -> Result<Vec<WorkflowRunSummary>, String> {
        self.upgrade_all_legacy()?;
        let conn = connect!(&self.db);
        let mut statement = conn
            .prepare(
                "SELECT run_id, workspace_id, owner_id, status, updated_at FROM durable_workflow_runs
                 WHERE (?1 = '' OR workspace_id = ?1)
                 ORDER BY CAST(updated_at AS REAL) DESC, run_id ASC",
            )
            .map_err(|e| e.to_string())?;
        let rows = statement
            .query_map([workspace_id.unwrap_or_default()], |row| {
                Ok(WorkflowRunSummary {
                    run_id: row.get(0)?,
                    workspace_id: row.get(1)?,
                    owner_id: row.get(2)?,
                    status: row.get(3)?,
                    updated_at: row.get::<_, String>(4)?.parse().unwrap_or(0.0),
                })
            })
            .map_err(|e| e.to_string())?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row.map_err(|e| e.to_string())?);
        }
        Ok(out)
    }

    fn upgrade_all_legacy(&self) -> Result<(), String> {
        let entries = match std::fs::read_dir(&self.legacy_dir) {
            Ok(entries) => entries,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(error) => return Err(error.to_string()),
        };
        for entry in entries {
            let name = entry.map_err(|e| e.to_string())?.file_name();
            let name = name.to_string_lossy();
            if let Some(id) = name
                .strip_prefix("workflow_")
                .and_then(|rest| rest.strip_suffix(".json"))
            {
                if validate_id(id).is_ok() {
                    self.read(id)?;
                }
            }
        }
        Ok(())
    }
}

pub(super) fn database_for(dir: &Path) -> PathBuf {
    dir.join(DATABASE_FILE_NAME)
}

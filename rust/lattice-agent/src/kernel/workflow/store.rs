use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

use serde_json::{json, Value};
use tokio::sync::broadcast;

use super::dag::{WorkflowSpec, WorkflowStatus, WorkflowStepStatus};
use super::executor::WorkflowRunEvent;
use super::recovery::WorkflowRunRecord;
use super::sqlite_store::{database_for, SqliteRuns, WorkflowRunSummary};

const EVENT_CAPACITY: usize = 512;

fn channel_for(db: &Path) -> broadcast::Sender<WorkflowRunEvent> {
    static CHANNELS: OnceLock<Mutex<HashMap<PathBuf, broadcast::Sender<WorkflowRunEvent>>>> =
        OnceLock::new();
    let mut channels = CHANNELS
        .get_or_init(|| Mutex::new(HashMap::new()))
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    channels
        .entry(db.to_path_buf())
        .or_insert_with(|| broadcast::channel(EVENT_CAPACITY).0)
        .clone()
}

#[derive(Debug, Clone)]
pub struct DurableWorkflowStore {
    runs: SqliteRuns,
    events: broadcast::Sender<WorkflowRunEvent>,
}

impl DurableWorkflowStore {
    pub fn new(dir: impl Into<PathBuf>) -> Self {
        let dir = dir.into();
        let db = database_for(&dir);
        Self::with_database(dir, db)
    }

    pub fn with_database(dir: impl Into<PathBuf>, db: impl Into<PathBuf>) -> Self {
        let db = db.into();
        let events = channel_for(&db);
        Self {
            runs: SqliteRuns {
                db,
                legacy_dir: dir.into(),
            },
            events,
        }
    }

    pub fn database_path(&self) -> &std::path::Path {
        &self.runs.db
    }

    pub fn subscribe(&self) -> broadcast::Receiver<WorkflowRunEvent> {
        self.events.subscribe()
    }

    pub(super) fn emit(&self, event: WorkflowRunEvent) {
        let _ = self.events.send(event);
    }

    pub fn save(&self, record: &WorkflowRunRecord) -> Result<(), String> {
        self.runs.write(record, false)
    }

    pub fn create_checkpoint(&self, record: &WorkflowRunRecord) -> Result<(), String> {
        self.runs.write(record, true)
    }

    pub fn read_checkpoint(&self, workflow_id: &str) -> Result<Option<WorkflowRunRecord>, String> {
        self.runs.read(workflow_id)
    }

    pub fn list_runs(&self, workspace_id: Option<&str>) -> Result<Vec<WorkflowRunSummary>, String> {
        self.runs.list(workspace_id)
    }

    pub fn load(
        &self,
        workflow_id: &str,
        now_secs: f64,
    ) -> Result<Option<WorkflowRunRecord>, String> {
        let Some(mut record) = self.read_checkpoint(workflow_id)? else {
            return Ok(None);
        };
        if record.designer_context.is_none() {
            let prev_recoveries = record.crash_recoveries;
            record.recover_after_crash(now_secs);
            if record.crash_recoveries != prev_recoveries {
                self.save(&record)?;
            }
        }
        Ok(Some(record))
    }

    pub fn load_scoped(
        &self,
        workflow_id: &str,
        workspace_id: &str,
        now_secs: f64,
    ) -> Result<Option<WorkflowRunRecord>, String> {
        let Some(record) = self.load(workflow_id, now_secs)? else {
            return Ok(None);
        };
        let record_ws = record
            .spec
            .workspace_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("personal");
        let caller_ws = workspace_id.trim();
        if !caller_ws.is_empty() && record_ws != caller_ws {
            return Err(format!(
                "workspace isolation violation: workflow '{workflow_id}' belongs to '{record_ws}', not '{caller_ws}'"
            ));
        }
        Ok(Some(record))
    }

    pub fn export_redacted_trace(
        &self,
        workflow_id: &str,
        workspace_id: &str,
        now_secs: f64,
    ) -> Result<Value, String> {
        let record = self
            .load_scoped(workflow_id, workspace_id, now_secs)?
            .ok_or_else(|| format!("workflow '{workflow_id}' not found"))?;
        let raw = serde_json::to_value(&record).map_err(|e| e.to_string())?;
        Ok(json!({
            "schema_version": "lattice.workflow.trace.v1",
            "workflow_id": workflow_id,
            "workspace_id": workspace_id,
            "redacted": true,
            "record": lattice_base::redact::redact_pii_and_secrets_value(&raw),
        }))
    }

    pub fn export_handoff(
        &self,
        workflow_id: &str,
        workspace_id: &str,
        from_model: &str,
        now_secs: f64,
    ) -> Result<super::HandoffCheckpoint, String> {
        let record = self
            .load_scoped(workflow_id, workspace_id, now_secs)?
            .ok_or_else(|| format!("workflow '{workflow_id}' not found"))?;
        Ok(super::build_handoff(&record, from_model, now_secs))
    }

    pub fn accept_handoff(
        &self,
        checkpoint: &super::HandoffCheckpoint,
        workspace_id: &str,
        now_secs: f64,
    ) -> Result<Vec<String>, String> {
        let workflow_id = &checkpoint.body.workflow_id;
        let record = self
            .load_scoped(workflow_id, workspace_id, now_secs)?
            .ok_or_else(|| format!("workflow '{workflow_id}' not found"))?;
        super::verify_handoff(checkpoint, &record).map_err(|refusal| refusal.to_string())
    }

    pub fn create(&self, spec: WorkflowSpec, now_secs: f64) -> Result<WorkflowRunRecord, String> {
        let record = WorkflowRunRecord::from_spec(spec, now_secs)?;
        self.create_checkpoint(&record)?;
        Ok(record)
    }

    pub fn approve_step(
        &self,
        workflow_id: &str,
        step_id: &str,
        presented_token: &str,
        user_email: Option<&str>,
        now_secs: f64,
    ) -> Result<WorkflowRunRecord, String> {
        let mut record = self
            .load(workflow_id, now_secs)?
            .ok_or_else(|| format!("workflow '{workflow_id}' not found"))?;
        record.consume_step_approval(step_id, presented_token, user_email, now_secs)?;
        self.save(&record)?;
        Ok(record)
    }

    pub fn cancel(
        &self,
        workflow_id: &str,
        reason: &str,
        now_secs: f64,
    ) -> Result<WorkflowRunRecord, String> {
        let mut record = self
            .load(workflow_id, now_secs)?
            .ok_or_else(|| format!("workflow '{workflow_id}' not found"))?;
        record.status = WorkflowStatus::Cancelled;
        record.cancel_reason = Some(reason.to_string());
        record.pending_approval = None;
        for st in record.steps.values_mut() {
            if matches!(
                st.status,
                WorkflowStepStatus::Pending
                    | WorkflowStepStatus::Running
                    | WorkflowStepStatus::WaitingApproval
            ) {
                st.status = WorkflowStepStatus::Cancelled;
                st.updated_at = now_secs;
            }
        }
        record.updated_at = now_secs;
        self.save(&record)?;
        Ok(record)
    }

    pub fn retry_failed_step(
        &self,
        workflow_id: &str,
        step_id: &str,
        now_secs: f64,
    ) -> Result<WorkflowRunRecord, String> {
        let mut record = self
            .load(workflow_id, now_secs)?
            .ok_or_else(|| format!("workflow '{workflow_id}' not found"))?;
        let st = record
            .steps
            .get_mut(step_id)
            .ok_or_else(|| format!("unknown step '{step_id}'"))?;
        if st.status != WorkflowStepStatus::Failed {
            return Err(format!("step '{step_id}' is not in failed state"));
        }
        if st.attempts > st.spec.max_retries {
            return Err(format!(
                "step '{step_id}' exhausted max_retries ({})",
                st.spec.max_retries
            ));
        }
        st.status = WorkflowStepStatus::Pending;
        st.last_error = None;
        st.updated_at = now_secs;
        record.status = WorkflowStatus::Pending;
        record.updated_at = now_secs;
        self.save(&record)?;
        Ok(record)
    }
}

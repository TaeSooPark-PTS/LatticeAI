use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

use tokio::sync::broadcast;

use super::dag::{WorkflowSpec, WorkflowStatus, WorkflowStepStatus};
use super::executor::WorkflowRunEvent;
use super::recovery::WorkflowRunRecord;
use super::sqlite_store::{database_for, SaveError, SqliteRuns, WorkflowRunSummary};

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

    /// Writes `record` unless the stored run changed since `record` was read.
    pub fn save(&self, record: &mut WorkflowRunRecord) -> Result<(), SaveError> {
        self.runs.write(record)
    }

    pub fn create_checkpoint(&self, record: &mut WorkflowRunRecord) -> Result<(), String> {
        self.runs.create(record)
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
        _now_secs: f64,
    ) -> Result<Option<WorkflowRunRecord>, String> {
        self.read_checkpoint(workflow_id)
    }

    pub(super) fn execution_lock(&self, workflow_id: &str) -> Result<std::fs::File, String> {
        let name = lattice_base::runtime::sha256_text(workflow_id);
        let path = self
            .database_path()
            .with_extension(format!("{name}.run.lock"));
        let file = std::fs::File::options()
            .write(true)
            .create(true)
            .truncate(false)
            .open(path)
            .map_err(|e| e.to_string())?;
        file.try_lock()
            .map_err(|e| format!("Workflow already executing: {e}"))?;
        Ok(file)
    }

    pub(super) fn resume_locked(
        &self,
        workflow_id: &str,
        now_secs: f64,
    ) -> Result<Option<WorkflowRunRecord>, String> {
        loop {
            let Some((mut record, recovered)) = self.recovered(workflow_id, now_secs)? else {
                return Ok(None);
            };
            if recovered {
                match self.save(&mut record) {
                    Err(SaveError::Superseded) => continue,
                    saved => saved?,
                }
            }
            return Ok(Some(record));
        }
    }

    fn recovered(
        &self,
        workflow_id: &str,
        now_secs: f64,
    ) -> Result<Option<(WorkflowRunRecord, bool)>, String> {
        let Some(mut record) = self.read_checkpoint(workflow_id)? else {
            return Ok(None);
        };
        let recoveries = record.crash_recoveries;
        if record.designer_context.is_none() {
            record.recover_after_crash(now_secs);
        }
        let recovered = record.crash_recoveries != recoveries;
        Ok(Some((record, recovered)))
    }

    /// Decides on the run as it is stored and writes the decision. When somebody else wrote in
    /// between, the decision is made again on what they left.
    fn change<T>(
        &self,
        workflow_id: &str,
        now_secs: f64,
        mut decide: impl FnMut(&mut WorkflowRunRecord) -> Result<T, String>,
    ) -> Result<(WorkflowRunRecord, T), String> {
        loop {
            let mut record = self
                .load(workflow_id, now_secs)?
                .ok_or_else(|| format!("workflow '{workflow_id}' not found"))?;
            let decided = decide(&mut record)?;
            match self.save(&mut record) {
                Err(SaveError::Superseded) => {}
                saved => {
                    saved?;
                    return Ok((record, decided));
                }
            }
        }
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
        within(&record, workspace_id)?;
        Ok(Some(record))
    }

    pub fn export_handoff(
        &self,
        workflow_id: &str,
        workspace_id: &str,
        from_model: &str,
        now_secs: f64,
    ) -> Result<super::HandoffCheckpoint, String> {
        let issued = self.change(workflow_id, now_secs, |record| {
            within(record, workspace_id)?;
            Ok(record.issue_handoff(from_model, None, now_secs))
        })?;
        Ok(issued.1)
    }

    pub fn accept_handoff(
        &self,
        checkpoint: &super::HandoffCheckpoint,
        workspace_id: &str,
        now_secs: f64,
    ) -> Result<Vec<String>, String> {
        let accepted = self.change(&checkpoint.body.workflow_id, now_secs, |record| {
            within(record, workspace_id)?;
            record
                .accept_handoff(checkpoint, None, now_secs)
                .map_err(|refusal| refusal.to_string())
        })?;
        Ok(accepted.1)
    }

    pub fn create(&self, spec: WorkflowSpec, now_secs: f64) -> Result<WorkflowRunRecord, String> {
        let mut record = WorkflowRunRecord::from_spec(spec, now_secs)?;
        self.create_checkpoint(&mut record)?;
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
        let approved = self.change(workflow_id, now_secs, |record| {
            record.consume_step_approval(step_id, presented_token, user_email, now_secs)
        })?;
        Ok(approved.0)
    }

    pub fn cancel(
        &self,
        workflow_id: &str,
        reason: &str,
        now_secs: f64,
    ) -> Result<WorkflowRunRecord, String> {
        let cancelled = self.change(workflow_id, now_secs, |record| {
            for step in record.steps.values_mut() {
                if step.status == WorkflowStepStatus::Running {
                    step.status = WorkflowStepStatus::Pending;
                }
            }
            record.mark_cancelled(reason, now_secs);
            Ok(())
        })?;
        Ok(cancelled.0)
    }

    pub fn retry_failed_step(
        &self,
        workflow_id: &str,
        step_id: &str,
        now_secs: f64,
    ) -> Result<WorkflowRunRecord, String> {
        let retried = self.change(workflow_id, now_secs, |record| {
            record.retry(step_id, now_secs)
        })?;
        Ok(retried.0)
    }

    /// Records what `record` has finished on a run that somebody else changed meanwhile, and
    /// answers why the run was cancelled if that is what happened.
    pub(super) fn hand_in(&self, record: &WorkflowRunRecord) -> Result<Option<String>, String> {
        loop {
            let Some(mut stored) = self.read_checkpoint(&record.spec.workflow_id)? else {
                return Err(SaveError::Superseded.into());
            };
            for (key, receipt) in &record.idempotency_ledger {
                let ledger = stored.idempotency_ledger.entry(key.clone());
                ledger.or_insert_with(|| receipt.clone());
            }
            match self.save(&mut stored) {
                Err(SaveError::Superseded) => {}
                saved => {
                    saved?;
                    let cancelled = stored.status == WorkflowStatus::Cancelled;
                    return Ok(cancelled.then(|| stored.cancel_reason.unwrap_or_default()));
                }
            }
        }
    }
}

fn within(record: &WorkflowRunRecord, workspace_id: &str) -> Result<(), String> {
    let workspace = record.spec.workspace_id.as_deref().map(str::trim);
    let workspace = workspace.filter(|id| !id.is_empty()).unwrap_or("personal");
    let caller = workspace_id.trim();
    if caller.is_empty() || workspace == caller {
        return Ok(());
    }
    let workflow_id = &record.spec.workflow_id;
    Err(format!(
        "workspace isolation violation: workflow '{workflow_id}' belongs to '{workspace}', not '{caller}'"
    ))
}

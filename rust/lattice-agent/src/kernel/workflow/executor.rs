use std::collections::HashMap;
use std::future::Future;

use serde::Serialize;
use serde_json::Value;
use tokio::task::JoinSet;

use super::dag::{ExecutionWave, WorkflowStatus, WorkflowStepSpec, WorkflowStepStatus};
use super::recovery::{
    capture_rollback_snapshot, restore_rollback_snapshots, StepReceipt, WorkflowRunRecord,
};
use super::sqlite_store::SaveError;
use super::store::DurableWorkflowStore;

pub const MAX_PARALLEL_STEPS: usize = 4;

#[derive(Debug, Clone, PartialEq)]
pub enum WorkflowAdvanceOutcome {
    Completed {
        workflow_id: String,
    },
    PausedForApproval {
        workflow_id: String,
        step_id: String,
        approval_token: String,
        expires_at: f64,
    },
    Failed {
        workflow_id: String,
        step_id: String,
        error: String,
        rolled_back: bool,
    },
    Cancelled {
        workflow_id: String,
        reason: String,
    },
}

#[derive(Debug, Clone, Default)]
pub struct StepExecOutput {
    pub value: Value,
    pub generated_artifacts: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum WorkflowRunEvent {
    WaveStarted {
        workflow_id: String,
        wave: u32,
        step_ids: Vec<String>,
        parallel: bool,
    },
    StepStarted {
        workflow_id: String,
        step_id: String,
        attempt: u32,
    },
    StepCompleted {
        workflow_id: String,
        step_id: String,
        replayed: bool,
    },
    StepWaitingApproval {
        workflow_id: String,
        step_id: String,
        expires_at: f64,
    },
    StepFailed {
        workflow_id: String,
        step_id: String,
        error: String,
    },
    RunCompleted {
        workflow_id: String,
    },
    RunFailed {
        workflow_id: String,
        step_id: String,
        error: String,
        rolled_back: bool,
    },
    RunCancelled {
        workflow_id: String,
        reason: String,
    },
}

impl WorkflowRunEvent {
    pub fn name(&self) -> &'static str {
        match self {
            Self::WaveStarted { .. } => "wave_started",
            Self::StepStarted { .. } => "step_started",
            Self::StepCompleted { .. } => "step_completed",
            Self::StepWaitingApproval { .. } => "step_waiting_approval",
            Self::StepFailed { .. } => "step_failed",
            Self::RunCompleted { .. } => "run_completed",
            Self::RunFailed { .. } => "run_failed",
            Self::RunCancelled { .. } => "run_cancelled",
        }
    }

    pub fn workflow_id(&self) -> &str {
        match self {
            Self::WaveStarted { workflow_id, .. }
            | Self::StepStarted { workflow_id, .. }
            | Self::StepCompleted { workflow_id, .. }
            | Self::StepWaitingApproval { workflow_id, .. }
            | Self::StepFailed { workflow_id, .. }
            | Self::RunCompleted { workflow_id }
            | Self::RunFailed { workflow_id, .. }
            | Self::RunCancelled { workflow_id, .. } => workflow_id,
        }
    }
}

enum StepGate {
    Paused(WorkflowAdvanceOutcome),
    Replayed,
    Ready(WorkflowStepSpec, String),
}

fn wave_ids(wave: ExecutionWave) -> (Vec<String>, bool) {
    match wave {
        ExecutionWave::ParallelReadOnly(ids) => (ids, true),
        ExecutionWave::SerialStep(id) => (vec![id], false),
    }
}

impl DurableWorkflowStore {
    fn load_for_run(
        &self,
        workflow_id: &str,
        now_secs: f64,
    ) -> Result<Result<WorkflowRunRecord, WorkflowAdvanceOutcome>, String> {
        let record = self
            .resume_locked(workflow_id, now_secs)?
            .ok_or_else(|| format!("workflow '{workflow_id}' not found"))?;
        if record.status == WorkflowStatus::Cancelled {
            let reason = record
                .cancel_reason
                .clone()
                .unwrap_or_else(|| "cancelled".into());
            self.emit(WorkflowRunEvent::RunCancelled {
                workflow_id: workflow_id.to_string(),
                reason: reason.clone(),
            });
            return Ok(Err(WorkflowAdvanceOutcome::Cancelled {
                workflow_id: workflow_id.to_string(),
                reason,
            }));
        }
        Ok(Ok(record))
    }

    fn gate(
        &self,
        record: &mut WorkflowRunRecord,
        step_id: &str,
        now_secs: f64,
    ) -> Result<StepGate, SaveError> {
        let workflow_id = record.spec.workflow_id.clone();
        let spec = record.steps[step_id].spec.clone();
        let key = record.steps[step_id].idempotency_key.clone();
        if spec.requires_approval && !record.steps[step_id].approved {
            let (approval_token, expires_at) = record.request_step_approval(step_id, now_secs)?;
            self.save(record)?;
            self.emit(WorkflowRunEvent::StepWaitingApproval {
                workflow_id: workflow_id.clone(),
                step_id: step_id.to_string(),
                expires_at,
            });
            return Ok(StepGate::Paused(
                WorkflowAdvanceOutcome::PausedForApproval {
                    workflow_id,
                    step_id: step_id.to_string(),
                    approval_token,
                    expires_at,
                },
            ));
        }
        if let Some(receipt) = record.idempotency_ledger.get(&key).cloned() {
            if let Some(state) = record.steps.get_mut(step_id) {
                state.status = WorkflowStepStatus::Completed;
                state.output = Some(receipt.output);
                state.replayed_from_ledger = true;
                state.updated_at = now_secs;
            }
            record.updated_at = now_secs;
            self.save(record)?;
            self.emit(WorkflowRunEvent::StepCompleted {
                workflow_id,
                step_id: step_id.to_string(),
                replayed: true,
            });
            return Ok(StepGate::Replayed);
        }
        Ok(StepGate::Ready(spec, key))
    }

    fn begin(&self, record: &mut WorkflowRunRecord, spec: &WorkflowStepSpec, now_secs: f64) {
        if spec.mutating {
            if let Some(target) = &spec.rollback_path {
                capture_rollback_snapshot(&mut record.rollback_snapshots, target);
            }
        }
        record.status = WorkflowStatus::Running;
        let mut attempt = 0;
        if let Some(state) = record.steps.get_mut(&spec.step_id) {
            state.status = WorkflowStepStatus::Running;
            state.attempts += 1;
            state.updated_at = now_secs;
            attempt = state.attempts;
        }
        self.emit(WorkflowRunEvent::StepStarted {
            workflow_id: record.spec.workflow_id.clone(),
            step_id: spec.step_id.clone(),
            attempt,
        });
    }

    fn succeed(
        &self,
        record: &mut WorkflowRunRecord,
        step_id: &str,
        key: String,
        output: StepExecOutput,
        now_secs: f64,
    ) -> Result<(), SaveError> {
        record.idempotency_ledger.insert(
            key.clone(),
            StepReceipt {
                idempotency_key: key,
                step_id: step_id.to_string(),
                output: output.value.clone(),
                generated_artifacts: output.generated_artifacts,
                completed_at: now_secs,
            },
        );
        if let Some(state) = record.steps.get_mut(step_id) {
            state.status = WorkflowStepStatus::Completed;
            state.output = Some(output.value);
            state.last_error = None;
            state.updated_at = now_secs;
        }
        record.updated_at = now_secs;
        self.save(record)?;
        self.emit(WorkflowRunEvent::StepCompleted {
            workflow_id: record.spec.workflow_id.clone(),
            step_id: step_id.to_string(),
            replayed: false,
        });
        Ok(())
    }

    fn mark_failed(
        &self,
        record: &mut WorkflowRunRecord,
        step_id: &str,
        error: &str,
        now_secs: f64,
    ) {
        if let Some(state) = record.steps.get_mut(step_id) {
            state.status = WorkflowStepStatus::Failed;
            state.last_error = Some(error.to_string());
            state.updated_at = now_secs;
        }
        self.emit(WorkflowRunEvent::StepFailed {
            workflow_id: record.spec.workflow_id.clone(),
            step_id: step_id.to_string(),
            error: error.to_string(),
        });
    }

    fn settle_failure(
        &self,
        record: &mut WorkflowRunRecord,
        step_id: String,
        error: String,
        now_secs: f64,
    ) -> Result<WorkflowAdvanceOutcome, SaveError> {
        let can_still_retry =
            record.steps[&step_id].attempts <= record.steps[&step_id].spec.max_retries;
        let mut rolled_back = false;
        if record.spec.rollback_on_failure && !can_still_retry {
            rolled_back = restore_rollback_snapshots(&record.rollback_snapshots);
            if rolled_back {
                for state in record.steps.values_mut() {
                    if state.spec.mutating && state.status == WorkflowStepStatus::Completed {
                        state.status = WorkflowStepStatus::RolledBack;
                    }
                }
                record.status = WorkflowStatus::RolledBack;
            } else {
                record.status = WorkflowStatus::NeedsReview;
            }
        } else {
            record.status = WorkflowStatus::Failed;
        }
        record.updated_at = now_secs;
        self.save(record)?;
        let workflow_id = record.spec.workflow_id.clone();
        self.emit(WorkflowRunEvent::RunFailed {
            workflow_id: workflow_id.clone(),
            step_id: step_id.clone(),
            error: error.clone(),
            rolled_back,
        });
        Ok(WorkflowAdvanceOutcome::Failed {
            workflow_id,
            step_id,
            error,
            rolled_back,
        })
    }

    fn finish(
        &self,
        record: &mut WorkflowRunRecord,
        now_secs: f64,
    ) -> Result<WorkflowAdvanceOutcome, SaveError> {
        let all_completed = record
            .steps
            .values()
            .all(|s| s.status == WorkflowStepStatus::Completed);
        if !all_completed {
            let reason = "workflow yielded with blocked unfinished steps";
            return Err(SaveError::Failed(reason.into()));
        }
        record.status = WorkflowStatus::Completed;
        record.updated_at = now_secs;
        self.save(record)?;
        let workflow_id = record.spec.workflow_id.clone();
        self.emit(WorkflowRunEvent::RunCompleted {
            workflow_id: workflow_id.clone(),
        });
        Ok(WorkflowAdvanceOutcome::Completed { workflow_id })
    }

    fn announce(&self, record: &WorkflowRunRecord, wave: u32, step_ids: &[String], parallel: bool) {
        self.emit(WorkflowRunEvent::WaveStarted {
            workflow_id: record.spec.workflow_id.clone(),
            wave,
            step_ids: step_ids.to_vec(),
            parallel,
        });
    }

    /// Turns the end of a run into its outcome. A run that somebody else changed meanwhile keeps
    /// what this one finished, so that no step runs twice, and ends as they left it.
    fn conclude(
        &self,
        record: &WorkflowRunRecord,
        ran: Result<WorkflowAdvanceOutcome, SaveError>,
    ) -> Result<WorkflowAdvanceOutcome, String> {
        if ran != Err(SaveError::Superseded) {
            return ran.map_err(String::from);
        }
        let reason = self.hand_in(record)?.ok_or(SaveError::Superseded)?;
        let workflow_id = record.spec.workflow_id.clone();
        self.emit(WorkflowRunEvent::RunCancelled {
            workflow_id: workflow_id.clone(),
            reason: reason.clone(),
        });
        Ok(WorkflowAdvanceOutcome::Cancelled {
            workflow_id,
            reason,
        })
    }

    pub fn run_until_yield<F>(
        &self,
        workflow_id: &str,
        now_secs: f64,
        executor: F,
    ) -> Result<WorkflowAdvanceOutcome, String>
    where
        F: FnMut(&WorkflowStepSpec) -> Result<StepExecOutput, String>,
    {
        let _execution = self.execution_lock(workflow_id)?;
        let mut record = match self.load_for_run(workflow_id, now_secs)? {
            Ok(record) => record,
            Err(outcome) => return Ok(outcome),
        };
        let ran = self.run_steps(&mut record, now_secs, executor);
        self.conclude(&record, ran)
    }

    fn run_steps<F>(
        &self,
        record: &mut WorkflowRunRecord,
        now_secs: f64,
        mut executor: F,
    ) -> Result<WorkflowAdvanceOutcome, SaveError>
    where
        F: FnMut(&WorkflowStepSpec) -> Result<StepExecOutput, String>,
    {
        let mut wave = 0u32;
        while let Some(next) = record.next_wave() {
            wave += 1;
            let (step_ids, parallel) = wave_ids(next);
            self.announce(record, wave, &step_ids, parallel);
            for step_id in step_ids {
                let (spec, key) = match self.gate(record, &step_id, now_secs)? {
                    StepGate::Paused(outcome) => return Ok(outcome),
                    StepGate::Replayed => continue,
                    StepGate::Ready(spec, key) => (spec, key),
                };
                self.begin(record, &spec, now_secs);
                self.save(record)?;
                match executor(&spec) {
                    Ok(output) => self.succeed(record, &step_id, key, output, now_secs)?,
                    Err(error) => {
                        self.mark_failed(record, &step_id, &error, now_secs);
                        return self.settle_failure(record, step_id, error, now_secs);
                    }
                }
            }
        }
        self.finish(record, now_secs)
    }

    pub async fn run_until_yield_parallel<F, Fut>(
        &self,
        workflow_id: &str,
        now_secs: f64,
        executor: F,
    ) -> Result<WorkflowAdvanceOutcome, String>
    where
        F: Fn(WorkflowStepSpec) -> Fut + Clone + Send + Sync + 'static,
        Fut: Future<Output = Result<StepExecOutput, String>> + Send + 'static,
    {
        let _execution = self.execution_lock(workflow_id)?;
        let mut record = match self.load_for_run(workflow_id, now_secs)? {
            Ok(record) => record,
            Err(outcome) => return Ok(outcome),
        };
        let ran = self.run_waves(&mut record, now_secs, executor).await;
        self.conclude(&record, ran)
    }

    async fn run_waves<F, Fut>(
        &self,
        record: &mut WorkflowRunRecord,
        now_secs: f64,
        executor: F,
    ) -> Result<WorkflowAdvanceOutcome, SaveError>
    where
        F: Fn(WorkflowStepSpec) -> Fut + Clone + Send + Sync + 'static,
        Fut: Future<Output = Result<StepExecOutput, String>> + Send + 'static,
    {
        let mut wave = 0u32;
        while let Some(next) = record.next_wave() {
            wave += 1;
            let (step_ids, parallel) = wave_ids(next);
            self.announce(record, wave, &step_ids, parallel);
            let mut ready = Vec::new();
            for step_id in &step_ids {
                match self.gate(record, step_id, now_secs)? {
                    StepGate::Paused(outcome) => return Ok(outcome),
                    StepGate::Replayed => {}
                    StepGate::Ready(spec, key) => ready.push((spec, key)),
                }
            }
            if ready.is_empty() {
                continue;
            }
            for (spec, _) in &ready {
                self.begin(record, spec, now_secs);
            }
            self.save(record)?;
            let failure = self
                .drain_wave(record, ready, executor.clone(), now_secs)
                .await?;
            if let Some((step_id, error)) = failure {
                return self.settle_failure(record, step_id, error, now_secs);
            }
        }
        self.finish(record, now_secs)
    }

    async fn drain_wave<F, Fut>(
        &self,
        record: &mut WorkflowRunRecord,
        ready: Vec<(WorkflowStepSpec, String)>,
        executor: F,
        now_secs: f64,
    ) -> Result<Option<(String, String)>, SaveError>
    where
        F: Fn(WorkflowStepSpec) -> Fut + Clone + Send + Sync + 'static,
        Fut: Future<Output = Result<StepExecOutput, String>> + Send + 'static,
    {
        let mut pending = ready.into_iter();
        let mut running: JoinSet<Result<StepExecOutput, String>> = JoinSet::new();
        let mut owners: HashMap<tokio::task::Id, (String, String)> = HashMap::new();
        let mut failure: Option<(String, String)> = None;
        let mut unsaved: Option<SaveError> = None;
        let spawn = |running: &mut JoinSet<Result<StepExecOutput, String>>,
                     owners: &mut HashMap<tokio::task::Id, (String, String)>,
                     (spec, key): (WorkflowStepSpec, String)| {
            let step_id = spec.step_id.clone();
            let run = executor.clone();
            let handle = running.spawn(async move { run(spec).await });
            owners.insert(handle.id(), (step_id, key));
        };
        for job in pending.by_ref().take(MAX_PARALLEL_STEPS) {
            spawn(&mut running, &mut owners, job);
        }
        while let Some(joined) = running.join_next_with_id().await {
            let (id, result) = match joined {
                Ok((id, result)) => (id, result),
                Err(error) => (error.id(), Err(format!("step task aborted: {error}"))),
            };
            let Some((step_id, key)) = owners.remove(&id) else {
                continue;
            };
            let saved = match result {
                Ok(output) => self.succeed(record, &step_id, key, output, now_secs),
                Err(error) => {
                    self.mark_failed(record, &step_id, &error, now_secs);
                    record.updated_at = now_secs;
                    failure.get_or_insert((step_id, error));
                    self.save(record)
                }
            };
            if let Err(error) = saved {
                unsaved.get_or_insert(error);
            }
            if failure.is_none() && unsaved.is_none() {
                if let Some(job) = pending.next() {
                    spawn(&mut running, &mut owners, job);
                }
            }
        }
        if let Some(error) = unsaved {
            return Err(error);
        }
        for (spec, _) in pending {
            if let Some(state) = record.steps.get_mut(&spec.step_id) {
                state.status = WorkflowStepStatus::Pending;
                state.attempts = state.attempts.saturating_sub(1);
                state.updated_at = now_secs;
            }
        }
        Ok(failure)
    }
}

pub fn event_payload(event: &WorkflowRunEvent) -> Value {
    serde_json::to_value(event).unwrap_or(Value::Null)
}

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, Weak};

use lattice_agent::kernel::workflow::{
    DurableWorkflowStore, SaveError, StepErrorKind, StepReceipt, WorkflowRunRecord, WorkflowSpec,
    WorkflowStatus, WorkflowStepSpec, WorkflowStepStatus,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use super::executor::{
    evaluate_condition, execute_step, remember_result, requires_approval, step_id, step_kind,
    store_data_dir, ToolContext, WorkflowPath,
};
use super::proofs;
use super::store::WorkflowStore;
use super::time::{now_epoch, now_iso};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum RunError {
    Missing,
    Conflict,
    Persistence,
}

#[derive(Serialize, Deserialize)]
pub(super) struct DesignerContext {
    definition: Value,
    pub(super) inputs: Value,
    created_at: String,
    current: Option<usize>,
    pub(super) order: Vec<String>,
    pub(super) retries: HashMap<String, u32>,
    pub(super) started_at: HashMap<String, f64>,
}

#[derive(Default)]
pub(super) struct Activity {
    executing: bool,
}

impl Activity {
    pub(super) fn is_executing(&self) -> bool {
        self.executing
    }
}

type RunActivities = HashMap<(PathBuf, String), Weak<Mutex<Activity>>>;

pub(super) fn activity(store: &WorkflowStore, id: &str) -> Arc<Mutex<Activity>> {
    static ACTIVITIES: Mutex<Option<RunActivities>> = Mutex::new(None);
    let mut guard = ACTIVITIES.lock().unwrap_or_else(|error| error.into_inner());
    let locks = guard.get_or_insert_with(HashMap::new);
    locks.retain(|_, entry| entry.strong_count() > 0);
    let key = (store.os.data_dir().to_path_buf(), id.into());
    if let Some(lock) = locks.get(&key).and_then(Weak::upgrade) {
        return lock;
    }
    let lock = Arc::new(Mutex::new(Activity::default()));
    locks.insert(key, Arc::downgrade(&lock));
    lock
}

pub(super) fn checkpoints(store: &WorkflowStore) -> DurableWorkflowStore {
    DurableWorkflowStore::new(store_data_dir(store).join("durable_workflows"))
}

pub(super) fn context(record: &WorkflowRunRecord) -> Result<DesignerContext, RunError> {
    serde_json::from_value(record.designer_context.clone().ok_or(RunError::Conflict)?)
        .map_err(|_| RunError::Persistence)
}

fn save_context(record: &mut WorkflowRunRecord, context: &DesignerContext) -> Result<(), RunError> {
    record.designer_context =
        Some(serde_json::to_value(context).map_err(|_| RunError::Persistence)?);
    record.updated_at = now_epoch();
    Ok(())
}

pub(super) fn current_step(record: &WorkflowRunRecord) -> Option<&WorkflowStepSpec> {
    record
        .steps
        .values()
        .find(|step| {
            matches!(
                step.status,
                WorkflowStepStatus::WaitingApproval | WorkflowStepStatus::Failed
            )
        })
        .map(|step| &step.spec)
}

pub(super) fn load(store: &WorkflowStore, id: &str) -> Result<WorkflowRunRecord, RunError> {
    let record = checkpoints(store)
        .read_checkpoint(id)
        .map_err(|_| RunError::Persistence)?
        .ok_or(RunError::Persistence)?;
    if record.designer_context.is_none() || record.spec.workflow_id != id {
        return Err(RunError::Persistence);
    }
    let workspace = record
        .spec
        .workspace_id
        .as_deref()
        .ok_or(RunError::Missing)?;
    let history = store
        .get_workflow_run(id, workspace)
        .map_err(|_| RunError::Missing)?;
    if history["durable_id"].as_str() != Some(id)
        || history["user_email"].as_str() != record.spec.user_email.as_deref()
    {
        return Err(RunError::Missing);
    }
    Ok(record)
}

pub(super) fn save(store: &WorkflowStore, record: &mut WorkflowRunRecord) -> Result<(), RunError> {
    let saved = checkpoints(store).save(record);
    let id = &record.spec.workflow_id;
    let scope = record.spec.workspace_id.as_deref().unwrap_or("personal");
    match saved {
        Ok(()) => {}
        Err(SaveError::Superseded) => return Err(RunError::Conflict),
        Err(SaveError::Failed(_)) => {
            warn_history(store, id, scope);
            return Err(RunError::Persistence);
        }
    }
    let context = context(record)?;
    let results: Vec<_> = context
        .order
        .iter()
        .filter_map(|id| record.steps.get(id))
        .filter_map(|step| record.idempotency_ledger.get(&step.idempotency_key))
        .map(|receipt| receipt.output.clone())
        .collect();
    let status = history_status(record, &results);
    let mut timeline = vec![
        json!({"event": "workflow_started", "status": "queued", "timestamp": context.created_at}),
    ];
    timeline.extend(results.iter().map(|result| {
        let mut frame = result.clone();
        frame["event"] = json!("step_completed");
        frame
    }));
    let pause = if record.status == WorkflowStatus::WaitingApproval {
        current_step(record)
            .map(|step| json!({"node": step.step_id}))
            .unwrap_or(Value::Null)
    } else {
        Value::Null
    };
    if !matches!(
        status,
        "queued" | "running" | "awaiting_approval" | "cancelling"
    ) {
        timeline
            .push(json!({"event": "workflow_finished", "status": status, "timestamp": now_iso()}));
    }
    if store
        .update_workflow_run(
            id,
            scope,
            &[
                ("status", json!(status)),
                ("execution_mode", json!("async")),
                ("inputs", context.inputs.clone()),
                ("definition", context.definition.clone()),
                ("started_at", json!(context.created_at)),
                (
                    "retries",
                    json!(context.retries.values().copied().sum::<u32>()),
                ),
                ("outputs", json!({"steps": results})),
                ("timeline", json!(timeline)),
                ("pause", pause),
                ("checkpoint_warning", Value::Null),
            ],
        )
        .is_err()
    {
        warn_history(store, id, scope);
        return Err(RunError::Persistence);
    }
    Ok(())
}

fn warn_history(store: &WorkflowStore, id: &str, scope: &str) {
    let _ = store.update_workflow_run(
        id,
        scope,
        &[
            ("status", json!("needs_review")),
            ("checkpoint_warning", json!(true)),
        ],
    );
}

fn history_status(record: &WorkflowRunRecord, results: &[Value]) -> &'static str {
    match record.status {
        WorkflowStatus::Pending => "queued",
        WorkflowStatus::Running if record.cancel_reason.is_some() => "cancelling",
        WorkflowStatus::Running => "running",
        WorkflowStatus::WaitingApproval => "awaiting_approval",
        WorkflowStatus::Completed if results.iter().any(|step| step["status"] == "manual") => {
            "partial"
        }
        WorkflowStatus::Completed => "ok",
        WorkflowStatus::PartialSuccess => "partial",
        WorkflowStatus::Failed | WorkflowStatus::RolledBack => "failed",
        WorkflowStatus::NeedsReview => "needs_review",
        WorkflowStatus::Cancelled => "cancelled",
    }
}

pub(crate) fn start_run(
    store: &WorkflowStore,
    workflow: &Value,
    scope: &str,
    user_email: Option<&str>,
    inputs: Value,
    tools: Option<&ToolContext<'_>>,
    data_dir: Option<&Path>,
) -> Value {
    let workflow_id = workflow["id"].as_str().unwrap_or_default();
    let name = workflow["name"].as_str().unwrap_or("workflow");
    let path = WorkflowPath::new(workflow);
    let steps: Vec<WorkflowStepSpec> = path
        .steps
        .iter()
        .map(|step| {
            let kind = step_kind(step);
            let config = &step["config"];
            WorkflowStepSpec {
                step_id: step_id(step),
                title: kind.clone(),
                action: kind.clone(),
                args: config.clone(),
                depends_on: vec![],
                mutating: is_mutating(&kind, config, step),
                requires_approval: requires_approval(step),
                max_retries: config["max_retries"].as_u64().unwrap_or(0).min(10) as u32,
                rollback_path: None,
                consulted_node_ids: Vec::new(),
            }
        })
        .collect();
    let probe_spec = WorkflowSpec {
        workflow_id: "probe".to_string(),
        goal: name.to_string(),
        user_email: user_email.map(str::to_string),
        workspace_id: Some(scope.to_string()),
        rollback_on_failure: false,
        steps: steps.clone(),
    };
    if WorkflowRunRecord::from_spec(probe_spec, now_epoch()).is_err() {
        return json!({
            "id": "",
            "status": "failed",
            "invalid_definition": true,
        });
    }
    let run = match store.try_record_workflow_run(
        workflow_id,
        name,
        "queued",
        vec![json!({"event": "workflow_started", "status": "queued", "timestamp": now_iso()})],
        json!({}),
        user_email,
        scope,
        None,
    ) {
        Ok(run) => run,
        Err(_) => {
            return json!({
                "id": "",
                "status": "needs_review",
                "checkpoint_warning": true,
            });
        }
    };
    let mut accepted = serde_json::to_value(run).unwrap_or_default();
    accepted["execution_mode"] = json!("async");
    accepted["inputs"] = inputs.clone();
    accepted["updated_at"] = accepted["created_at"].clone();
    let id = accepted["id"].as_str().unwrap_or_default().to_string();
    if store.get_workflow_run(&id, scope).is_err() {
        accepted["checkpoint_warning"] = json!(true);
        accepted["status"] = json!("needs_review");
        return accepted;
    }
    let spec = WorkflowSpec {
        workflow_id: id.clone(),
        goal: name.to_string(),
        user_email: user_email.map(str::to_string),
        workspace_id: Some(scope.to_string()),
        rollback_on_failure: false,
        steps,
    };
    let checkpoint = (|| {
        let mut record =
            WorkflowRunRecord::from_spec(spec, now_epoch()).map_err(|_| RunError::Conflict)?;
        save_context(
            &mut record,
            &DesignerContext {
                definition: workflow.clone(),
                inputs,
                created_at: accepted["created_at"]
                    .as_str()
                    .unwrap_or_default()
                    .to_string(),
                current: path.entry(),
                order: Vec::new(),
                retries: HashMap::new(),
                started_at: HashMap::new(),
            },
        )?;
        checkpoints(store)
            .create_checkpoint(&mut record)
            .map_err(|_| RunError::Persistence)?;
        drive(store, &id, tools, data_dir)
    })();
    if checkpoint.is_err() {
        warn_history(store, &id, scope);
        accepted["checkpoint_warning"] = json!(true);
        accepted["status"] = json!("needs_review");
    }
    accepted
}

fn is_mutating(kind: &str, config: &Value, step: &Value) -> bool {
    match kind {
        "trigger" | "condition" | "approval" => false,
        "tool" => !super::executor::tool_is_read_only(step, config),
        "output" => super::executor::output_writes_timeline(step, config),
        _ => true,
    }
}

pub(super) fn retryable(record: &WorkflowRunRecord, context: &DesignerContext, step: &str) -> bool {
    record.status == WorkflowStatus::Failed
        && record
            .steps
            .get(step)
            .is_some_and(|step| step.status == WorkflowStepStatus::Failed && !step.spec.mutating)
        && context.retries.get(step).copied().unwrap_or(0) < 3
}

pub(super) fn recover(
    store: &WorkflowStore,
    record: &mut WorkflowRunRecord,
) -> Result<(), RunError> {
    let mut recovered = false;
    for step in record
        .steps
        .values_mut()
        .filter(|step| step.status == WorkflowStepStatus::Running)
    {
        recovered = true;
        if let Some(receipt) = record.idempotency_ledger.get(&step.idempotency_key) {
            step.output = Some(receipt.output.clone());
            step.replayed_from_ledger = true;
            step.status = WorkflowStepStatus::Completed;
        } else if step.spec.mutating {
            step.status = WorkflowStepStatus::Failed;
            record.status = WorkflowStatus::NeedsReview;
        } else {
            step.status = WorkflowStepStatus::Pending;
        }
    }
    if recovered {
        if record.status == WorkflowStatus::Running {
            record.status = WorkflowStatus::Pending;
        }
        record.crash_recoveries += 1;
        record.updated_at = now_epoch();
        if record.status == WorkflowStatus::Pending && record.cancel_reason.is_some() {
            record.mark_cancelled("cancelled", now_epoch());
        }
        save(store, record)?;
    }
    Ok(())
}

struct ExecutingGuard<'a>(&'a Arc<Mutex<Activity>>, bool);

impl<'a> ExecutingGuard<'a> {
    fn finish(mut self) -> std::sync::MutexGuard<'a, Activity> {
        self.1 = false;
        let mut control = self.0.lock().unwrap_or_else(|error| error.into_inner());
        control.executing = false;
        control
    }
}

impl Drop for ExecutingGuard<'_> {
    fn drop(&mut self) {
        if self.1 {
            let mut control = self.0.lock().unwrap_or_else(|error| error.into_inner());
            control.executing = false;
        }
    }
}

fn drive(
    store: &WorkflowStore,
    id: &str,
    tools: Option<&ToolContext<'_>>,
    data_dir: Option<&Path>,
) -> Result<(), RunError> {
    let activity = activity(store, id);
    loop {
        let mut control = activity.lock().unwrap_or_else(|error| error.into_inner());
        if control.executing {
            return Ok(());
        }
        let mut record = load(store, id)?;
        recover(store, &mut record)?;
        if record.status != WorkflowStatus::Pending {
            return Ok(());
        }
        let mut ctx = context(&record)?;
        let path = WorkflowPath::new(&ctx.definition);
        let Some(index) = ctx.current else {
            record.status = WorkflowStatus::Completed;
            return save(store, &mut record);
        };
        let step = &path.steps[index];
        let sid = step_id(step);
        let state = &record.steps[&sid];
        let spec = state.spec.clone();
        let key = state.idempotency_key.clone();
        if let Some(receipt) = record.idempotency_ledger.get(&key) {
            let branch = if spec.action == "condition" {
                receipt.output["result"].as_bool()
            } else {
                None
            };
            ctx.current = path.next(index, branch);
            if ctx.current == Some(index) {
                ctx.current = None;
            }
            save_context(&mut record, &ctx)?;
            save(store, &mut record)?;
            continue;
        }
        if !state.approved {
            record
                .request_step_approval(&sid, now_epoch())
                .map_err(|_| RunError::Persistence)?;
            return save(store, &mut record);
        }
        let now = now_epoch();
        let state = record.steps.get_mut(&sid).ok_or(RunError::Persistence)?;
        state.attempts += 1;
        state.status = WorkflowStepStatus::Running;
        state.updated_at = now;
        record.status = WorkflowStatus::Running;
        ctx.started_at.insert(sid.clone(), now);
        if !ctx.order.contains(&sid) {
            ctx.order.push(sid.clone());
        }
        let mut values = ctx.inputs.as_object().cloned().unwrap_or_default();
        for receipt in record.idempotency_ledger.values() {
            remember_result(&mut values, &receipt.output);
        }
        let branch = (spec.action == "condition").then(|| evaluate_condition(step, &values));
        let next = path
            .next(index, branch)
            .filter(|index| !ctx.order.contains(&step_id(&path.steps[*index])));
        let step = step.clone();
        save_context(&mut record, &ctx)?;
        save(store, &mut record)?;
        control.executing = true;
        drop(control);
        let executing_guard = ExecutingGuard(&activity, true);

        let result = match spec.action.as_str() {
            "condition" => json!({"status": "ok", "result": branch}),
            "approval" => json!({"status": "ok"}),
            _ => proofs::proven(store, &record, &spec, &step, &ctx, || {
                execute_step(
                    &step,
                    &spec.action,
                    &ctx.inputs,
                    tools,
                    data_dir,
                    record.spec.workspace_id.as_deref().unwrap_or("personal"),
                    record.spec.user_email.as_deref(),
                    store,
                )
            }),
        };

        let _control = executing_guard.finish();
        let ended = EndedStep {
            step: sid,
            key,
            result,
            next,
        };
        if !settle(store, id, &ended, &mut ctx)? {
            return Ok(());
        }
    }
}

struct EndedStep {
    step: String,
    key: String,
    result: Value,
    next: Option<usize>,
}

/// Writes how a step ended on the run as it is stored now, and answers whether the run goes on
/// here. When another process changed the run while the step ran, its decision stands and only the
/// receipt is added, so that the step does not run twice.
fn settle(
    store: &WorkflowStore,
    id: &str,
    ended: &EndedStep,
    ctx: &mut DesignerContext,
) -> Result<bool, RunError> {
    loop {
        let mut record = load(store, id)?;
        let state = record.steps.get(&ended.step).ok_or(RunError::Persistence)?;
        let ours = state.status == WorkflowStepStatus::Running;
        if ours {
            ended.write(&mut record, ctx)?;
            save_context(&mut record, ctx)?;
        } else if !ended.receipt(&mut record) {
            return Ok(false);
        }
        match save(store, &mut record) {
            Err(RunError::Conflict) => {}
            saved => return saved.map(|()| ours && record.status == WorkflowStatus::Pending),
        }
    }
}

impl EndedStep {
    fn failed(&self) -> bool {
        self.result["status"] == "failed"
    }

    fn receipt(&self, record: &mut WorkflowRunRecord) -> bool {
        if self.failed() || record.idempotency_ledger.contains_key(&self.key) {
            return false;
        }
        let Some(action) = record.steps.get(&self.step).map(|step| &step.spec.action) else {
            return false;
        };
        let result = &self.result;
        let output = json!({
            "node": self.step, "type": action, "status": result["status"],
            "detail": result["detail"], "result": result["result"], "timestamp": now_iso(),
        });
        let made = result["result"]["node_id"].as_str();
        let made = made.filter(|_| action == "graph").map(str::to_owned);
        record.idempotency_ledger.insert(
            self.key.clone(),
            StepReceipt {
                idempotency_key: self.key.clone(),
                step_id: self.step.clone(),
                generated_artifacts: made.into_iter().collect(),
                output,
                completed_at: now_epoch(),
            },
        );
        true
    }

    fn write(
        &self,
        record: &mut WorkflowRunRecord,
        ctx: &mut DesignerContext,
    ) -> Result<(), RunError> {
        let now = now_epoch();
        self.receipt(record);
        let receipt = record.idempotency_ledger.get(&self.key);
        let output = receipt.map(|receipt| receipt.output.clone());
        let state = record.steps.get_mut(&self.step);
        let state = state.ok_or(RunError::Persistence)?;
        state.updated_at = now;
        if self.failed() {
            state.status = WorkflowStepStatus::Failed;
            state.last_error = Some("workflow.step_failed".into());
            let detail = self.result["detail"].as_str().unwrap_or_default();
            record.status = if state.spec.mutating {
                WorkflowStatus::NeedsReview
            } else if state.attempts <= state.spec.max_retries
                && StepErrorKind::classify(detail).is_retryable()
            {
                state.status = WorkflowStepStatus::Pending;
                WorkflowStatus::Pending
            } else {
                WorkflowStatus::Failed
            };
        } else {
            state.status = WorkflowStepStatus::Completed;
            state.output = output;
            ctx.current = self.next;
            record.status = if self.next.is_some() {
                WorkflowStatus::Pending
            } else {
                WorkflowStatus::Completed
            };
        }
        if record.cancel_reason.is_some() && record.status == WorkflowStatus::Pending {
            record.mark_cancelled("cancelled", now);
        }
        Ok(())
    }
}

pub(super) fn inspect(store: &WorkflowStore, id: &str) -> Result<WorkflowRunRecord, RunError> {
    let activity = activity(store, id);
    let control = activity.lock().unwrap_or_else(|error| error.into_inner());
    let mut record = load(store, id)?;
    if !control.executing {
        recover(store, &mut record)?;
    }
    Ok(record)
}

pub(super) enum Action<'a> {
    Challenge(&'a str),
    Approve(&'a str, &'a str, &'a str),
    Retry(&'a str),
    Resume,
    Stop,
}

pub(super) fn control(
    store: &WorkflowStore,
    id: &str,
    action: Action<'_>,
    tools: Option<&ToolContext<'_>>,
) -> Result<Value, RunError> {
    let activity = activity(store, id);
    let guard = activity.lock().unwrap_or_else(|error| error.into_inner());
    let mut record = load(store, id)?;
    if !guard.executing {
        recover(store, &mut record)?;
    }
    let now = now_epoch();
    match action {
        Action::Challenge(step) if record.status == WorkflowStatus::WaitingApproval => {
            let (token, expires_at) = record
                .request_step_approval(step, now)
                .map_err(|_| RunError::Conflict)?;
            save(store, &mut record)?;
            return Ok(json!({"step_id": step, "approval_token": token, "expires_at": expires_at}));
        }
        Action::Approve(step, token, email) => {
            record
                .consume_step_approval(step, token, Some(email), now)
                .map_err(|_| RunError::Conflict)?;
        }
        Action::Retry(step) => {
            let mut ctx = context(&record)?;
            if !retryable(&record, &ctx, step) {
                return Err(RunError::Conflict);
            }
            *ctx.retries.entry(step.into()).or_default() += 1;
            let state = record.steps.get_mut(step).ok_or(RunError::Conflict)?;
            state.status = WorkflowStepStatus::Pending;
            state.last_error = None;
            record.status = WorkflowStatus::Pending;
            save_context(&mut record, &ctx)?;
        }
        Action::Resume if record.status == WorkflowStatus::Pending => {}
        Action::Stop
            if matches!(
                record.status,
                WorkflowStatus::Pending | WorkflowStatus::Running | WorkflowStatus::WaitingApproval
            ) && record.cancel_reason.is_none() =>
        {
            if guard.executing {
                record.cancel_reason = Some("cancelled".into());
                record.updated_at = now;
            } else {
                record.mark_cancelled("cancelled", now);
            }
            save(store, &mut record)?;
            return Ok(
                json!({"stopped": true, "run_id": id, "status": history_status(&record, &[])}),
            );
        }
        _ => return Err(RunError::Conflict),
    }
    save(store, &mut record)?;
    drop(guard);
    drive(store, id, tools, Some(&store_data_dir(store)))?;
    let scope = record.spec.workspace_id.as_deref().unwrap_or("personal");
    let run = store
        .get_workflow_run(id, scope)
        .map_err(|_| RunError::Missing)?;
    Ok(json!({"run": run, "resumed": true}))
}

#[cfg(test)]
#[path = "inspector_tests.rs"]
mod tests;

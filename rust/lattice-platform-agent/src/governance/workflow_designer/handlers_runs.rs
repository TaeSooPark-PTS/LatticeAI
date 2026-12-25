use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::{header, HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use lattice_agent::kernel::workflow::{WorkflowRunRecord, WorkflowStatus, WorkflowStepStatus};
use lattice_auth::messages::{http_error, resolve_language, translate};
use lattice_auth::{AuthState, Identity};
use serde::Serialize;
use serde_json::{json, Value};

use super::durable_runs::{self, Action, RunError};
use super::executor::ToolContext;
use super::handlers::parse_object;
use super::{require_user, WorkflowDesignerState, DEFAULT_WORKSPACE_ID};
use lattice_platform::workspace::orgs;
use lattice_platform::workspace::store::WorkspaceOsStore;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Access {
    Owner,
    Admin,
}

pub(super) fn access(
    state: &WorkflowDesignerState,
    user: &Identity,
    run: &Value,
) -> Option<Access> {
    access_for(&state.auth, &state.store.os, user, run)
}

fn access_for(
    auth: &AuthState,
    store: &WorkspaceOsStore,
    user: &Identity,
    run: &Value,
) -> Option<Access> {
    let workspace = run["workspace_id"].as_str().unwrap_or(DEFAULT_WORKSPACE_ID);
    let user_id = auth.users().load().user_id_for_email(Some(&user.email));
    let role = orgs::get_member_role(store, workspace, user_id.as_deref())
        .ok()
        .flatten()?;
    let raw_owner = run["user_email"].as_str();
    let owner = raw_owner.unwrap_or("");
    if owner == user.email
        && (raw_owner.is_none() || !owner.is_empty() || run["durable_id"].is_string())
    {
        return Some(Access::Owner);
    }
    if !owner.is_empty()
        && user_id.is_some()
        && workspace != DEFAULT_WORKSPACE_ID
        && matches!(role.as_str(), "admin" | "owner")
    {
        return Some(Access::Admin);
    }
    None
}

pub(crate) fn history_for_viewer(
    auth: &AuthState,
    store: &WorkspaceOsStore,
    user: &Identity,
    run: Value,
) -> Option<Value> {
    match access_for(auth, store, user, &run)? {
        Access::Owner => Some(run),
        Access::Admin => Some(json!({
            "id": run["id"], "workflow_id": run["workflow_id"], "workspace_id": run["workspace_id"],
            "status": run["status"], "created_at": run["created_at"], "started_at": run["started_at"],
            "completed_at": run["completed_at"], "name": run["name"], "durable_id": run["durable_id"],
        })),
    }
}

pub(super) fn error(error: RunError, headers: &HeaderMap) -> Response {
    let (status, key) = match error {
        RunError::Missing => (StatusCode::NOT_FOUND, "workflow.run_not_found"),
        RunError::Conflict => (StatusCode::CONFLICT, "workflow.transition_conflict"),
        RunError::Persistence => (
            StatusCode::SERVICE_UNAVAILABLE,
            "workflow.checkpoint_failed",
        ),
    };
    http_error(status, key, resolve_language(headers))
}

pub(super) fn authorized_run(
    state: &WorkflowDesignerState,
    headers: &HeaderMap,
    id: &str,
    owner_only: bool,
) -> Result<(Identity, Value, Access), Response> {
    let identity = require_user(state, headers)?;
    let run = state
        .store
        .find_workflow_run(id)
        .ok_or_else(|| error(RunError::Missing, headers))?;
    let access = access(state, &identity, &run)
        .filter(|access| !owner_only || *access == Access::Owner)
        .ok_or_else(|| error(RunError::Missing, headers))?;
    Ok((identity, run, access))
}

#[derive(Serialize)]
struct StepView {
    id: String,
    kind: String,
    status: WorkflowStepStatus,
    attempts: u32,
    manual_retries: u32,
    manual_retries_remaining: u32,
    started_at: Option<f64>,
    finished_at: Option<f64>,
    error: Option<String>,
    receipt_count: usize,
    brain_references: Vec<String>,
    can_approve: bool,
    can_retry: bool,
}

#[derive(Serialize)]
struct RunView {
    run_id: String,
    durable_id: Option<String>,
    status: String,
    updated_at: Option<f64>,
    warning: Option<String>,
    receipt_count: usize,
    can_cancel: bool,
    can_resume: bool,
    can_hand_over: bool,
    holder: Option<String>,
    steps: Vec<StepView>,
}

pub(super) fn no_cache(payload: impl Serialize) -> Response {
    let mut response = Json(payload).into_response();
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

fn safe_kind(value: &str) -> &str {
    if super::NODE_TYPES.contains(&value) || matches!(value, "approval" | "graph" | "notification")
    {
        value
    } else {
        "unknown"
    }
}

fn visible_references(
    state: &WorkflowDesignerState,
    viewer: &Identity,
    record: &WorkflowRunRecord,
    mut nodes: Vec<String>,
) -> Vec<String> {
    if nodes.is_empty() {
        return nodes;
    }
    nodes.sort_unstable();
    nodes.dedup();
    let allowed = lattice_graph_store::workspace_scope(
        record.spec.workspace_id.as_deref(),
        Some(&viewer.email),
    );
    let Ok(conn) = lattice_base::store::open_read_only(&state.graph_db) else {
        return Vec::new();
    };
    lattice_graph_store::filter_scoped_nodes(&conn, nodes, allowed.as_ref(), false, String::clone)
        .unwrap_or_default()
}

fn run_view(
    state: &WorkflowDesignerState,
    id: &str,
    history: &Value,
    user: &Identity,
    access: Access,
    lang: &str,
) -> Result<RunView, RunError> {
    let mut view = RunView {
        run_id: id.to_string(),
        durable_id: history["durable_id"].as_str().map(str::to_string),
        status: legacy_status(history["status"].as_str()).into(),
        updated_at: None,
        warning: None,
        receipt_count: 0,
        can_cancel: false,
        can_resume: false,
        can_hand_over: false,
        holder: None,
        steps: Vec::new(),
    };
    if view.durable_id.is_none() {
        for entry in history["timeline"].as_array().into_iter().flatten() {
            if entry["event"] == "step_completed" {
                if let Some(id) = entry["node"].as_str() {
                    let status = if entry["status"] == "failed" {
                        WorkflowStepStatus::Failed
                    } else {
                        WorkflowStepStatus::Completed
                    };
                    view.steps.push(StepView {
                        id: id.to_string(),
                        kind: safe_kind(entry["type"].as_str().unwrap_or_default()).into(),
                        status,
                        attempts: 1,
                        manual_retries: 0,
                        manual_retries_remaining: 0,
                        started_at: None,
                        finished_at: None,
                        error: (status == WorkflowStepStatus::Failed)
                            .then(|| translate("workflow.step_failed", lang)),
                        receipt_count: 0,
                        brain_references: Vec::new(),
                        can_approve: false,
                        can_retry: false,
                    });
                }
            }
        }
        return Ok(view);
    }
    let record = match durable_runs::inspect(&state.store, id) {
        Ok(record) => record,
        Err(RunError::Persistence) => {
            view.status = "needs_review".into();
            view.warning = Some(translate("workflow.checkpoint_failed", lang));
            return Ok(view);
        }
        Err(error) => return Err(error),
    };
    if record.spec.user_email.as_deref() != history["user_email"].as_str()
        || record.spec.workspace_id.as_deref() != history["workspace_id"].as_str()
    {
        return Err(RunError::Missing);
    }
    let ctx = durable_runs::context(&record)?;
    let owner = access == Access::Owner;
    view.status = if record.status == WorkflowStatus::Running && record.cancel_reason.is_some() {
        "cancelling".into()
    } else {
        serde_json::to_value(record.status)
            .ok()
            .and_then(|value| value.as_str().map(str::to_string))
            .unwrap_or_else(|| "unknown".to_string())
    };
    view.updated_at = Some(record.updated_at);
    view.receipt_count = record.idempotency_ledger.len();
    if record.status == WorkflowStatus::NeedsReview {
        view.warning = Some(translate("workflow.recovery_required", lang));
    } else if history["checkpoint_warning"] == true {
        view.warning = Some(translate("workflow.checkpoint_failed", lang));
    }
    view.can_cancel = matches!(
        record.status,
        WorkflowStatus::Pending | WorkflowStatus::Running | WorkflowStatus::WaitingApproval
    ) && record.cancel_reason.is_none();
    view.can_resume = owner && record.status == WorkflowStatus::Pending;
    view.can_hand_over = owner && super::handoffs::can_hand_over(&record);
    view.holder = record.holder().map(str::to_owned);
    let ordered = ctx.order.iter().chain(
        record
            .spec
            .steps
            .iter()
            .map(|step| &step.step_id)
            .filter(|id| !ctx.order.contains(id)),
    );
    for id in ordered {
        let step = &record.steps[id];
        let receipt = record.idempotency_ledger.get(&step.idempotency_key);
        let refs = receipt
            .into_iter()
            .flat_map(|receipt| receipt.generated_artifacts.iter().cloned())
            .chain(step.spec.consulted_node_ids.iter().cloned())
            .collect();
        let manual_retries = ctx.retries.get(id).copied().unwrap_or(0);
        view.steps.push(StepView {
            id: id.clone(),
            kind: safe_kind(&step.spec.action).into(),
            status: step.status,
            attempts: step.attempts,
            manual_retries,
            manual_retries_remaining: 3u32.saturating_sub(manual_retries),
            started_at: ctx.started_at.get(id).copied(),
            finished_at: receipt
                .map(|receipt| receipt.completed_at)
                .or_else(|| (step.status == WorkflowStepStatus::Failed).then_some(step.updated_at)),
            error: (step.status == WorkflowStepStatus::Failed)
                .then(|| translate("workflow.step_failed", lang)),
            receipt_count: usize::from(receipt.is_some()),
            brain_references: visible_references(state, user, &record, refs),
            can_approve: owner
                && record.status == WorkflowStatus::WaitingApproval
                && step.status == WorkflowStepStatus::WaitingApproval,
            can_retry: owner && durable_runs::retryable(&record, &ctx, id),
        });
    }
    Ok(view)
}

fn legacy_status(status: Option<&str>) -> &str {
    match status {
        Some(
            status @ ("ok" | "partial" | "failed" | "interrupted" | "cancelled" | "rejected"
            | "queued" | "running" | "awaiting_approval" | "cancelling" | "needs_review"),
        ) => status,
        _ => "unknown",
    }
}

pub(super) async fn inspect(
    State(state): State<WorkflowDesignerState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Response, Response> {
    let (identity, run, access) = authorized_run(&state, &headers, &id, false)?;
    let lang = resolve_language(&headers).to_string();
    let response_headers = headers.clone();
    let view =
        tokio::task::spawn_blocking(move || run_view(&state, &id, &run, &identity, access, &lang))
            .await
            .map_err(|_| error(RunError::Persistence, &response_headers))?
            .map_err(|err| error(err, &response_headers))?;
    Ok(no_cache(view))
}

#[derive(Serialize)]
struct Trace {
    schema_version: &'static str,
    run_id: String,
    durable_id: Option<String>,
    status: String,
    updated_at: Option<f64>,
    receipt_count: usize,
    steps: Vec<StepView>,
}

pub(super) async fn proof(
    State(state): State<WorkflowDesignerState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Response, Response> {
    authorized_run(&state, &headers, &id, false)?;
    let failed = || error(RunError::Persistence, &headers);
    let view = tokio::task::spawn_blocking(move || {
        lattice_auth::step_proof::view(&super::executor::store_data_dir(&state.store), &id)
    })
    .await
    .map_err(|_| failed())?
    .map_err(|_| failed())?;
    Ok(no_cache(view))
}

pub(super) async fn trace(
    State(state): State<WorkflowDesignerState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Response, Response> {
    let (identity, run, access) = authorized_run(&state, &headers, &id, false)?;
    let lang = resolve_language(&headers).to_string();
    let response_headers = headers.clone();
    let view =
        tokio::task::spawn_blocking(move || run_view(&state, &id, &run, &identity, access, &lang))
            .await
            .map_err(|_| error(RunError::Persistence, &response_headers))?
            .map_err(|err| error(err, &response_headers))?;
    let steps = view
        .steps
        .into_iter()
        .map(|mut step| {
            step.can_approve = false;
            step.can_retry = false;
            step
        })
        .collect();
    Ok(no_cache(Trace {
        schema_version: "lattice.workflow.trace.v2",
        run_id: view.run_id,
        durable_id: view.durable_id,
        status: view.status,
        updated_at: view.updated_at,
        receipt_count: view.receipt_count,
        steps,
    }))
}

pub(super) async fn transition(
    state: WorkflowDesignerState,
    headers: HeaderMap,
    id: String,
    change: Change,
) -> Result<Response, Response> {
    let (identity, run, _) =
        authorized_run(&state, &headers, &id, !matches!(change, Change::Stop))?;
    if run["durable_id"].as_str() != Some(&id) {
        return Err(error(RunError::Conflict, &headers));
    }
    let response_headers = headers.clone();
    let result = tokio::task::spawn_blocking(move || {
        let action = match &change {
            Change::Approval(step, None) => Action::Challenge(step),
            Change::Approval(step, Some(token)) => Action::Approve(step, token, &identity.email),
            Change::Retry(step) => Action::Retry(step),
            Change::Stop => Action::Stop,
            Change::Resume => Action::Resume,
        };
        let mut tool_headers = HeaderMap::new();
        if let Some(workspace) = run["workspace_id"]
            .as_str()
            .and_then(|value| value.parse().ok())
        {
            tool_headers.insert("x-workspace-id", workspace);
        }
        let tools = state.tools.as_deref().map(|tools| ToolContext {
            tools,
            identity: &identity,
            headers: &tool_headers,
        });
        durable_runs::control(&state.store, &id, action, tools.as_ref())
    })
    .await
    .map_err(|_| error(RunError::Persistence, &response_headers))?;
    result
        .map(no_cache)
        .map_err(|err| error(err, &response_headers))
}

pub(super) enum Change {
    Approval(String, Option<String>),
    Retry(String),
    Stop,
    Resume,
}

pub(super) async fn approve(
    State(state): State<WorkflowDesignerState>,
    headers: HeaderMap,
    Path((id, step)): Path<(String, String)>,
    body: Bytes,
) -> Result<Response, Response> {
    let token = if body.is_empty() {
        None
    } else {
        let body = parse_object(&body)?;
        match body.get("approval_token") {
            None => None,
            Some(token) => Some(
                token
                    .as_str()
                    .ok_or_else(|| error(RunError::Conflict, &headers))?
                    .to_string(),
            ),
        }
    };
    transition(state, headers, id, Change::Approval(step, token)).await
}

pub(super) async fn retry(
    State(state): State<WorkflowDesignerState>,
    headers: HeaderMap,
    Path((id, step)): Path<(String, String)>,
) -> Result<Response, Response> {
    transition(state, headers, id, Change::Retry(step)).await
}

pub(super) async fn stop(
    State(state): State<WorkflowDesignerState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Response, Response> {
    transition(state, headers, id, Change::Stop).await
}

pub(super) async fn resume(
    State(state): State<WorkflowDesignerState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Response, Response> {
    transition(state, headers, id, Change::Resume).await
}

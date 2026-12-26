//! Handing a run from one agent to another agent of this installation.
//!
//! The checkpoint leaves and comes back over HTTP, so nothing it says is trusted: the run's own
//! record decides whether it is accepted, and only the steps that are left may run next.

use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use lattice_agent::kernel::multi_agent::{AgentRole, RoleToolScope};
use lattice_agent::kernel::workflow::{
    HandoffCheckpoint, HandoffRefusal, WorkflowRunRecord, WorkflowStatus,
};
use lattice_auth::messages::{resolve_language, translate};
use serde::Serialize;
use serde_json::{json, Value};

use super::durable_runs::{activity, load, recover, save, RunError};
use super::handlers::parse_object;
use super::handlers_runs::{authorized_run, error, no_cache, transition, Change};
use super::store::WorkflowStore;
use super::time::now_epoch;
use super::WorkflowDesignerState;
use crate::toolsurface::agent_registry::enabled_agent_type;

const FIRST_HOLDER: &str = "agent:executor";

enum Refused {
    Run(RunError),
    Handoff(HandoffRefusal),
    UnknownAgent,
    UnfitAgent,
}

impl From<RunError> for Refused {
    fn from(error: RunError) -> Self {
        Self::Run(error)
    }
}

impl Refused {
    fn respond(self, headers: &HeaderMap) -> Response {
        let (status, key, code, steps) = match self {
            Self::Run(run) => return error(run, headers),
            Self::UnknownAgent => (
                StatusCode::NOT_FOUND,
                "workflow.handoff_agent_unknown",
                "agent_unknown",
                Vec::new(),
            ),
            Self::UnfitAgent => (
                StatusCode::CONFLICT,
                "workflow.handoff_agent_unfit",
                "agent_unfit",
                Vec::new(),
            ),
            Self::Handoff(refusal) => {
                let code = refusal.code();
                let (key, steps) = match refusal {
                    HandoffRefusal::Incomplete(steps) => ("workflow.handoff_incomplete", steps),
                    HandoffRefusal::Diverged(steps) => ("workflow.handoff_refused", steps),
                    _ => ("workflow.handoff_refused", Vec::new()),
                };
                (StatusCode::CONFLICT, key, code, steps)
            }
        };
        let text = translate(key, resolve_language(headers));
        let body = json!({"detail": text, "code": code, "steps": steps});
        (status, Json(body)).into_response()
    }
}

pub(super) fn can_hand_over(record: &WorkflowRunRecord) -> bool {
    matches!(
        record.status,
        WorkflowStatus::Pending | WorkflowStatus::WaitingApproval | WorkflowStatus::Failed
    ) && record.cancel_reason.is_none()
}

fn scope_of(agent_type: &str) -> RoleToolScope {
    RoleToolScope::for_role(match agent_type {
        "planner" => AgentRole::Planner,
        "researcher" => AgentRole::Researcher,
        "reviewer" | "release" => AgentRole::Reviewer,
        _ => AgentRole::Executor,
    })
}

/// An agent that only reads cannot take over steps that change something.
fn check_agent(
    state: &WorkflowDesignerState,
    record: &WorkflowRunRecord,
    agent: &str,
) -> Result<(), Refused> {
    let kind = enabled_agent_type(&state.agents, agent).ok_or(Refused::UnknownAgent)?;
    let changes = record.steps.values().any(|step| {
        step.spec.mutating
            && !record
                .idempotency_ledger
                .contains_key(&step.idempotency_key)
    });
    if changes && !scope_of(&kind).can_write_files {
        return Err(Refused::UnfitAgent);
    }
    Ok(())
}

fn with_waiting_run<T>(
    store: &WorkflowStore,
    id: &str,
    work: impl FnOnce(&mut WorkflowRunRecord) -> Result<T, Refused>,
) -> Result<T, Refused> {
    let activity = activity(store, id);
    let guard = activity.lock().unwrap_or_else(|held| held.into_inner());
    let mut record = load(store, id)?;
    if guard.is_executing() {
        return Err(RunError::Conflict.into());
    }
    recover(store, &mut record)?;
    if !can_hand_over(&record) {
        return Err(RunError::Conflict.into());
    }
    let done = work(&mut record)?;
    save(store, &mut record)?;
    Ok(done)
}

async fn blocking<T: Send + 'static>(
    headers: &HeaderMap,
    work: impl FnOnce() -> Result<T, Refused> + Send + 'static,
) -> Result<T, Response> {
    tokio::task::spawn_blocking(work)
        .await
        .map_err(|_| error(RunError::Persistence, headers))?
        .map_err(|refused| refused.respond(headers))
}

fn text<'a>(body: &'a serde_json::Map<String, Value>, key: &str) -> Option<&'a str> {
    body.get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|text| !text.is_empty())
}

/// Writes a checkpoint of a waiting run for `to_agent`.
pub(super) async fn issue(
    State(state): State<WorkflowDesignerState>,
    headers: HeaderMap,
    Path(id): Path<String>,
    body: Bytes,
) -> Result<Response, Response> {
    authorized_run(&state, &headers, &id, true)?;
    let body = parse_object(&body)?;
    let agent = text(&body, "to_agent")
        .ok_or_else(|| Refused::UnknownAgent.respond(&headers))?
        .to_owned();
    let handoff = blocking(&headers, move || {
        with_waiting_run(&state.store, &id, |record| {
            check_agent(&state, record, &agent)?;
            let from = record.holder().unwrap_or(FIRST_HOLDER).to_owned();
            Ok(record.issue_handoff(&from, Some(&agent), now_epoch()))
        })
    })
    .await?;
    Ok(no_cache(json!({ "handoff": handoff })))
}

#[derive(Serialize)]
struct Accepted {
    run_id: String,
    holder: String,
    completed: Vec<String>,
    remaining: Vec<String>,
}

/// Takes over a run for `agent` when the checkpoint fits the run, and goes on with what is left.
pub(super) async fn accept(
    State(state): State<WorkflowDesignerState>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, Response> {
    super::require_user(&state, &headers)?;
    let body = parse_object(&body)?;
    let handoff: HandoffCheckpoint =
        serde_json::from_value(body.get("handoff").cloned().unwrap_or_default())
            .map_err(|_| Refused::Handoff(HandoffRefusal::WrongSchema).respond(&headers))?;
    let agent = text(&body, "agent")
        .ok_or_else(|| Refused::UnknownAgent.respond(&headers))?
        .to_owned();
    let id = handoff.body.workflow_id.clone();
    authorized_run(&state, &headers, &id, true)?;
    let (runs, run) = (state.clone(), id.clone());
    let (accepted, goes_on) = blocking(&headers, move || {
        with_waiting_run(&runs.store, &run, |record| {
            check_agent(&runs, record, &agent)?;
            let remaining = record
                .accept_handoff(&handoff, Some(&agent), now_epoch())
                .map_err(Refused::Handoff)?;
            let completed = handoff.body.completed.iter();
            let accepted = Accepted {
                run_id: run.clone(),
                holder: agent.clone(),
                completed: completed.map(|step| step.step_id.clone()).collect(),
                remaining,
            };
            Ok((accepted, record.status == WorkflowStatus::Pending))
        })
    })
    .await?;
    if goes_on {
        transition(state, headers, id, Change::Resume).await?;
    }
    Ok(no_cache(accepted))
}

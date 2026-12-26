use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};
use std::time::Duration;

use axum::body::{Body, Bytes};
use axum::extract::{Path as AxumPath, State};
use axum::http::{header, HeaderMap, StatusCode, Uri};
use axum::response::Response;
use futures_core::Stream;
use lattice_agent::kernel::multi_agent_runner::{
    is_terminal_status, parse_roles, MultiAgentEvent, MultiAgentRunConfig, MultiAgentRunner,
};
use lattice_agent::surface::looproutes::{body_run_scope, LoopConfig};
use lattice_auth::Identity;
use lattice_harness_api::exec::Priority;
use serde_json::{json, Value};
use tokio::sync::mpsc;

use super::multi_agent_registry::{InsertError, Lookup, RunAccess, RunAccessPolicy, RunOwner};
use super::multi_agent_worker::{build_worker, ExecutionMode, LiveLlmContext};
use super::{loop_readiness, AgentsState};
use crate::toolsurface::mcp::{detail, parse_json_object, require_user};

pub use super::multi_agent_registry::MultiAgentRegistry;

const ACCESS_RECHECK: Duration = Duration::from_millis(500);
const NOT_FOUND: &str = "multi-agent run not found";

struct MultiAgentSseStream {
    rx: mpsc::Receiver<Result<Bytes, std::io::Error>>,
}

impl Stream for MultiAgentSseStream {
    type Item = Result<Bytes, std::io::Error>;

    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        Pin::new(&mut self.rx).poll_recv(cx)
    }
}

fn json_ok_value(status: StatusCode, value: &Value) -> Response {
    let text = serde_json::to_string(value).unwrap_or_else(|_| "{}".into());
    lattice_auth::response::json_response(status, &text, None)
}

enum RequestedMode {
    Live,
    Mock,
}

fn requested_mode(parsed: &Value) -> Result<RequestedMode, Response> {
    let mode = match parsed.get("mode") {
        None | Some(Value::Null) => RequestedMode::Live,
        Some(Value::String(raw)) => match raw.trim().to_ascii_lowercase().as_str() {
            "" | "live" => RequestedMode::Live,
            "mock" | "deterministic" => RequestedMode::Mock,
            other => {
                return Err(detail(
                    StatusCode::BAD_REQUEST,
                    &format!("unknown mode '{other}'; expected live or mock"),
                ))
            }
        },
        Some(_) => return Err(detail(StatusCode::BAD_REQUEST, "mode must be a string")),
    };
    let has_overrides = parsed
        .get("role_outputs")
        .is_some_and(|value| value.as_object().is_none_or(|map| !map.is_empty()));
    if has_overrides && !matches!(mode, RequestedMode::Mock) {
        return Err(detail(
            StatusCode::BAD_REQUEST,
            "role_outputs is only accepted with mode=mock",
        ));
    }
    if has_overrides && !parsed["role_outputs"].is_object() {
        return Err(detail(
            StatusCode::BAD_REQUEST,
            "role_outputs must be an object keyed by role",
        ));
    }
    Ok(mode)
}

/// The loaded model bound to one run, or nothing when no model is ready.
pub(crate) async fn live_context(
    parent: Option<&lattice_harness_api::exec::ExecContext>,
    state: &AgentsState,
    identity: &Identity,
    workspace_id: &str,
    run_id: &str,
    source: &str,
) -> Option<LiveLlmContext> {
    let worker = state
        .loop_config
        .as_ref()
        .map(LoopConfig::worker)
        .or_else(|| {
            state
                .worker
                .as_ref()
                .map(|w| lattice_agent::seam::worker::WorkerClient::new(w.origin()))
        })?;
    let (ready, _, current_model) = loop_readiness(state).await;
    let scope = body_run_scope(
        format!("multi-agent-{run_id}"),
        Some(identity.email.as_str()),
        Some(identity.role.as_str()),
        Some(workspace_id),
    );
    ready.then(|| LiveLlmContext {
        worker: worker.within(scope.bind(parent, Priority::Agent)),
        model_id: current_model,
        source: source.to_owned(),
    })
}

fn body_workspace(parsed: &Value) -> Option<&str> {
    parsed
        .get("workspace_id")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

pub(super) async fn multi_agent_run(
    State(state): State<AgentsState>,
    parent: Option<axum::Extension<lattice_harness_api::exec::ExecContext>>,
    headers: HeaderMap,
    uri: Uri,
    body: Bytes,
) -> Response {
    let identity = match require_user(&state.auth, &headers) {
        Ok(identity) => identity,
        Err(r) => return r,
    };
    let parsed = match parse_json_object(&body) {
        Ok(v) => v,
        Err(r) => return r,
    };
    let goal = parsed
        .get("goal")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_string();
    if goal.is_empty() {
        return detail(StatusCode::BAD_REQUEST, "goal is required");
    }
    let source = parsed
        .get("source_text")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .trim();
    if source.len() > 16384 {
        return detail(StatusCode::BAD_REQUEST, "source_text exceeds 16384 bytes");
    }
    let raw_roles: Vec<String> = parsed
        .get("roles")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default();
    let roles = match parse_roles(&raw_roles) {
        Ok(r) => r,
        Err(err) => return detail(StatusCode::BAD_REQUEST, &err),
    };
    let requested = match requested_mode(&parsed) {
        Ok(mode) => mode,
        Err(r) => return r,
    };
    let workspace =
        match lattice_auth::requested_workspace(&headers, uri.query(), body_workspace(&parsed)) {
            Ok(ws) => ws.unwrap_or_else(|| "personal".into()),
            Err(r) => return r,
        };
    let policy = &state.multi_agent_access;
    let Some(owner) = policy.authorize_create(&identity, &workspace) else {
        return detail(StatusCode::FORBIDDEN, "workspace access denied");
    };
    let run_id = parsed
        .get("run_id")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| state.multi_agent.next_id());
    let mut cfg = MultiAgentRunConfig::new(run_id.clone(), goal, owner.workspace_id.clone());
    cfg.roles = roles;
    if let Some(steps) = parsed.get("max_budget_steps").and_then(Value::as_u64) {
        cfg = cfg.with_max_budget_steps(steps as usize);
    }
    let runner = Arc::new(MultiAgentRunner::new(cfg));
    match state
        .multi_agent
        .insert(owner.clone(), Arc::clone(&runner), &identity, policy)
    {
        Ok(()) => {}
        Err(InsertError::Duplicate) => {
            return detail(StatusCode::CONFLICT, "run_id is already in use");
        }
        Err(InsertError::TooManyActive) => {
            return detail(
                StatusCode::TOO_MANY_REQUESTS,
                "too many multi-agent runs are active; stop one and retry",
            );
        }
    }
    let mode = match requested {
        RequestedMode::Mock => {
            ExecutionMode::Mock(parsed.get("role_outputs").cloned().unwrap_or(json!({})))
        }
        RequestedMode::Live => ExecutionMode::Live(
            live_context(
                parent.as_deref(),
                &state,
                &identity,
                &owner.workspace_id,
                &run_id,
                source,
            )
            .await,
        ),
    };
    let execution_mode = mode.label();
    let worker = build_worker(owner.workspace_id, mode);
    let wait = parsed.get("wait").and_then(Value::as_bool).unwrap_or(false);
    if wait {
        let view = runner.run(worker).await;
        return json_ok_value(
            StatusCode::OK,
            &json!({ "run": view, "execution_mode": execution_mode }),
        );
    }
    let bg_runner = Arc::clone(&runner);
    lattice_base::resource::tasks::spawn(
        "agents.multi",
        lattice_base::resource::WorkClass::Interactive,
        async move {
            bg_runner.run(worker).await;
        },
    );
    json_ok_value(
        StatusCode::ACCEPTED,
        &json!({
            "run_id": run_id,
            "run": runner.snapshot(),
            "execution_mode": execution_mode,
        }),
    )
}

pub(super) async fn multi_agent_list(
    State(state): State<AgentsState>,
    headers: HeaderMap,
) -> Response {
    let identity = match require_user(&state.auth, &headers) {
        Ok(identity) => identity,
        Err(r) => return r,
    };
    let runs = state.multi_agent.list(&identity, &state.multi_agent_access);
    json_ok_value(StatusCode::OK, &json!({ "runs": runs }))
}

fn lookup(state: &AgentsState, identity: &Identity, run_id: &str, access: RunAccess) -> Lookup {
    state
        .multi_agent
        .find(run_id, identity, &state.multi_agent_access, access)
}

pub(super) async fn multi_agent_detail(
    State(state): State<AgentsState>,
    headers: HeaderMap,
    AxumPath(run_id): AxumPath<String>,
) -> Response {
    let identity = match require_user(&state.auth, &headers) {
        Ok(identity) => identity,
        Err(r) => return r,
    };
    match lookup(&state, &identity, &run_id, RunAccess::Read) {
        Lookup::Found(runner, _) => {
            json_ok_value(StatusCode::OK, &json!({ "run": runner.snapshot() }))
        }
        Lookup::Forbidden | Lookup::Missing => detail(StatusCode::NOT_FOUND, NOT_FOUND),
    }
}

pub(super) async fn multi_agent_stop(
    State(state): State<AgentsState>,
    headers: HeaderMap,
    AxumPath(run_id): AxumPath<String>,
) -> Response {
    let identity = match require_user(&state.auth, &headers) {
        Ok(identity) => identity,
        Err(r) => return r,
    };
    match lookup(&state, &identity, &run_id, RunAccess::Control) {
        Lookup::Found(runner, _) => {
            runner.cancel();
            json_ok_value(
                StatusCode::OK,
                &json!({ "stopped": true, "run_id": run_id, "run": runner.snapshot() }),
            )
        }
        Lookup::Forbidden => detail(
            StatusCode::FORBIDDEN,
            "only the run owner or a workspace member with write access can stop this run",
        ),
        Lookup::Missing => detail(StatusCode::NOT_FOUND, NOT_FOUND),
    }
}

struct Watch {
    policy: RunAccessPolicy,
    identity: Identity,
    owner: RunOwner,
}

impl Watch {
    fn allowed(&self) -> bool {
        self.policy
            .allows(&self.identity, &self.owner, RunAccess::Read)
    }
}

fn frame(event: &str, data: &str) -> Result<Bytes, std::io::Error> {
    Ok(Bytes::from(format!("event: {event}\ndata: {data}\n\n")))
}

pub(super) async fn multi_agent_events(
    State(state): State<AgentsState>,
    headers: HeaderMap,
    AxumPath(run_id): AxumPath<String>,
) -> Response {
    let identity = match require_user(&state.auth, &headers) {
        Ok(identity) => identity,
        Err(r) => return r,
    };
    let (runner, owner) = match lookup(&state, &identity, &run_id, RunAccess::Read) {
        Lookup::Found(runner, owner) => (runner, owner),
        Lookup::Forbidden | Lookup::Missing => return detail(StatusCode::NOT_FOUND, NOT_FOUND),
    };
    let watch = Watch {
        policy: state.multi_agent_access.clone(),
        identity,
        owner,
    };
    let mut sub = runner.subscribe();
    let view = runner.snapshot();
    let (tx, rx) = mpsc::channel::<Result<Bytes, std::io::Error>>(64);
    lattice_base::resource::tasks::spawn(
        "agents.multi",
        lattice_base::resource::WorkClass::Interactive,
        async move {
            let initial = serde_json::to_string(&view).unwrap_or_else(|_| "{}".into());
            if tx.send(frame("snapshot", &initial)).await.is_err() {
                return;
            }
            if is_terminal_status(&view.status) {
                return;
            }
            let mut recheck = tokio::time::interval(ACCESS_RECHECK);
            recheck.tick().await;
            loop {
                let next = tokio::select! {
                    received = sub.recv() => Some(received),
                    _ = recheck.tick() => None,
                };
                if !watch.allowed() {
                    let _ = tx
                        .send(frame("access_revoked", r#"{"detail":"access revoked"}"#))
                        .await;
                    break;
                }
                let Some(received) = next else {
                    if tx.is_closed() {
                        break;
                    }
                    continue;
                };
                match received {
                    Ok(ev) => {
                        let mut payload = serde_json::to_value(&ev).unwrap_or_else(|_| json!({}));
                        payload["run"] = json!(runner.snapshot());
                        if tx
                            .send(frame(ev.name(), &payload.to_string()))
                            .await
                            .is_err()
                        {
                            break;
                        }
                        if matches!(
                            ev,
                            MultiAgentEvent::RunCompleted { .. }
                                | MultiAgentEvent::RunFailed { .. }
                        ) {
                            break;
                        }
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                }
            }
        },
    );
    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, "text/event-stream; charset=utf-8")
        .header(header::CACHE_CONTROL, "no-cache")
        .header("x-accel-buffering", "no")
        .body(Body::from_stream(MultiAgentSseStream { rx }))
        .unwrap_or_else(|_| Response::new(Body::empty()))
}

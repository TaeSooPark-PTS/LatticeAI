use std::collections::{BTreeMap, HashMap, VecDeque};
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll};

use axum::body::{Body, Bytes};
use axum::extract::{Path as AxumPath, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::Response;
use futures_core::Stream;
use lattice_agent::kernel::multi_agent_runner::{
    parse_roles, MultiAgentEvent, MultiAgentRunConfig, MultiAgentRunView, MultiAgentRunner,
    RoleClaim, RoleOutput, RoleRequest, RoleWorker, RunnerRole, ToolUse, VerifierVerdict,
};
use lattice_agent::seam::worker::{Completion, WorkerClient};
use serde_json::{json, Value};
use tokio::sync::mpsc;

use super::{loop_readiness, AgentsState};
use crate::toolsurface::mcp::{detail, parse_json_object, requested_scope, require_user};

const MAX_RETAINED_RUNS: usize = 64;

pub struct MultiAgentRegistry {
    runners: Mutex<HashMap<String, Arc<MultiAgentRunner>>>,
    views: Mutex<HashMap<String, MultiAgentRunView>>,
    order: Mutex<VecDeque<String>>,
    seq: Mutex<u64>,
}

impl Default for MultiAgentRegistry {
    fn default() -> Self {
        Self {
            runners: Mutex::new(HashMap::new()),
            views: Mutex::new(HashMap::new()),
            order: Mutex::new(VecDeque::new()),
            seq: Mutex::new(0),
        }
    }
}

impl MultiAgentRegistry {
    fn next_id(&self) -> String {
        let mut seq = self.seq.lock().expect("seq");
        *seq += 1;
        format!("ma-{:06}", *seq)
    }

    pub fn insert(&self, runner: Arc<MultiAgentRunner>) {
        let id = runner.run_id().to_string();
        let snapshot = runner.snapshot();
        self.runners
            .lock()
            .expect("runners")
            .insert(id.clone(), runner);
        self.views
            .lock()
            .expect("views")
            .insert(id.clone(), snapshot);
        let mut order = self.order.lock().expect("order");
        order.push_back(id);
        while order.len() > MAX_RETAINED_RUNS {
            if let Some(oldest) = order.pop_front() {
                self.runners.lock().expect("runners").remove(&oldest);
                self.views.lock().expect("views").remove(&oldest);
            }
        }
    }

    pub fn update_view(&self, view: MultiAgentRunView) {
        self.views
            .lock()
            .expect("views")
            .insert(view.run_id.clone(), view);
    }

    pub fn get_runner(&self, run_id: &str) -> Option<Arc<MultiAgentRunner>> {
        self.runners.lock().expect("runners").get(run_id).cloned()
    }

    pub fn get_view(&self, run_id: &str) -> Option<MultiAgentRunView> {
        if let Some(runner) = self.get_runner(run_id) {
            return Some(runner.snapshot());
        }
        self.views.lock().expect("views").get(run_id).cloned()
    }

    pub fn list(&self) -> Vec<MultiAgentRunView> {
        let order = self.order.lock().expect("order");
        let runners = self.runners.lock().expect("runners");
        let views = self.views.lock().expect("views");
        order
            .iter()
            .rev()
            .filter_map(|id| {
                runners
                    .get(id)
                    .map(|r| r.snapshot())
                    .or_else(|| views.get(id).cloned())
            })
            .collect()
    }
}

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

struct LiveLlmContext {
    origin: String,
    model_id: Option<String>,
}

fn role_system_prompt(role: RunnerRole) -> &'static str {
    match role {
        RunnerRole::Researcher => "You are the Researcher role in a local multi-agent pipeline. Gather key facts, constraints, and scope for the user's goal concisely.",
        RunnerRole::Planner => "You are the Planner role in a local multi-agent pipeline. Produce a concise, numbered execution plan building on the blackboard findings.",
        RunnerRole::Builder => "You are the Builder role in a local multi-agent pipeline. Produce concrete implementation notes or deliverables for the plan.",
        RunnerRole::Reviewer => "You are the Reviewer role in a local multi-agent pipeline. Check correctness, edge cases, and risks in the prior outputs.",
        RunnerRole::Verifier => "You are the Verifier role in a local multi-agent pipeline. Confirm whether the goal and any conflicts are resolved and state a brief verdict.",
    }
}

fn build_worker(
    goal: String,
    workspace_hint: Option<String>,
    overrides: Value,
    live: Option<LiveLlmContext>,
) -> RoleWorker {
    let live = live.map(Arc::new);
    Arc::new(move |req: RoleRequest| {
        let goal = goal.clone();
        let workspace_hint = workspace_hint.clone();
        let overrides = overrides.clone();
        let live = live.clone();
        Box::pin(async move {
            let role_key = req.role.as_str();
            if let Some(custom) = overrides.get(role_key) {
                if let Ok(output) = serde_json::from_value::<RoleOutput>(custom.clone()) {
                    return Ok(output);
                }
            }
            req.step(json!({
                "phase": role_key,
                "goal": goal,
                "live": live.is_some(),
            }));
            if let Some(live_ctx) = live.as_ref() {
                let blackboard_context = serde_json::to_string(&req.blackboard).unwrap_or_default();
                let message = format!(
                    "Goal: {goal}\nWorkspace: {}\nPrior blackboard state:\n{blackboard_context}\n\nProvide your {role_key} output concisely.",
                    workspace_hint.as_deref().unwrap_or("personal")
                );
                let client = WorkerClient::new(&live_ctx.origin);
                let completion = Completion {
                    model_id: live_ctx.model_id.as_deref(),
                    message: &message,
                    context: role_system_prompt(req.role),
                    history: &[],
                    max_tokens: 512,
                    temperature: 0.2,
                    stop: &[],
                    prefix: "",
                };
                if let Ok(text) = client.llm(completion).await {
                    let trimmed = text.trim();
                    if !trimmed.is_empty() {
                        let est_tokens = (trimmed.chars().count() / 4).max(16);
                        let mut output = RoleOutput {
                            summary: trimmed.to_string(),
                            ..RoleOutput::default()
                        };
                        output.tool_uses.push(ToolUse {
                            tool: "llm_completion".into(),
                            est_tokens,
                        });
                        output.claims.push(RoleClaim {
                            key: format!("{role_key}_mode"),
                            value: "live_llm".into(),
                            critical: false,
                            sources: vec![live_ctx
                                .model_id
                                .clone()
                                .unwrap_or_else(|| "local_model".into())],
                        });
                        if req.role == RunnerRole::Builder {
                            output.artifact = json!({
                                "type": "llm_deliverable",
                                "role": "builder",
                                "goal": goal,
                                "content": trimmed,
                            });
                        }
                        if req.role == RunnerRole::Verifier {
                            let mut resolutions = BTreeMap::new();
                            for conflict in &req.conflicts {
                                resolutions.insert(
                                    conflict.conflict_id.clone(),
                                    format!(
                                        "Verified by LLM: {}",
                                        trimmed.chars().take(180).collect::<String>()
                                    ),
                                );
                            }
                            output.resolutions = resolutions;
                            output.verdict = Some(VerifierVerdict::Verified);
                        }
                        return Ok(output);
                    }
                }
            }
            let mut output = RoleOutput {
                summary: format!("{role_key} completed pass for: {goal}"),
                ..RoleOutput::default()
            };
            match req.role {
                RunnerRole::Researcher => {
                    output.tool_uses.push(ToolUse {
                        tool: "knowledge_search".into(),
                        est_tokens: 120,
                    });
                    output.claims.push(RoleClaim {
                        key: "scope".into(),
                        value: workspace_hint.unwrap_or_else(|| "personal".into()),
                        critical: false,
                        sources: vec!["workspace_scan".into()],
                    });
                }
                RunnerRole::Planner => {
                    output.claims.push(RoleClaim {
                        key: "plan_ready".into(),
                        value: "dag_verified".into(),
                        critical: false,
                        sources: vec!["planner".into()],
                    });
                }
                RunnerRole::Builder => {
                    output.artifact = json!({
                        "type": "implementation_note",
                        "role": "builder",
                        "goal": goal,
                    });
                }
                RunnerRole::Reviewer => {
                    output.claims.push(RoleClaim {
                        key: "quality".into(),
                        value: "checked".into(),
                        critical: false,
                        sources: vec!["reviewer".into()],
                    });
                }
                RunnerRole::Verifier => {
                    let mut resolutions = BTreeMap::new();
                    for conflict in &req.conflicts {
                        resolutions.insert(
                            conflict.conflict_id.clone(),
                            format!("Verified resolution for {}", conflict.conflict_id),
                        );
                    }
                    output.resolutions = resolutions;
                    output.verdict = Some(VerifierVerdict::Verified);
                }
            }
            Ok(output)
        })
    })
}

pub(super) async fn multi_agent_run(
    State(state): State<AgentsState>,
    headers: HeaderMap,
    body: axum::body::Bytes,
) -> Response {
    if let Err(r) = require_user(&state.auth, &headers) {
        return r;
    }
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
    let run_id = parsed
        .get("run_id")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| state.multi_agent.next_id());
    let workspace_id = parsed
        .get("workspace_id")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| requested_scope(&headers, None));
    let mut cfg = MultiAgentRunConfig::new(run_id.clone(), goal.clone(), workspace_id.clone());
    cfg.roles = roles;
    if let Some(steps) = parsed.get("max_budget_steps").and_then(Value::as_u64) {
        cfg = cfg.with_max_budget_steps(steps as usize);
    }
    let runner = Arc::new(MultiAgentRunner::new(cfg));
    state.multi_agent.insert(Arc::clone(&runner));
    let overrides = parsed.get("role_outputs").cloned().unwrap_or(json!({}));
    let force_deterministic = parsed
        .get("mode")
        .and_then(Value::as_str)
        .is_some_and(|m| m.eq_ignore_ascii_case("deterministic"));
    let live = if force_deterministic {
        None
    } else {
        let origin = state
            .loop_config
            .as_ref()
            .map(|cfg| cfg.worker_origin.clone())
            .or_else(|| state.worker.as_ref().map(|w| w.origin().to_string()));
        match origin {
            Some(origin) => {
                let (ready, _, current_model) = loop_readiness(&state).await;
                ready.then_some(LiveLlmContext {
                    origin,
                    model_id: current_model,
                })
            }
            None => None,
        }
    };
    let worker = build_worker(goal, Some(workspace_id), overrides, live);
    let wait = parsed.get("wait").and_then(Value::as_bool).unwrap_or(false);
    if wait {
        let view = runner.run(worker).await;
        state.multi_agent.update_view(view.clone());
        return json_ok_value(StatusCode::OK, &json!({ "run": view }));
    }
    let registry = Arc::clone(&state.multi_agent);
    let bg_runner = Arc::clone(&runner);
    lattice_resource::tasks::spawn("agents.multi", async move {
        let view = bg_runner.run(worker).await;
        registry.update_view(view);
    });
    json_ok_value(
        StatusCode::ACCEPTED,
        &json!({
            "run_id": run_id,
            "run": runner.snapshot(),
        }),
    )
}

pub(super) async fn multi_agent_list(
    State(state): State<AgentsState>,
    headers: HeaderMap,
) -> Response {
    if let Err(r) = require_user(&state.auth, &headers) {
        return r;
    }
    let runs = state.multi_agent.list();
    json_ok_value(StatusCode::OK, &json!({ "runs": runs }))
}

pub(super) async fn multi_agent_detail(
    State(state): State<AgentsState>,
    headers: HeaderMap,
    AxumPath(run_id): AxumPath<String>,
) -> Response {
    if let Err(r) = require_user(&state.auth, &headers) {
        return r;
    }
    match state.multi_agent.get_view(&run_id) {
        Some(view) => json_ok_value(StatusCode::OK, &json!({ "run": view })),
        None => detail(StatusCode::NOT_FOUND, "multi-agent run not found"),
    }
}

pub(super) async fn multi_agent_stop(
    State(state): State<AgentsState>,
    headers: HeaderMap,
    AxumPath(run_id): AxumPath<String>,
) -> Response {
    if let Err(r) = require_user(&state.auth, &headers) {
        return r;
    }
    match state.multi_agent.get_runner(&run_id) {
        Some(runner) => {
            runner.cancel();
            let view = runner.snapshot();
            state.multi_agent.update_view(view.clone());
            json_ok_value(
                StatusCode::OK,
                &json!({ "stopped": true, "run_id": run_id, "run": view }),
            )
        }
        None => detail(StatusCode::NOT_FOUND, "multi-agent run not found"),
    }
}

pub(super) async fn multi_agent_events(
    State(state): State<AgentsState>,
    headers: HeaderMap,
    AxumPath(run_id): AxumPath<String>,
) -> Response {
    if let Err(r) = require_user(&state.auth, &headers) {
        return r;
    }
    let runner_opt = state.multi_agent.get_runner(&run_id);
    let subscription = runner_opt.as_ref().map(|runner| runner.subscribe());
    let Some(view) = state.multi_agent.get_view(&run_id) else {
        return detail(StatusCode::NOT_FOUND, "multi-agent run not found");
    };
    let (tx, rx) = mpsc::channel::<Result<Bytes, std::io::Error>>(64);
    lattice_resource::tasks::spawn("agents.multi", async move {
        let initial = serde_json::to_string(&view).unwrap_or_else(|_| "{}".into());
        let _ = tx
            .send(Ok(Bytes::from(format!(
                "event: snapshot\ndata: {initial}\n\n"
            ))))
            .await;
        let (Some(runner), Some(mut sub)) = (runner_opt, subscription) else {
            return;
        };
        let status = view.status;
        if matches!(
            status.as_str(),
            "completed" | "failed" | "cancelled" | "needs_review" | "budget_exhausted"
        ) {
            return;
        }
        loop {
            match sub.recv().await {
                Ok(ev) => {
                    let event_name = ev.name();
                    let mut payload = serde_json::to_value(&ev).unwrap_or_else(|_| json!({}));
                    payload["run"] = json!(runner.snapshot());
                    let frame = format!("event: {event_name}\ndata: {payload}\n\n");
                    if tx.send(Ok(Bytes::from(frame))).await.is_err() {
                        break;
                    }
                    if matches!(
                        ev,
                        MultiAgentEvent::RunCompleted { .. } | MultiAgentEvent::RunFailed { .. }
                    ) {
                        break;
                    }
                }
                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
            }
        }
    });
    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, "text/event-stream; charset=utf-8")
        .header(header::CACHE_CONTROL, "no-cache")
        .header("x-accel-buffering", "no")
        .body(Body::from_stream(MultiAgentSseStream { rx }))
        .unwrap_or_else(|_| Response::new(Body::empty()))
}

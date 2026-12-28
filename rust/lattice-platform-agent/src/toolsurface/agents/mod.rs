use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use axum::extract::{Path as AxumPath, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::Response;
use axum::routing::{get, post};
use axum::Router;
use lattice_agent::surface::looproutes::{loop_router, LoopConfig};
use lattice_agent::tools::sandbox::{is_shared_workspace_id, Workspace};
use lattice_auth::messages::save_failed;
use lattice_auth::response::json_response;
use lattice_auth::{AuthState, Identity, WorkspaceResolver};
use lattice_base::pyjson::OrderedMap;
use lattice_egress::worker::WorkerSeamClient;
use lattice_platform::workspace::store::WorkspaceOsStore;
use serde_json::{json, Value};

use crate::toolsurface::mcp::{
    detail, json_status, parse_json_object, requested_scope, require_user, PlatformStore,
};

mod code_outline;
mod eval;
mod multi_agent;
mod multi_agent_registry;
mod multi_agent_worker;
mod run_handlers;
pub(crate) use multi_agent::live_context;
use run_handlers::{
    agent_approvals, agent_http, agent_resume, agent_run, agent_run_preview, resolve_skills_dir,
};

pub const MOUNTED: &[(&str, &str)] = &[
    ("POST", "/agents/api/code/outline"),
    ("POST", "/agents/api/multi-agent/run"),
    ("GET", "/agents/api/multi-agent/runs"),
    ("GET", "/agents/api/multi-agent/runs/:run_id"),
    ("GET", "/agents/api/multi-agent/runs/:run_id/events"),
    ("POST", "/agents/api/multi-agent/runs/:run_id/stop"),
    ("GET", "/agents/api/runtime/status"),
    ("GET", "/agents/api/runtime/health"),
    ("GET", "/agents/api/runtime/config"),
    ("GET", "/agents/api/runs/:run_id/events"),
    ("POST", "/agents/api/runs/:run_id/stop"),
    ("GET", "/agents/api/roles"),
    ("GET", "/agents/api/runs"),
    ("GET", "/agents/api/handoffs"),
    ("GET", "/agents/api/runs/:run_id"),
    ("GET", "/agents/api/runs/:run_id/replay"),
    ("GET", "/agents/api/memory/snapshots"),
    ("POST", "/agents/api/memory/snapshots"),
    ("POST", "/agents/api/run"),
    ("POST", "/agents/api/run/preview"),
];

pub const AGENT_LOOP_MOUNTED: &[(&str, &str)] = &[
    ("POST", "/agent"),
    ("POST", "/agent/resume"),
    ("GET", "/agent/approvals"),
    ("POST", "/agent/eval"),
];

const AGENT_ROLES: &[&str] = &["researcher", "planner", "executor", "reviewer", "release"];
const CORE_PIPELINE: &[&str] = &["planner", "executor", "reviewer"];
const MULTI_AGENT_VERSION: &str = env!("CARGO_PKG_VERSION");
const UNAVAILABLE: &str =
    "No LLM-backed model is loaded; product execution API refuses simulation runs.";

const ROLE_DESCRIPTIONS: &[(&str, &str)] = &[
    (
        "researcher",
        "Gathers workspace context and memory for the goal.",
    ),
    (
        "planner",
        "Decomposes the goal into an ordered, bounded plan.",
    ),
    (
        "executor",
        "Executes each planned step, invoking tools and workflows.",
    ),
    (
        "reviewer",
        "Reviews the executed work and approves, rejects, or retries.",
    ),
    ("release", "Finalizes and summarizes the approved outcome."),
];

#[derive(Clone)]
pub struct AgentsState {
    pub auth: Arc<AuthState>,
    pub(crate) store: PlatformStore,
    pub model_loaded: bool,
    pub workspace: Option<Workspace>,
    pub loop_config: Option<LoopConfig>,
    pub skills_root: PathBuf,
    pub worker: Option<WorkerSeamClient>,
    pub multi_agent: Arc<multi_agent::MultiAgentRegistry>,
    multi_agent_access: multi_agent_registry::RunAccessPolicy,
    data_dir: PathBuf,
}

impl AgentsState {
    pub fn new(auth: Arc<AuthState>, data_dir: impl AsRef<Path>) -> Self {
        let data_dir = data_dir.as_ref();
        Self {
            auth,
            store: PlatformStore::new(data_dir),
            model_loaded: false,
            workspace: None,
            loop_config: None,
            skills_root: resolve_skills_dir(data_dir),
            worker: None,
            multi_agent: Arc::new(multi_agent::MultiAgentRegistry::default()),
            multi_agent_access: multi_agent_registry::RunAccessPolicy::default(),
            data_dir: data_dir.to_path_buf(),
        }
    }

    pub fn with_agent_loop(mut self, workspace: Workspace, config: LoopConfig) -> Self {
        self.workspace = Some(workspace);
        self.loop_config = Some(config);
        self
    }

    pub fn with_worker(mut self, worker: WorkerSeamClient) -> Self {
        self.worker = Some(worker);
        self
    }

    pub fn with_workspace_resolver(mut self, resolver: Arc<dyn WorkspaceResolver>) -> Self {
        self.multi_agent_access = multi_agent_registry::RunAccessPolicy::new(Some(resolver));
        self
    }

    pub fn with_skills_root(mut self, root: impl Into<PathBuf>) -> Self {
        self.skills_root = root.into();
        self
    }

    fn visible(&self, identity: &Identity, record: &Value) -> bool {
        if identity.email.trim().is_empty() {
            return true;
        }
        let workspace = record.get("workspace_id").and_then(Value::as_str);
        if is_shared_workspace_id(workspace) {
            return self.multi_agent_access.member(
                identity,
                workspace.unwrap_or_default().trim(),
                false,
            );
        }
        WorkspaceOsStore::visible_to(record, Some(&identity.email))
    }

    fn visible_rows(&self, identity: &Identity, mut listing: Value, key: &str) -> Value {
        if let Some(rows) = listing.get_mut(key).and_then(Value::as_array_mut) {
            rows.retain(|record| self.visible(identity, record));
        }
        listing
    }

    fn visible_agents(&self, identity: &Identity) -> Value {
        self.visible_rows(identity, self.store.list_agents(), "runs")
    }

    fn visible_run(&self, identity: &Identity, run_id: &str) -> Option<Value> {
        self.store
            .get_agent_run(run_id)
            .filter(|run| self.visible(identity, run))
    }

    fn visible_snapshots(&self, identity: &Identity, limit: usize) -> Value {
        self.visible_rows(
            identity,
            self.store.list_memory_snapshots(limit),
            "snapshots",
        )
    }

    fn visible_handoffs(&self, identity: &Identity, run_id: Option<&str>) -> Value {
        let mut listing = self.visible_rows(identity, self.store.list_handoffs(run_id), "handoffs");
        if let Some(rows) = listing.get_mut("handoffs").and_then(Value::as_array_mut) {
            rows.retain(|handoff| {
                let run = handoff
                    .get("run_id")
                    .and_then(Value::as_str)
                    .and_then(|run_id| self.store.get_agent_run(run_id));
                run.is_none_or(|run| self.visible(identity, &run))
            });
        }
        listing
    }
}

pub fn router(state: AgentsState) -> Router {
    let loop_part = match (state.workspace.clone(), state.loop_config.clone()) {
        (Some(ws), Some(cfg)) => Some(loop_router(ws, cfg)),
        _ => None,
    };
    let mut app = Router::new()
        .route("/agents/api/code/outline", post(code_outline::inspect))
        .route("/agents/api/runtime/status", get(runtime_status))
        .route("/agents/api/runtime/health", get(runtime_health))
        .route("/agents/api/runtime/config", get(runtime_config))
        .route("/agents/api/runs/{run_id}/events", get(run_events))
        .route("/agents/api/runs/{run_id}/stop", post(run_stop))
        .route("/agents/api/roles", get(agent_roles))
        .route("/agents/api/runs", get(agent_runs))
        .route("/agents/api/handoffs", get(agent_handoffs))
        .route("/agents/api/runs/{run_id}", get(run_detail))
        .route("/agents/api/runs/{run_id}/replay", get(run_replay))
        .route(
            "/agents/api/memory/snapshots",
            get(list_snapshots).post(create_snapshot),
        )
        .route("/agents/api/run", post(agent_run))
        .route("/agents/api/run/preview", post(agent_run_preview))
        .route("/agent", post(agent_http))
        .route("/agent/resume", post(agent_resume))
        .route("/agent/approvals", get(agent_approvals))
        .route("/agent/eval", post(eval::agent_eval))
        .route(
            "/agents/api/multi-agent/run",
            post(multi_agent::multi_agent_run),
        )
        .route(
            "/agents/api/multi-agent/runs",
            get(multi_agent::multi_agent_list),
        )
        .route(
            "/agents/api/multi-agent/runs/{run_id}",
            get(multi_agent::multi_agent_detail),
        )
        .route(
            "/agents/api/multi-agent/runs/{run_id}/events",
            get(multi_agent::multi_agent_events),
        )
        .route(
            "/agents/api/multi-agent/runs/{run_id}/stop",
            post(multi_agent::multi_agent_stop),
        )
        .with_state(state);
    if let Some(loop_r) = loop_part {
        app = app.merge(loop_r);
    }
    app
}

const LOOP_SURFACE: &str = "POST /agents/api/run";

async fn health_body(state: &AgentsState) -> OrderedMap {
    let (ready, detail, current) = loop_readiness(state).await;
    let mut checks = OrderedMap::new();
    checks.insert("run_store", json!({"status": "ok"}));
    if ready {
        checks.insert(
            "orchestrator",
            json!({
                "status": "ok",
                "mode": "live",
                "detail": format!("model loaded; loop surface is {LOOP_SURFACE}"),
                "loop_surface": LOOP_SURFACE,
                "current_model": current,
            }),
        );
    } else {
        checks.insert(
            "orchestrator",
            json!({"status": "unavailable", "mode": "simulation", "detail": detail}),
        );
    }
    let mut h = OrderedMap::new();
    h.insert("status", json!(if ready { "ok" } else { "unavailable" }));
    h.insert("ready", json!(ready));
    if ready {
        h.insert("loop_surface", json!(LOOP_SURFACE));
        h.insert("current_model", json!(current));
    }
    h.insert("checks", serde_json::to_value(&checks).unwrap_or(json!({})));
    h
}

async fn loop_readiness(state: &AgentsState) -> (bool, String, Option<String>) {
    if state.model_loaded {
        let current = probe_current_model(state).await;
        return (true, LOOP_SURFACE.into(), current);
    }
    if let Some(current) = probe_current_model(state).await {
        return (true, LOOP_SURFACE.into(), Some(current));
    }
    if let Some(worker) = &state.worker {
        match worker
            .clone()
            .with_timeout(Duration::from_secs(5))
            .get_json("/models")
            .await
        {
            Ok(_) => (false, UNAVAILABLE.into(), None),
            Err(err) => (false, format!("worker is unreachable: {err}"), None),
        }
    } else {
        (false, UNAVAILABLE.into(), None)
    }
}

async fn probe_current_model(state: &AgentsState) -> Option<String> {
    let worker = state.worker.as_ref()?;
    let body = worker
        .clone()
        .with_timeout(Duration::from_secs(5))
        .get_json("/models")
        .await
        .ok()?;
    if let Some(current) = body.get("current").and_then(Value::as_str) {
        if !current.is_empty() {
            return Some(current.to_string());
        }
    }
    body.get("loaded")
        .and_then(Value::as_array)
        .and_then(|rows| rows.first())
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
        .map(str::to_string)
}

fn roles_body() -> Vec<OrderedMap> {
    AGENT_ROLES
        .iter()
        .map(|role| {
            let desc = ROLE_DESCRIPTIONS
                .iter()
                .find(|(r, _)| r == role)
                .map(|(_, d)| *d)
                .unwrap_or("");
            let mut m = OrderedMap::new();
            m.insert("role", json!(role));
            m.insert("agent_id", json!(format!("agent:{role}")));
            m.insert("description", json!(desc));
            m.insert(
                "terminal",
                json!(!matches!(
                    *role,
                    "researcher" | "planner" | "executor" | "reviewer"
                )),
            );
            m
        })
        .collect()
}

fn roster() -> Vec<OrderedMap> {
    let order = ["planner", "executor", "reviewer", "researcher", "release"];
    order
        .iter()
        .map(|role| {
            let desc = ROLE_DESCRIPTIONS
                .iter()
                .find(|(r, _)| r == role)
                .map(|(_, d)| *d)
                .unwrap_or("");
            let handoffs: Vec<String> = match *role {
                "planner" => vec!["agent:executor".into()],
                "executor" => vec!["agent:reviewer".into()],
                _ => vec![],
            };
            let mut m = OrderedMap::new();
            m.insert("id", json!(format!("agent:{role}")));
            let mut name = role.to_string();
            if let Some(c) = name.get_mut(0..1) {
                c.make_ascii_uppercase();
            }
            m.insert("name", json!(name));
            m.insert("role", json!(desc));
            m.insert(
                "state",
                json!(if *role == "release" {
                    "idle"
                } else {
                    "available"
                }),
            );
            m.insert("runs", json!(0));
            m.insert("last_status", Value::Null);
            m.insert("last_at", Value::Null);
            m.insert("handoffs", json!(handoffs));
            m
        })
        .collect()
}

fn ground_roles(roles: &[String]) -> Vec<String> {
    let requested: Vec<String> = if roles.is_empty() {
        CORE_PIPELINE.iter().map(|s| (*s).to_string()).collect()
    } else {
        roles.to_vec()
    };
    if requested == ["planner", "executor", "reviewer"] {
        vec![
            "researcher".into(),
            "planner".into(),
            "executor".into(),
            "reviewer".into(),
        ]
    } else {
        requested
    }
}

async fn runtime_status(State(state): State<AgentsState>, headers: HeaderMap) -> Response {
    let identity = match require_user(&state.auth, &headers) {
        Ok(identity) => identity,
        Err(r) => return r,
    };
    let listing = state.visible_agents(&identity);
    let runs = listing
        .get("runs")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let health = health_body(&state).await;
    let ready = health
        .get("ready")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let mut runtime = OrderedMap::new();
    runtime.insert("ready", json!(ready));
    runtime.insert("version", json!(MULTI_AGENT_VERSION));
    runtime.insert("execution_mode", json!("async"));
    runtime.insert("mode", json!(if ready { "live" } else { "simulation" }));
    if ready {
        runtime.insert("loop_surface", json!(LOOP_SURFACE));
        if let Some(current) = health.get("current_model") {
            runtime.insert("current_model", current.clone());
        }
    } else {
        runtime.insert(
            "unavailable_reason",
            health
                .get("checks")
                .and_then(|checks| checks.get("orchestrator"))
                .and_then(|orch| orch.get("detail"))
                .cloned()
                .unwrap_or_else(|| json!(UNAVAILABLE)),
        );
    }
    runtime.insert("default_pipeline", json!(CORE_PIPELINE));
    runtime.insert("total_runs", json!(runs.len()));
    runtime.insert("active_runs", json!(0));
    let mut body = OrderedMap::new();
    body.insert(
        "runtime",
        serde_json::to_value(&runtime).unwrap_or(json!({})),
    );
    body.insert("health", serde_json::to_value(&health).unwrap_or(json!({})));
    body.insert(
        "roles",
        json!(roles_body()
            .iter()
            .map(|m| serde_json::to_value(m).unwrap_or(json!({})))
            .collect::<Vec<_>>()),
    );
    body.insert(
        "agents",
        json!(roster()
            .iter()
            .map(|m| serde_json::to_value(m).unwrap_or(json!({})))
            .collect::<Vec<_>>()),
    );
    body.insert("runs", json!(runs.into_iter().take(25).collect::<Vec<_>>()));
    body.insert("contracts", json!([]));
    let text = format!(
        "{{\"runtime\":{},\"health\":{},\"roles\":[{}],\"agents\":[{}],\"runs\":{},\"contracts\":[]}}",
        serde_json::to_string(&runtime).unwrap_or_else(|_| "{}".into()),
        serde_json::to_string(&health).unwrap_or_else(|_| "{}".into()),
        roles_body()
            .iter()
            .map(|m| serde_json::to_string(m).unwrap_or_else(|_| "{}".into()))
            .collect::<Vec<_>>()
            .join(","),
        roster()
            .iter()
            .map(|m| serde_json::to_string(m).unwrap_or_else(|_| "{}".into()))
            .collect::<Vec<_>>()
            .join(","),
        serde_json::to_string(&listing.get("runs").cloned().unwrap_or(json!([])))
            .unwrap_or_else(|_| "[]".into()),
    );
    let _ = body;
    json_response(StatusCode::OK, &text, None)
}

async fn runtime_health(State(state): State<AgentsState>, headers: HeaderMap) -> Response {
    if let Err(r) = require_user(&state.auth, &headers) {
        return r;
    }
    json_status(StatusCode::OK, &health_body(&state).await)
}

async fn runtime_config(State(state): State<AgentsState>, headers: HeaderMap) -> Response {
    if let Err(r) = require_user(&state.auth, &headers) {
        return r;
    }
    let mut boundary = OrderedMap::new();
    boundary.insert("schema_version", json!("runtime-boundary/v1"));
    boundary.insert("name", json!("AgentRuntime"));
    boundary.insert("runtime", json!("multi_agent"));
    boundary.insert(
        "entrypoint",
        json!("lattice_brain.runtime.agent_runtime.AgentRuntime"),
    );
    boundary.insert("surface", json!("/agents"));
    boundary.insert(
        "owns",
        json!("product agent execution, observability, status, health, events, replay, and stop"),
    );
    boundary.insert("compatibility_aliases", json!([]));
    let mut body = OrderedMap::new();
    body.insert("version", json!(MULTI_AGENT_VERSION));
    body.insert(
        "boundary",
        serde_json::to_value(&boundary).unwrap_or(json!({})),
    );
    body.insert("roles", json!(AGENT_ROLES));
    body.insert("default_pipeline", json!(CORE_PIPELINE));
    body.insert("max_retries_cap", json!(5));
    body.insert("execution_mode", json!("async"));
    body.insert("simulation_runs_allowed", json!(false));
    body.insert(
        "cancellation",
        json!("cooperative; running synchronous model/tool calls finish their current step before a cancelled status is persisted"),
    );
    let text = format!(
        "{{\"version\":\"{MULTI_AGENT_VERSION}\",\"boundary\":{},\"roles\":{},\"default_pipeline\":{},\"max_retries_cap\":5,\"execution_mode\":\"async\",\"simulation_runs_allowed\":false,\"cancellation\":\"cooperative; running synchronous model/tool calls finish their current step before a cancelled status is persisted\"}}",
        serde_json::to_string(&boundary).unwrap_or_else(|_| "{}".into()),
        serde_json::to_string(&AGENT_ROLES).unwrap_or_else(|_| "[]".into()),
        serde_json::to_string(&CORE_PIPELINE).unwrap_or_else(|_| "[]".into()),
    );
    let _ = body;
    json_response(StatusCode::OK, &text, None)
}

async fn agent_roles(State(state): State<AgentsState>, headers: HeaderMap) -> Response {
    if let Err(r) = require_user(&state.auth, &headers) {
        return r;
    }
    let roles: Vec<String> = AGENT_ROLES
        .iter()
        .map(|role| {
            let mut m = OrderedMap::new();
            m.insert("role", json!(role));
            m.insert("agent_id", json!(format!("agent:{role}")));
            serde_json::to_string(&m).unwrap_or_else(|_| "{}".into())
        })
        .collect();
    json_response(
        StatusCode::OK,
        &format!(
            "{{\"roles\":[{}],\"default_pipeline\":{}}}",
            roles.join(","),
            serde_json::to_string(&CORE_PIPELINE).unwrap_or_else(|_| "[]".into())
        ),
        None,
    )
}

async fn agent_runs(State(state): State<AgentsState>, headers: HeaderMap) -> Response {
    let identity = match require_user(&state.auth, &headers) {
        Ok(identity) => identity,
        Err(r) => return r,
    };
    let listing = state.visible_agents(&identity);
    let agents = listing.get("agents").cloned().unwrap_or(json!([]));
    let runs = listing.get("runs").cloned().unwrap_or(json!([]));
    json_response(
        StatusCode::OK,
        &format!(
            "{{\"agents\":{},\"runs\":{},\"contracts\":[]}}",
            serde_json::to_string(&agents).unwrap_or_else(|_| "[]".into()),
            serde_json::to_string(&runs).unwrap_or_else(|_| "[]".into()),
        ),
        None,
    )
}

#[derive(Debug, serde::Deserialize, Default)]
struct HandoffQuery {
    run_id: Option<String>,
}

async fn agent_handoffs(
    State(state): State<AgentsState>,
    headers: HeaderMap,
    Query(q): Query<HandoffQuery>,
) -> Response {
    let identity = match require_user(&state.auth, &headers) {
        Ok(identity) => identity,
        Err(r) => return r,
    };
    let listing = state.visible_handoffs(&identity, q.run_id.as_deref());
    json_response(
        StatusCode::OK,
        &serde_json::to_string(&listing).unwrap_or_else(|_| "{\"handoffs\":[]}".into()),
        None,
    )
}

async fn run_detail(
    State(state): State<AgentsState>,
    headers: HeaderMap,
    AxumPath(run_id): AxumPath<String>,
) -> Response {
    let identity = match require_user(&state.auth, &headers) {
        Ok(identity) => identity,
        Err(r) => return r,
    };
    match state.visible_run(&identity, &run_id) {
        Some(run) => json_response(
            StatusCode::OK,
            &format!(
                "{{\"run\":{}}}",
                serde_json::to_string(&run).unwrap_or_else(|_| "{}".into())
            ),
            None,
        ),
        None => detail(
            StatusCode::NOT_FOUND,
            &format!("Agent run not found: {run_id}"),
        ),
    }
}

async fn run_events(
    State(state): State<AgentsState>,
    headers: HeaderMap,
    AxumPath(run_id): AxumPath<String>,
) -> Response {
    let identity = match require_user(&state.auth, &headers) {
        Ok(identity) => identity,
        Err(r) => return r,
    };
    if state.visible_run(&identity, &run_id).is_none() {
        return detail(
            StatusCode::NOT_FOUND,
            &format!("Agent run not found: {run_id}"),
        );
    }
    json_response(StatusCode::OK, "{}", None)
}

async fn run_replay(
    State(state): State<AgentsState>,
    headers: HeaderMap,
    AxumPath(run_id): AxumPath<String>,
) -> Response {
    let identity = match require_user(&state.auth, &headers) {
        Ok(identity) => identity,
        Err(r) => return r,
    };
    if state.visible_run(&identity, &run_id).is_none() {
        return detail(
            StatusCode::NOT_FOUND,
            &format!("Agent run not found: {run_id}"),
        );
    }
    json_response(StatusCode::OK, "{}", None)
}

async fn run_stop(
    State(state): State<AgentsState>,
    headers: HeaderMap,
    AxumPath(run_id): AxumPath<String>,
) -> Response {
    if let Err(r) = require_user(&state.auth, &headers) {
        return r;
    }
    let mut body = OrderedMap::new();
    body.insert("stopped", json!(false));
    body.insert("reason", json!("run not found"));
    body.insert("run_id", json!(run_id));
    json_status(StatusCode::OK, &body)
}

#[derive(Debug, serde::Deserialize, Default)]
struct SnapQuery {
    limit: Option<usize>,
}

async fn list_snapshots(
    State(state): State<AgentsState>,
    headers: HeaderMap,
    Query(q): Query<SnapQuery>,
) -> Response {
    let identity = match require_user(&state.auth, &headers) {
        Ok(identity) => identity,
        Err(r) => return r,
    };
    let listing = state.visible_snapshots(&identity, q.limit.unwrap_or(50));
    json_response(
        StatusCode::OK,
        &serde_json::to_string(&listing).unwrap_or_else(|_| "{\"snapshots\":[]}".into()),
        None,
    )
}

async fn create_snapshot(
    State(state): State<AgentsState>,
    headers: HeaderMap,
    body: axum::body::Bytes,
) -> Response {
    let identity = match require_user(&state.auth, &headers) {
        Ok(id) => id,
        Err(r) => return r,
    };
    let parsed = if body.is_empty() {
        json!({})
    } else {
        match parse_json_object(&body) {
            Ok(v) => v,
            Err(r) => return r,
        }
    };
    let label = parsed
        .get("label")
        .and_then(Value::as_str)
        .unwrap_or("agent memory snapshot");
    let reason = parsed.get("reason").and_then(Value::as_str).unwrap_or("");
    let ids: Option<Vec<String>> = parsed.get("memory_ids").and_then(Value::as_array).map(|a| {
        a.iter()
            .filter_map(Value::as_str)
            .map(str::to_string)
            .collect()
    });
    let scope = requested_scope(&headers, None);
    let snapshot = match state.store.create_memory_snapshot(
        label,
        reason,
        if identity.email.is_empty() {
            None
        } else {
            Some(identity.email.as_str())
        },
        Some(&scope),
        ids.as_deref(),
    ) {
        Ok(snapshot) => snapshot,
        Err(error) => return save_failed(&error, &headers),
    };
    json_response(
        StatusCode::OK,
        &format!(
            "{{\"snapshot\":{}}}",
            serde_json::to_string(&snapshot).unwrap_or_else(|_| "{}".into())
        ),
        None,
    )
}

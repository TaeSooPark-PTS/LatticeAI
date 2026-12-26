use std::path::Path;
use std::sync::Arc;

use axum::http::{HeaderMap, StatusCode};
use axum::response::Response;
use axum::routing::{get, post};
use axum::Router;
use lattice_auth::response::json_response;
use lattice_auth::{AuthState, Identity};
use lattice_base::pyjson::OrderedMap;
use lattice_base::store::tables::state_files;
use serde_json::json;

mod contract;
mod definition;
mod durable_runs;
mod executor;
mod handlers;
mod handlers_runs;
mod handoffs;
mod proofs;
mod recipes;
mod store;
mod stream;
mod time;
pub mod transfer;
pub mod triggers;

use crate::toolsurface::agent_registry::AgentRegistryState;
pub(crate) use executor::{execute_workflow_now, start_run, store_data_dir, ToolContext};
use handlers::{
    automation_recipes, create_definition, export_definition, get_definition, import_definition,
    install_recipe, list_all_runs, list_definition_runs, list_definitions, run_definition,
    run_replay, trigger_status, update_definition, validate_workflow,
};
pub(crate) use handlers_runs::history_for_viewer;
use store::WorkflowStore;
use time::json_hash;
pub use triggers::{BrainEventPayload, TriggerEngine, TriggerKind, TriggerTickReport};

pub const MOUNTED: &[(&str, &str)] = &[
    ("GET", "/workflows/api/runs/:run_id/stream"),
    ("GET", "/workflows/api/automation/recipes"),
    ("POST", "/workflows/api/automation/recipes/:recipe_id"),
    ("GET", "/workflows/api/definitions"),
    ("POST", "/workflows/api/definitions"),
    ("GET", "/workflows/api/definitions/:workflow_id"),
    ("PATCH", "/workflows/api/definitions/:workflow_id"),
    ("POST", "/workflows/api/definitions/:workflow_id/run"),
    ("GET", "/workflows/api/definitions/:workflow_id/runs"),
    ("GET", "/workflows/api/export/:workflow_id"),
    ("POST", "/workflows/api/import"),
    ("GET", "/workflows/api/runs"),
    ("GET", "/workflows/api/runs/:run_id/replay"),
    ("GET", "/workflows/api/runs/:run_id/inspect"),
    ("GET", "/workflows/api/runs/:run_id/trace"),
    ("GET", "/workflows/api/runs/:run_id/proof"),
    ("POST", "/workflows/api/runs/:run_id/steps/:step_id/approve"),
    ("POST", "/workflows/api/runs/:run_id/steps/:step_id/retry"),
    ("POST", "/workflows/api/runs/:run_id/resume"),
    ("POST", "/workflows/api/runs/:run_id/handoff"),
    ("POST", "/workflows/api/handoffs/accept"),
    ("POST", "/workflows/api/runs/:run_id/stop"),
    ("GET", "/workflows/api/triggers"),
    ("POST", "/workflows/api/validate"),
];

const NODE_TYPES: &[&str] = &[
    "trigger",
    "tool",
    "skill",
    "plugin",
    "agent",
    "condition",
    "output",
];
const WORKFLOW_ENGINE_VERSION: &str = "2.2.0";
const DEFAULT_WORKSPACE_ID: &str = "personal";
const TERMINAL_STATUSES: &[&str] = &[
    "ok",
    "failed",
    "cancelled",
    "interrupted",
    "partial",
    "rejected",
    "needs_review",
];

pub trait GraphSink: Send + Sync {
    fn ingest_workflow(&self, name: &str, workflow_id: &str) -> Option<String>;
}

#[derive(Clone)]
pub struct WorkflowDesignerState {
    auth: Arc<AuthState>,
    pub(crate) store: Arc<WorkflowStore>,
    pub(crate) graph: Option<Arc<dyn GraphSink>>,
    pub(crate) triggers: Arc<TriggerEngine>,
    pub(crate) trigger_tz: String,
    pub(crate) trigger_tick_seconds: f64,
    tools: Option<Arc<dyn lattice_platform::review_queue::WorkflowToolExecutor>>,
    graph_db: std::path::PathBuf,
    agents: AgentRegistryState,
    pub(crate) events_tx: tokio::sync::broadcast::Sender<stream::WorkflowStreamEvent>,
}

impl WorkflowDesignerState {
    pub fn new(auth: Arc<AuthState>, data_dir: impl AsRef<Path>) -> Self {
        let path = data_dir.as_ref().join(state_files::WORKSPACE_OS);
        let store = Arc::new(WorkflowStore::open(path));
        let tick = 30.0;
        let triggers = Arc::new(TriggerEngine::new(Arc::clone(&store), tick));
        Self {
            agents: AgentRegistryState::new(Arc::clone(&auth), data_dir.as_ref()),
            auth,
            store,
            graph: None,
            triggers,
            trigger_tz: std::env::var("LATTICE_TZ").unwrap_or_else(|_| "UTC".into()),
            trigger_tick_seconds: tick,
            tools: None,
            graph_db: data_dir
                .as_ref()
                .join(lattice_base::store::tables::GRAPH_DB),
            events_tx: stream::channel(),
        }
    }

    pub fn with_execution(
        mut self,
        tools: Arc<dyn lattice_platform::review_queue::WorkflowToolExecutor>,
        graph_db: std::path::PathBuf,
    ) -> Self {
        self.tools = Some(tools);
        self.graph_db = graph_db;
        self
    }

    pub fn with_graph(mut self, graph: Arc<dyn GraphSink>) -> Self {
        self.graph = Some(graph);
        self
    }

    pub fn with_governance(
        mut self,
        governance: lattice_platform::review_queue::GovernanceState,
    ) -> Self {
        self.triggers = Arc::new(
            TriggerEngine::new(Arc::clone(&self.store), self.trigger_tick_seconds)
                .with_governance(governance),
        );
        self
    }

    pub fn triggers(&self) -> Arc<TriggerEngine> {
        Arc::clone(&self.triggers)
    }

    pub fn path(&self) -> &Path {
        &self.store.path
    }
}

pub struct LocalGraphSink;

impl GraphSink for LocalGraphSink {
    fn ingest_workflow(&self, name: &str, workflow_id: &str) -> Option<String> {
        Some(format!(
            "node-{}",
            &json_hash(&json!([name, workflow_id]))[..16]
        ))
    }
}

pub fn router(state: WorkflowDesignerState) -> Router {
    Router::new()
        .route(
            "/workflows/api/definitions",
            get(list_definitions).post(create_definition),
        )
        .route(
            "/workflows/api/definitions/{workflow_id}",
            get(get_definition).patch(update_definition),
        )
        .route(
            "/workflows/api/definitions/{workflow_id}/run",
            post(run_definition),
        )
        .route(
            "/workflows/api/definitions/{workflow_id}/runs",
            get(list_definition_runs),
        )
        .route("/workflows/api/validate", post(validate_workflow))
        .route("/workflows/api/runs", get(list_all_runs))
        .route(
            "/workflows/api/runs/{run_id}/stop",
            post(handlers_runs::stop),
        )
        .route(
            "/workflows/api/runs/{run_id}/inspect",
            get(handlers_runs::inspect),
        )
        .route(
            "/workflows/api/runs/{run_id}/trace",
            get(handlers_runs::trace),
        )
        .route(
            "/workflows/api/runs/{run_id}/stream",
            get(stream::run_stream),
        )
        .route(
            "/workflows/api/runs/{run_id}/steps/{step_id}/approve",
            post(handlers_runs::approve),
        )
        .route(
            "/workflows/api/runs/{run_id}/steps/{step_id}/retry",
            post(handlers_runs::retry),
        )
        .route(
            "/workflows/api/runs/{run_id}/resume",
            post(handlers_runs::resume),
        )
        .route(
            "/workflows/api/runs/{run_id}/handoff",
            post(handoffs::issue),
        )
        .route(
            "/workflows/api/runs/{run_id}/proof",
            get(handlers_runs::proof),
        )
        .route("/workflows/api/handoffs/accept", post(handoffs::accept))
        .route("/workflows/api/runs/{run_id}/replay", get(run_replay))
        .route("/workflows/api/triggers", get(trigger_status))
        .route("/workflows/api/automation/recipes", get(automation_recipes))
        .route(
            "/workflows/api/automation/recipes/{recipe_id}",
            post(install_recipe),
        )
        .route(
            "/workflows/api/export/{workflow_id}",
            get(export_definition),
        )
        .route("/workflows/api/import", post(import_definition))
        .with_state(state)
}

fn ok(body: &OrderedMap) -> Response {
    let rendered = serde_json::to_string(body).unwrap_or_else(|_| "{}".into());
    json_response(StatusCode::OK, &rendered, None)
}

fn require_user(state: &WorkflowDesignerState, headers: &HeaderMap) -> Result<Identity, Response> {
    state.auth.require_user(headers)
}

fn scope_from_request(headers: &HeaderMap, query_ws: Option<&str>) -> String {
    query_ws
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string)
        .or_else(|| {
            headers
                .get("x-workspace-id")
                .and_then(|value| value.to_str().ok())
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .map(str::to_string)
        })
        .unwrap_or_else(|| DEFAULT_WORKSPACE_ID.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use definition::validate_definition;

    #[test]
    fn validate_rejects_unknown_types() {
        let errors = validate_definition(&json!({
            "name": "bad",
            "nodes": [{"id": "x", "type": "not-a-type"}]
        }));
        assert!(errors.iter().any(|e| e.contains("trigger")));
        assert!(errors.iter().any(|e| e.contains("unknown type")));
    }

    #[test]
    fn validate_accepts_a_manual_trigger() {
        let errors = validate_definition(&json!({
            "name": "ok",
            "nodes": [{"id": "trigger", "type": "trigger", "name": "Manual", "config": {"trigger": "manual"}, "next": null}]
        }));
        assert!(errors.is_empty());
    }
}

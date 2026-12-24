//! Rules a model proposes for a taught task, and what its owner decides about them.

use std::sync::Arc;

use axum::extract::{Path, Request, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::Response;
use axum::routing::post;
use axum::Router;
use lattice_agent::seam::worker::Completion;
use lattice_auth::Identity;
use lattice_base::store::CoreError;
use lattice_graph_store::task_spec_store::{
    load_revision, load_spec_in, require_owner, revise_spec,
};
use lattice_harness_api::exec::ExecContext;
use lattice_knowledge::task_spec::{
    adopt_suggestion, dismiss_suggestion, screen_suggestions, suggestion_prompt,
};
use lattice_platform::review_queue::http::localized;
use lattice_search::state::shared::{detail_response, ok_json, BrainState};
use lattice_store_api::task_spec::{SpecBody, SpecRevision, TaskSpec};
use serde_json::json;

use crate::toolsurface::agents::{live_context, AgentsState};

pub const MOUNTED: &[(&str, &str)] = &[
    ("POST", "/api/brain/task-specs/:spec_id/suggestions"),
    (
        "POST",
        "/api/brain/task-specs/:spec_id/suggestions/:rule_id/adopt",
    ),
    (
        "POST",
        "/api/brain/task-specs/:spec_id/suggestions/:rule_id/dismiss",
    ),
];

const SUGGESTION_TOKENS: u32 = 700;

#[derive(Clone)]
pub struct TaughtTasksState {
    brain: BrainState,
    agents: AgentsState,
}

impl TaughtTasksState {
    pub fn new(brain: BrainState, agents: AgentsState) -> Self {
        Self { brain, agents }
    }

    fn owner_scope(&self, req: &Request) -> Result<(Identity, String), Response> {
        let identity = self.brain.require_user(req.headers())?;
        let workspace = self
            .brain
            .gate_write(req.headers(), req.uri().query(), &identity.email)?;
        Ok((identity, workspace.unwrap_or_else(|| "personal".into())))
    }

    async fn latest(
        &self,
        actor: &str,
        workspace: &str,
        spec_id: &str,
    ) -> Result<(TaskSpec, SpecBody), CoreError> {
        let (actor, workspace, spec_id) =
            (actor.to_owned(), workspace.to_owned(), spec_id.to_owned());
        self.brain
            .store()
            .write_conn(move |conn| {
                let spec = load_spec_in(conn, &workspace, &spec_id)?;
                require_owner(&spec, &actor)?;
                let revision = load_revision(conn, &spec.spec_id, spec.latest_revision)?
                    .ok_or_else(|| CoreError::InvalidRequest("revision not found".into()))?;
                Ok((spec, revision.body))
            })
            .await
    }

    async fn change<F>(
        &self,
        actor: String,
        workspace: String,
        spec_id: String,
        change: F,
    ) -> Result<SpecRevision, CoreError>
    where
        F: FnOnce(&SpecBody) -> Result<SpecBody, CoreError> + Send + 'static,
    {
        self.brain
            .store()
            .write_conn(move |conn| {
                let spec = load_spec_in(conn, &workspace, &spec_id)?;
                require_owner(&spec, &actor)?;
                let current = load_revision(conn, &spec.spec_id, spec.latest_revision)?
                    .ok_or_else(|| CoreError::InvalidRequest("revision not found".into()))?;
                revise_spec(conn, &spec, &actor, &change(&current.body)?)
            })
            .await
    }
}

fn refusal(error: CoreError) -> Response {
    let text = error.to_string();
    let status = if text.contains("not found") {
        404
    } else if text.contains("only the owner") {
        403
    } else {
        400
    };
    detail_response(status, &text)
}

pub fn router(state: TaughtTasksState) -> Router {
    Router::new()
        .route(
            "/api/brain/task-specs/{spec_id}/suggestions",
            post(suggest_rules),
        )
        .route(
            "/api/brain/task-specs/{spec_id}/suggestions/{rule_id}/adopt",
            post(adopt_rule),
        )
        .route(
            "/api/brain/task-specs/{spec_id}/suggestions/{rule_id}/dismiss",
            post(dismiss_rule),
        )
        .with_state(Arc::new(state))
}

async fn suggest_rules(
    State(state): State<Arc<TaughtTasksState>>,
    Path(spec_id): Path<String>,
    req: Request,
) -> Response {
    let (identity, workspace) = match state.owner_scope(&req) {
        Ok(scope) => scope,
        Err(response) => return response,
    };
    let parent = req.extensions().get::<ExecContext>().cloned();
    let headers: HeaderMap = req.headers().clone();
    let (spec, body) = match state.latest(&identity.email, &workspace, &spec_id).await {
        Ok(found) => found,
        Err(error) => return refusal(error),
    };
    let run_id = format!("taught-{}-{}", spec.spec_id, spec.latest_revision);
    let Some(model) = live_context(
        parent.as_ref(),
        &state.agents,
        &identity,
        &workspace,
        &run_id,
        "",
    )
    .await
    else {
        return localized(
            &headers,
            StatusCode::SERVICE_UNAVAILABLE,
            "chat.no_model_loaded",
        );
    };
    let prompt = suggestion_prompt(&body);
    let reply = model
        .worker
        .llm(Completion {
            model_id: model.model_id.as_deref(),
            message: &prompt.message,
            context: prompt.system,
            history: &[],
            max_tokens: SUGGESTION_TOKENS,
            temperature: 0.2,
            stop: &[],
            prefix: "",
        })
        .await;
    let Ok(reply) = reply else {
        return localized(
            &headers,
            StatusCode::BAD_GATEWAY,
            "taught.suggestion_unavailable",
        );
    };
    let Ok(screened) = screen_suggestions(&body, &reply) else {
        return localized(
            &headers,
            StatusCode::BAD_GATEWAY,
            "taught.suggestion_unreadable",
        );
    };
    let mut revision = None;
    if !screened.accepted.is_empty() {
        let accepted = screened.accepted.clone();
        let changed = state
            .change(identity.email, workspace, spec_id, move |body| {
                let mut next = body.clone();
                for rule in accepted {
                    if !next.suggestions.iter().any(|known| known.id == rule.id) {
                        next.suggestions.push(rule);
                    }
                }
                Ok(next)
            })
            .await;
        match changed {
            Ok(changed) => revision = Some(changed.revision),
            Err(error) => return refusal(error),
        }
    }
    ok_json(&json!({
        "revision": revision,
        "suggestions": screened.accepted,
        "refused": screened.refused,
        "withheld_examples": prompt.withheld_examples,
    }))
}

async fn adopt_rule(
    state: State<Arc<TaughtTasksState>>,
    path: Path<(String, String)>,
    req: Request,
) -> Response {
    decide(state, path, req, adopt_suggestion).await
}

async fn dismiss_rule(
    state: State<Arc<TaughtTasksState>>,
    path: Path<(String, String)>,
    req: Request,
) -> Response {
    decide(state, path, req, dismiss_suggestion).await
}

async fn decide(
    State(state): State<Arc<TaughtTasksState>>,
    Path((spec_id, rule_id)): Path<(String, String)>,
    req: Request,
    decision: fn(&SpecBody, &str) -> Result<SpecBody, CoreError>,
) -> Response {
    let (identity, workspace) = match state.owner_scope(&req) {
        Ok(scope) => scope,
        Err(response) => return response,
    };
    match state
        .change(identity.email, workspace, spec_id, move |body| {
            decision(body, &rule_id)
        })
        .await
    {
        Ok(revision) => ok_json(&revision),
        Err(error) => refusal(error),
    }
}

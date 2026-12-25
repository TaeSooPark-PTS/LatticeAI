use axum::extract::{Path, Request, State};
use axum::response::Response;
use axum::routing::{get, post};
use axum::Router;
use lattice_base::pytext::parse_iso;
use lattice_graph_store::impact::affected_by;
use lattice_graph_store::scenario_store::{list_branches, load_branch, save_branch, SavedBranch};
use lattice_knowledge::branch::{simulate, Branch};
use serde::Deserialize;
use serde_json::{json, Value};

use super::decisions::{refusal_of, refused, today, Caller};
use super::parse_json_body;
use lattice_search::state::shared::{detail_response, message_response, ok_json, BrainState};

const MAX_TITLE: usize = 200;

pub fn router(state: BrainState) -> Router {
    Router::new()
        .route("/api/brain/whatif/branches", get(list).post(save))
        .route("/api/brain/whatif/branches/simulate", post(try_out))
        .route("/api/brain/whatif/branches/{scenario_id}", get(load))
        .with_state(state)
}

#[derive(Debug, Deserialize)]
struct BranchInput {
    #[serde(default)]
    title: String,
    #[serde(default)]
    parent_id: Option<String>,
    branch: Branch,
}

async fn input_of(req: Request) -> Result<BranchInput, Response> {
    let body = parse_json_body(req).await?;
    serde_json::from_value(body).map_err(|error| detail_response(422, &error.to_string()))
}

/// Computes a branch on a read-only connection, so that it cannot change the graph.
async fn outcome_of(
    state: &BrainState,
    caller: &Caller,
    branch: &Branch,
) -> Result<Value, Response> {
    let outcome = simulate(branch, &today(state))
        .map_err(|error| refusal_of("branch", &error, caller.lang))?;
    let now = parse_iso(Some(&state.now())).unwrap_or(f64::MAX);
    let (email, workspace) = (caller.email.clone(), caller.workspace.clone());
    let wrong = branch.assumed_false.clone();
    let impact = state
        .store()
        .read(move |conn| {
            let asker = lattice_graph_store::decision_store::Asker {
                workspace: &workspace,
                person: &email,
            };
            affected_by(conn, asker, &wrong, now)
        })
        .await
        .map_err(|error| refused(error, caller.lang))?;
    Ok(json!({
        "effects": outcome.effects,
        "schedule": outcome.schedule,
        "impact": impact,
    }))
}

async fn try_out(State(state): State<BrainState>, req: Request) -> Response {
    let caller = match Caller::of(&state, &req, false) {
        Ok(caller) => caller,
        Err(refusal) => return refusal,
    };
    let input = match input_of(req).await {
        Ok(input) => input,
        Err(refusal) => return refusal,
    };
    match outcome_of(&state, &caller, &input.branch).await {
        Ok(outcome) => ok_json(&outcome),
        Err(refusal) => refusal,
    }
}

fn view(saved: &SavedBranch<Branch>, outcome: Value) -> Value {
    json!({"saved": saved, "outcome": outcome})
}

async fn save(State(state): State<BrainState>, req: Request) -> Response {
    let caller = match Caller::of(&state, &req, true) {
        Ok(caller) => caller,
        Err(refusal) => return refusal,
    };
    let input = match input_of(req).await {
        Ok(input) => input,
        Err(refusal) => return refusal,
    };
    let title = input.title.trim().to_string();
    if title.is_empty() || title.chars().count() > MAX_TITLE {
        return message_response(422, "branch.missing_title", caller.lang, &[]);
    }
    let outcome = match outcome_of(&state, &caller, &input.branch).await {
        Ok(outcome) => outcome,
        Err(refusal) => return refusal,
    };
    let (lang, asked) = (caller.lang, caller);
    let saved = state
        .store()
        .write_conn(move |conn| {
            save_branch(
                conn,
                &asked.workspace,
                &asked.email,
                &title,
                input.parent_id.as_deref(),
                &input.branch,
            )
        })
        .await;
    match saved {
        Ok(saved) => ok_json(&view(&saved, outcome)),
        Err(error) => refused(error, lang),
    }
}

async fn list(State(state): State<BrainState>, req: Request) -> Response {
    let caller = match Caller::of(&state, &req, false) {
        Ok(caller) => caller,
        Err(refusal) => return refusal,
    };
    let lang = caller.lang;
    let found = state
        .store()
        .write_conn(move |conn| list_branches::<Branch>(conn, &caller.workspace, &caller.email))
        .await;
    match found {
        Ok(branches) => ok_json(&json!({"branches": branches})),
        Err(error) => refused(error, lang),
    }
}

async fn load(
    State(state): State<BrainState>,
    Path(scenario_id): Path<String>,
    req: Request,
) -> Response {
    let caller = match Caller::of(&state, &req, false) {
        Ok(caller) => caller,
        Err(refusal) => return refusal,
    };
    let (email, workspace) = (caller.email.clone(), caller.workspace.clone());
    let found = state
        .store()
        .write_conn(move |conn| load_branch::<Branch>(conn, &workspace, &email, &scenario_id))
        .await;
    match found {
        Ok(Some(saved)) => match outcome_of(&state, &caller, &saved.branch).await {
            Ok(outcome) => ok_json(&view(&saved, outcome)),
            Err(refusal) => refusal,
        },
        Ok(None) => message_response(404, "branch.not_found", caller.lang, &[]),
        Err(error) => refused(error, caller.lang),
    }
}

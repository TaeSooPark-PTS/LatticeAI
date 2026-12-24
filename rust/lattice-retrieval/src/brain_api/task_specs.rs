use axum::extract::{Path, Request, State};
use axum::response::Response;
use axum::routing::{get, post};
use axum::Router;
use lattice_base::store::CoreError;
use lattice_graph_store::learning_loop::{
    record_knowledge_correction, CorrectionStatus, CorrectionTargetKind, RecordCorrectionRequest,
};
use lattice_graph_store::task_spec_store::{
    activate, activation_history, create_spec, list_specs, load_revision, load_spec_in,
    pinned_revision, record_trial, require_owner, revise_spec, rollback, CreateSpec,
};
use lattice_knowledge::task_spec::{
    adjudicate, check_correction, check_rules, draft_rule_from_correction, merge_retry, run_trial,
    skill, FieldCorrection,
};
use lattice_store_api::task_spec::{
    Adjudication, ProposedField, SpecBody, SpecRevision, SpecState, TaskSpec, TrialCase,
};
use serde::Deserialize;
use serde_json::{json, Value};

use super::{auth_scope, map_domain_err, parse_json_body};
use lattice_search::state::shared::{detail_response, ok_json, BrainState};

pub fn router(state: BrainState) -> Router {
    Router::new()
        .route(
            "/api/brain/task-specs",
            get(list_task_specs).post(create_task_spec),
        )
        .route("/api/brain/task-specs/{spec_id}", get(get_task_spec))
        .route(
            "/api/brain/task-specs/{spec_id}/revisions",
            post(revise_task_spec),
        )
        .route(
            "/api/brain/task-specs/{spec_id}/corrections",
            post(correct_task_spec),
        )
        .route(
            "/api/brain/task-specs/{spec_id}/trial",
            post(trial_task_spec),
        )
        .route(
            "/api/brain/task-specs/{spec_id}/activate",
            post(activate_task_spec),
        )
        .route(
            "/api/brain/task-specs/{spec_id}/rollback",
            post(rollback_task_spec),
        )
        .route(
            "/api/brain/task-specs/{spec_id}/adjudicate",
            post(adjudicate_task_spec),
        )
        .with_state(state)
}

fn field<T: for<'de> Deserialize<'de>>(body: &Value, key: &str) -> Result<T, Response> {
    serde_json::from_value(body.get(key).cloned().unwrap_or(Value::Null))
        .map_err(|error| detail_response(400, &format!("invalid `{key}`: {error}")))
}

fn revision_of(body: &Value, fallback: u32) -> u32 {
    body.get("revision")
        .and_then(Value::as_u64)
        .and_then(|value| u32::try_from(value).ok())
        .unwrap_or(fallback)
}

async fn with_conn<T, F>(state: &BrainState, work: F) -> Result<T, Response>
where
    T: Send + 'static,
    F: FnOnce(&mut rusqlite::Connection) -> Result<T, CoreError> + Send + 'static,
{
    state.store().write_conn(work).await.map_err(map_domain_err)
}

fn project_skill(state: &BrainState, spec: &TaskSpec, conn: &rusqlite::Connection) -> Value {
    let root = skill::task_skills_dir(state.data_dir());
    let outcome = match pinned_revision(conn, spec) {
        Ok(revision) => skill::write_package(&root, spec, &revision).map(|path| {
            json!({"skill": format!("skill.{}", spec.skill_name), "path": path.to_string_lossy()})
        }),
        Err(_) => skill::remove_package(&root, spec).map(|removed| json!({"removed": removed})),
    };
    outcome.unwrap_or_else(|error| json!({"error": error.to_string()}))
}

async fn list_task_specs(State(state): State<BrainState>, req: Request) -> Response {
    let (_email, ws) = match auth_scope(&state, &req, false) {
        Ok(scope) => scope,
        Err(refusal) => return refusal,
    };
    let scope = ws.clone();
    match with_conn(&state, move |conn| list_specs(conn, &scope)).await {
        Ok(specs) => ok_json(&json!({"workspace_id": ws, "task_specs": specs})),
        Err(refusal) => refusal,
    }
}

async fn create_task_spec(State(state): State<BrainState>, req: Request) -> Response {
    let (email, ws) = match auth_scope(&state, &req, true) {
        Ok(scope) => scope,
        Err(refusal) => return refusal,
    };
    let body = match parse_json_body(req).await {
        Ok(body) => body,
        Err(refusal) => return refusal,
    };
    let spec_body: SpecBody = match field(&body, "spec") {
        Ok(spec) => spec,
        Err(refusal) => return refusal,
    };
    let request = CreateSpec {
        workspace_id: ws,
        owner: email,
        title: body
            .get("title")
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim()
            .to_string(),
        body: spec_body,
    };
    let result = with_conn(&state, move |conn| {
        check_rules(&request.body)?;
        create_spec(conn, &request)
    })
    .await;
    match result {
        Ok(spec) => ok_json(&spec),
        Err(refusal) => refusal,
    }
}

async fn get_task_spec(
    State(state): State<BrainState>,
    Path(spec_id): Path<String>,
    req: Request,
) -> Response {
    let (_email, ws) = match auth_scope(&state, &req, false) {
        Ok(scope) => scope,
        Err(refusal) => return refusal,
    };
    let result = with_conn(&state, move |conn| {
        let spec = load_spec_in(conn, &ws, &spec_id)?;
        let latest = load_revision(conn, &spec.spec_id, spec.latest_revision)?;
        let active = match spec.active_revision {
            Some(revision) => load_revision(conn, &spec.spec_id, revision)?,
            None => None,
        };
        let history = activation_history(conn, &spec.spec_id)?;
        Ok(json!({"spec": spec, "latest": latest, "active": active, "history": history}))
    })
    .await;
    match result {
        Ok(payload) => ok_json(&payload),
        Err(refusal) => refusal,
    }
}

async fn revise_task_spec(
    State(state): State<BrainState>,
    Path(spec_id): Path<String>,
    req: Request,
) -> Response {
    let (email, ws) = match auth_scope(&state, &req, true) {
        Ok(scope) => scope,
        Err(refusal) => return refusal,
    };
    let body = match parse_json_body(req).await {
        Ok(body) => body,
        Err(refusal) => return refusal,
    };
    let spec_body: SpecBody = match field(&body, "spec") {
        Ok(spec) => spec,
        Err(refusal) => return refusal,
    };
    let result = with_conn(&state, move |conn| {
        let spec = load_spec_in(conn, &ws, &spec_id)?;
        require_owner(&spec, &email)?;
        check_rules(&spec_body)?;
        revise_spec(conn, &spec, &email, &spec_body)
    })
    .await;
    match result {
        Ok(revision) => ok_json(&revision),
        Err(refusal) => refusal,
    }
}

async fn correct_task_spec(
    State(state): State<BrainState>,
    Path(spec_id): Path<String>,
    req: Request,
) -> Response {
    let (email, ws) = match auth_scope(&state, &req, true) {
        Ok(scope) => scope,
        Err(refusal) => return refusal,
    };
    let body = match parse_json_body(req).await {
        Ok(body) => body,
        Err(refusal) => return refusal,
    };
    let correction: FieldCorrection = match field(&body, "correction") {
        Ok(correction) => correction,
        Err(refusal) => return refusal,
    };
    let result = with_conn(&state, move |conn| {
        let spec = load_spec_in(conn, &ws, &spec_id)?;
        require_owner(&spec, &email)?;
        check_correction(&correction)?;
        let base = revision_of(&body, spec.latest_revision);
        let mut next = load_revision(conn, &spec.spec_id, base)?
            .ok_or_else(|| CoreError::InvalidRequest(format!("revision {base} not found")))?
            .body;
        let position = next
            .fields
            .iter()
            .position(|item| item.name == correction.field)
            .ok_or_else(|| {
                CoreError::InvalidRequest(format!("unknown field `{}`", correction.field))
            })?;
        let rule = draft_rule_from_correction(&mut next.fields[position], &correction);
        if !next.rules.iter().any(|existing| existing.id == rule.id) {
            next.rules.push(rule.clone());
        }
        check_rules(&next)?;
        let ledger = record_knowledge_correction(
            conn,
            &RecordCorrectionRequest {
                workspace_id: ws.clone(),
                target_kind: CorrectionTargetKind::TaskSpec,
                target_id: spec.spec_id.clone(),
                status: CorrectionStatus::Confirmed,
                actor: email.clone(),
                reason: correction.reason.clone(),
                before_snapshot: json!({"field": correction.field, "value": correction.before}),
                after_snapshot: json!({"field": correction.field, "value": correction.after, "rule": rule.id}),
            },
        )?;
        next.correction_ids.push(ledger.correction_id.clone());
        let revision = revise_spec(conn, &spec, &email, &next)?;
        Ok(json!({"rule": rule, "correction": ledger, "revision": revision}))
    })
    .await;
    match result {
        Ok(payload) => ok_json(&payload),
        Err(refusal) => refusal,
    }
}

async fn trial_task_spec(
    State(state): State<BrainState>,
    Path(spec_id): Path<String>,
    req: Request,
) -> Response {
    let (email, ws) = match auth_scope(&state, &req, true) {
        Ok(scope) => scope,
        Err(refusal) => return refusal,
    };
    let body = match parse_json_body(req).await {
        Ok(body) => body,
        Err(refusal) => return refusal,
    };
    let cases: Vec<TrialCase> = match field(&body, "cases") {
        Ok(cases) => cases,
        Err(refusal) => return refusal,
    };
    let result = with_conn(&state, move |conn| {
        let spec = load_spec_in(conn, &ws, &spec_id)?;
        require_owner(&spec, &email)?;
        let number = revision_of(&body, spec.latest_revision);
        let revision = load_revision(conn, &spec.spec_id, number)?
            .ok_or_else(|| CoreError::InvalidRequest(format!("revision {number} not found")))?;
        let report = run_trial(&revision.body, &cases);
        record_trial(conn, &spec, number, &email, &report)
    })
    .await;
    match result {
        Ok(revision) => ok_json(&revision),
        Err(refusal) => refusal,
    }
}

async fn activate_task_spec(
    State(state): State<BrainState>,
    Path(spec_id): Path<String>,
    req: Request,
) -> Response {
    let (email, ws) = match auth_scope(&state, &req, true) {
        Ok(scope) => scope,
        Err(refusal) => return refusal,
    };
    let body = match parse_json_body(req).await {
        Ok(body) => body,
        Err(refusal) => return refusal,
    };
    let projector = state.clone();
    let result = with_conn(&state, move |conn| {
        let spec = load_spec_in(conn, &ws, &spec_id)?;
        let number = revision_of(&body, spec.latest_revision);
        require_owner(&spec, &email)?;
        if let Some(revision) = load_revision(conn, &spec.spec_id, number)? {
            check_rules(&revision.body)?;
        }
        let spec = activate(conn, &spec, number, &email)?;
        let projection = project_skill(&projector, &spec, conn);
        Ok(json!({"spec": spec, "skill": projection}))
    })
    .await;
    match result {
        Ok(payload) => ok_json(&payload),
        Err(refusal) => refusal,
    }
}

async fn rollback_task_spec(
    State(state): State<BrainState>,
    Path(spec_id): Path<String>,
    req: Request,
) -> Response {
    let (email, ws) = match auth_scope(&state, &req, true) {
        Ok(scope) => scope,
        Err(refusal) => return refusal,
    };
    let projector = state.clone();
    let result = with_conn(&state, move |conn| {
        let spec = load_spec_in(conn, &ws, &spec_id)?;
        let spec = rollback(conn, &spec, &email)?;
        let projection = project_skill(&projector, &spec, conn);
        Ok(json!({"spec": spec, "skill": projection}))
    })
    .await;
    match result {
        Ok(payload) => ok_json(&payload),
        Err(refusal) => refusal,
    }
}

/// The revision a run works with: the one it started with, or the active one for a new run.
fn run_revision(
    conn: &rusqlite::Connection,
    spec: &TaskSpec,
    pinned: Option<u32>,
) -> Result<SpecRevision, CoreError> {
    let Some(number) = pinned else {
        return pinned_revision(conn, spec);
    };
    load_revision(conn, &spec.spec_id, number)?
        .filter(|revision| matches!(revision.state, SpecState::Active | SpecState::Retired))
        .ok_or_else(|| {
            CoreError::InvalidRequest(format!("revision {number} was never active in this task"))
        })
}

async fn adjudicate_task_spec(
    State(state): State<BrainState>,
    Path(spec_id): Path<String>,
    req: Request,
) -> Response {
    let (_email, ws) = match auth_scope(&state, &req, false) {
        Ok(scope) => scope,
        Err(refusal) => return refusal,
    };
    let body = match parse_json_body(req).await {
        Ok(body) => body,
        Err(refusal) => return refusal,
    };
    let source = body
        .get("source")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    if source.trim().is_empty() {
        return detail_response(400, "`source` is required");
    }
    let proposed: Vec<ProposedField> = match field(&body, "proposed") {
        Ok(proposed) => proposed,
        Err(refusal) => return refusal,
    };
    let first: Option<Adjudication> = match body.get("first") {
        Some(_) => match field(&body, "first") {
            Ok(first) => Some(first),
            Err(refusal) => return refusal,
        },
        None => None,
    };
    let pinned: Option<u32> = match field(&body, "revision") {
        Ok(pinned) => pinned,
        Err(refusal) => return refusal,
    };
    if first.is_some() && pinned.is_none() {
        return detail_response(
            400,
            "`revision` is required with `first`: a retry stays on the revision it started with",
        );
    }
    let result = with_conn(&state, move |conn| {
        let spec = load_spec_in(conn, &ws, &spec_id)?;
        let revision = run_revision(conn, &spec, pinned)?;
        let judged = match &first {
            Some(first) => merge_retry(&revision.body, &source, first, &proposed),
            None => adjudicate(&revision.body, &source, &proposed),
        };
        Ok(json!({
            "spec_id": spec.spec_id,
            "revision": revision.revision,
            "adjudication": judged,
            "retry_fields": judged.retry_fields(),
            "needs_review": judged.needs_review(),
        }))
    })
    .await;
    match result {
        Ok(payload) => ok_json(&payload),
        Err(refusal) => refusal,
    }
}

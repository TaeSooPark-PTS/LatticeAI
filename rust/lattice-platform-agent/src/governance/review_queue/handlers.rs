use axum::extract::{Path as AxumPath, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::Response;
use lattice_auth::messages::save_failed;
use lattice_auth::Identity;
use lattice_base::messages;
use lattice_base::pyjson::OrderedMap;
use serde_json::{json, Value};

use crate::governance::change_proposals::{self, ProposalConflict};
use crate::governance::learned_procedures;

use super::http::{
    detail_to_string, gate_read, gate_write, http_detail, into_value, json_ok, json_status,
    language, localized, map_str, not_found_localized, parse_object, parse_object_optional,
    require_field, require_user, string_field, string_field_or, ListQuery,
};
use super::store::{
    create_review_item, effective_status, guard, list_review_items, load_own_review_item,
    review_item_view, transition, transition_approve, transition_dismiss, transition_snooze,
    ReviewError,
};
use super::{GovernanceState, BULK_ACTION_CAP, REVIEW_SOURCES};
use crate::governance::workflow_designer;

pub(crate) async fn list_items(
    State(state): State<GovernanceState>,
    headers: HeaderMap,
    Query(query): Query<ListQuery>,
) -> Result<Response, Response> {
    let user = require_user(&state, &headers)?;
    let scope = gate_read(&headers);
    let mut items = list_review_items(&state, scope.as_deref(), Some(user.email.as_str()), None);
    if let Some(status) = query.status.as_deref().filter(|s| !s.is_empty()) {
        items.retain(|item| map_str(item, "effective_status") == status);
    }
    if let Some(source) = query.source.as_deref().filter(|s| !s.is_empty()) {
        items.retain(|item| map_str(item, "source") == source);
    }
    let mut body = OrderedMap::new();
    body.insert(
        "items",
        Value::Array(items.into_iter().map(into_value).collect()),
    );
    Ok(json_ok(&body))
}

pub(crate) async fn create_item(
    State(state): State<GovernanceState>,
    headers: HeaderMap,
    body: axum::body::Bytes,
) -> Result<Response, Response> {
    let user = require_user(&state, &headers)?;
    let scope = gate_write(&headers);
    let parsed = parse_object(&body)?;
    require_field(&parsed, "title")?;
    let title = string_field(&parsed, "title");
    if title.trim().is_empty() {
        return Err(http_detail(
            StatusCode::UNPROCESSABLE_ENTITY,
            "title is required",
        ));
    }
    let source = string_field_or(&parsed, "source", "workflow_run");
    if !REVIEW_SOURCES.contains(&source.as_str()) {
        let mut listed: Vec<&str> = REVIEW_SOURCES.to_vec();
        listed.sort_unstable();
        let py = format!(
            "[{}]",
            listed
                .iter()
                .map(|s| format!("'{s}'"))
                .collect::<Vec<_>>()
                .join(", ")
        );
        return Err(http_detail(
            StatusCode::UNPROCESSABLE_ENTITY,
            &format!("source must be one of {py}"),
        ));
    }
    let summary = string_field_or(&parsed, "summary", "");
    let kind = string_field_or(&parsed, "kind", "suggestion");
    let mut provenance = parsed
        .get("provenance")
        .cloned()
        .unwrap_or_else(|| json!({}));
    let mut payload = parsed.get("payload").cloned().unwrap_or_else(|| json!({}));
    if source == "change_proposal" {
        let workspace = crate::governance::review_workspace::ReviewWorkspace::new(&state)
            .resolve(&user.email, scope.as_deref())
            .map_err(|e| http_detail(StatusCode::FORBIDDEN, &e))?;
        if !provenance.is_object() {
            provenance = json!({});
        }
        provenance["workspace_sha256"] = json!(lattice_base::runtime::sha256_text(
            &workspace.root().to_string_lossy()
        ));
        if matches!(kind.as_str(), "file_update" | "file_delete") {
            crate::governance::review_workspace::prepare_text(&workspace, &kind, &mut payload)
                .map_err(|e| http_detail(StatusCode::CONFLICT, &e))?;
        }
    }
    let item = create_review_item(
        &state,
        &title,
        &summary,
        &source,
        &kind,
        payload,
        provenance,
        Some(&user.email),
        scope.as_deref(),
    )
    .map_err(|error| save_failed(&error, &headers))?;
    Ok(json_ok(&review_item_view(&item, None)))
}

pub(crate) async fn review_counts(
    State(state): State<GovernanceState>,
    headers: HeaderMap,
) -> Result<Response, Response> {
    let user = require_user(&state, &headers)?;
    let scope = gate_read(&headers);
    let mut pending_by_source = OrderedMap::new();
    let mut pending = 0i64;
    let mut snoozed = 0i64;
    super::store::with_user_reviews(&state, scope.as_deref(), &user.email, |items| {
        for item in items {
            match effective_status(item).as_str() {
                "pending" => {
                    pending += 1;
                    let source = {
                        let raw = item["source"].as_str().unwrap_or_default();
                        if raw.is_empty() {
                            "workflow_run".to_string()
                        } else {
                            raw.to_string()
                        }
                    };
                    let next = pending_by_source
                        .get(&source)
                        .and_then(Value::as_i64)
                        .unwrap_or(0)
                        + 1;
                    pending_by_source.insert(source, json!(next));
                }
                "snoozed" => snoozed += 1,
                _ => {}
            }
        }
    });
    let mut body = OrderedMap::new();
    body.insert("pending", json!(pending));
    body.insert("snoozed", json!(snoozed));
    body.insert("pending_by_source", into_value(pending_by_source));
    Ok(json_ok(&body))
}

pub(crate) async fn get_item(
    State(state): State<GovernanceState>,
    headers: HeaderMap,
    AxumPath(item_id): AxumPath<String>,
) -> Result<Response, Response> {
    let user = require_user(&state, &headers)?;
    let scope = gate_read(&headers);
    let item = load_own_review_item(&state, &item_id, scope.as_deref(), &user.email)
        .map_err(|_| not_found_localized(&headers, "review.item_not_found"))?;
    Ok(json_ok(&review_item_view(&item, None)))
}

#[derive(serde::Deserialize)]
pub(crate) struct Spoken {
    #[serde(default)]
    by_voice: bool,
}

/// Whether a spoken approval is enough for an item. It is for a staged change to a file's text,
/// which keeps what was there before. Deletions, automations, procedures and anything else that
/// lets more happen later need a press on the screen.
fn voice_may_approve(item: &Value) -> bool {
    let risk = item["provenance"]["risk"].as_str().unwrap_or_default();
    item["source"] == "change_proposal"
        && item["kind"] == "file_update"
        && !matches!(risk, "exec" | "destructive")
}

pub(crate) async fn approve_item(
    State(state): State<GovernanceState>,
    headers: HeaderMap,
    AxumPath(item_id): AxumPath<String>,
    Query(spoken): Query<Spoken>,
) -> Result<Response, Response> {
    let user = require_user(&state, &headers)?;
    let scope = gate_write(&headers);
    if spoken.by_voice {
        let item = load_own_review_item(&state, &item_id, scope.as_deref(), &user.email)
            .map_err(|_| not_found_localized(&headers, "review.item_not_found"))?;
        if !voice_may_approve(&item) {
            let detail = json!({"detail": {"error": "needs_press", "reason": "needs_press"}});
            return Err(json_status(StatusCode::CONFLICT, &detail));
        }
    }
    let item = approve_one(&state, &headers, &item_id, &user, scope.as_deref()).await?;
    Ok(json_ok(&review_item_view(&item, None)))
}

pub(crate) async fn dismiss_item(
    State(state): State<GovernanceState>,
    headers: HeaderMap,
    AxumPath(item_id): AxumPath<String>,
    body: axum::body::Bytes,
) -> Result<Response, Response> {
    let user = require_user(&state, &headers)?;
    let scope = gate_write(&headers);
    load_own_review_item(&state, &item_id, scope.as_deref(), &user.email)
        .map_err(|_| not_found_localized(&headers, "review.item_not_found"))?;
    let reason = if body.is_empty() {
        None
    } else {
        let parsed = parse_object_optional(&body)?;
        parsed
            .get("reason")
            .and_then(Value::as_str)
            .map(str::to_string)
            .filter(|s| !s.is_empty())
    };
    match transition_dismiss(
        &state,
        &item_id,
        scope.as_deref(),
        reason.as_deref(),
        "dismiss",
    ) {
        Ok(item) => Ok(json_ok(&review_item_view(&item, None))),
        Err(ReviewError::NotFound) => Err(not_found_localized(&headers, "review.item_not_found")),
        Err(ReviewError::Conflict(msg)) => Err(http_detail(StatusCode::CONFLICT, &msg)),
        Err(ReviewError::Invalid(msg)) => Err(http_detail(StatusCode::UNPROCESSABLE_ENTITY, &msg)),
        Err(ReviewError::Failed(msg)) => Err(http_detail(StatusCode::BAD_REQUEST, &msg)),
        Err(ReviewError::Storage(msg)) => Err(save_failed(&msg, &headers)),
    }
}

pub(crate) async fn snooze_item(
    State(state): State<GovernanceState>,
    headers: HeaderMap,
    AxumPath(item_id): AxumPath<String>,
    body: axum::body::Bytes,
) -> Result<Response, Response> {
    let user = require_user(&state, &headers)?;
    let scope = gate_write(&headers);
    load_own_review_item(&state, &item_id, scope.as_deref(), &user.email)
        .map_err(|_| not_found_localized(&headers, "review.item_not_found"))?;
    let parsed = parse_object(&body)?;
    require_field(&parsed, "until")?;
    let until = string_field(&parsed, "until");
    match transition_snooze(&state, &item_id, &until, scope.as_deref()) {
        Ok(item) => Ok(json_ok(&review_item_view(&item, None))),
        Err(ReviewError::NotFound) => Err(not_found_localized(&headers, "review.item_not_found")),
        Err(ReviewError::Conflict(msg)) => Err(http_detail(StatusCode::CONFLICT, &msg)),
        Err(ReviewError::Invalid(msg)) => Err(http_detail(StatusCode::UNPROCESSABLE_ENTITY, &msg)),
        Err(ReviewError::Failed(msg)) => Err(http_detail(StatusCode::BAD_REQUEST, &msg)),
        Err(ReviewError::Storage(msg)) => Err(save_failed(&msg, &headers)),
    }
}

pub(crate) async fn unsnooze_item(
    State(state): State<GovernanceState>,
    headers: HeaderMap,
    AxumPath(item_id): AxumPath<String>,
) -> Result<Response, Response> {
    let user = require_user(&state, &headers)?;
    let scope = gate_write(&headers);
    load_own_review_item(&state, &item_id, scope.as_deref(), &user.email)
        .map_err(|_| not_found_localized(&headers, "review.item_not_found"))?;
    match transition(&state, &item_id, "unsnooze", scope.as_deref(), |item| {
        item["status"] = json!("pending");
        item["snoozed_until"] = Value::Null;
    }) {
        Ok(item) => Ok(json_ok(&review_item_view(&item, None))),
        Err(ReviewError::NotFound) => Err(not_found_localized(&headers, "review.item_not_found")),
        Err(ReviewError::Conflict(msg)) => Err(http_detail(StatusCode::CONFLICT, &msg)),
        Err(ReviewError::Invalid(msg)) => Err(http_detail(StatusCode::UNPROCESSABLE_ENTITY, &msg)),
        Err(ReviewError::Failed(msg)) => Err(http_detail(StatusCode::BAD_REQUEST, &msg)),
        Err(ReviewError::Storage(msg)) => Err(save_failed(&msg, &headers)),
    }
}

pub(crate) async fn run_now_item(
    State(state): State<GovernanceState>,
    headers: HeaderMap,
    AxumPath(item_id): AxumPath<String>,
) -> Result<Response, Response> {
    let user = require_user(&state, &headers)?;
    let scope = gate_write(&headers);
    let stored = match load_own_review_item(&state, &item_id, scope.as_deref(), &user.email) {
        Ok(item) => item,
        Err(_) => return Err(not_found_localized(&headers, "review.item_not_found")),
    };
    if let Err(msg) = guard("run_now", &stored) {
        return Err(http_detail(StatusCode::CONFLICT, &msg));
    }
    let payload = stored.get("payload").cloned().unwrap_or_else(|| json!({}));
    let provenance = stored
        .get("provenance")
        .cloned()
        .unwrap_or_else(|| json!({}));
    let workflow_id = payload
        .get("workflow_id")
        .and_then(Value::as_str)
        .or_else(|| provenance.get("workflow_id").and_then(Value::as_str))
        .map(str::to_string);
    let Some(workflow_id) = workflow_id else {
        return Err(http_detail(
            StatusCode::CONFLICT,
            "review item has no workflow to run",
        ));
    };
    let workflow = match lattice_platform::review_queue::get_workflow(
        &state,
        &workflow_id,
        scope.as_deref(),
        Some(&user.email),
    ) {
        Ok(workflow) => workflow,
        Err(_) => {
            return Err(http_detail(
                StatusCode::NOT_FOUND,
                &format!("workflow not found: {workflow_id}"),
            ));
        }
    };
    let user_email = Some(user.email.as_str());
    let ctx = state
        .tool_executor
        .as_deref()
        .map(|tools| workflow_designer::ToolContext {
            tools,
            identity: &user,
            headers: &headers,
        });
    let run = workflow_designer::execute_workflow_now(
        &state.data_dir,
        &workflow,
        scope.as_deref().unwrap_or("personal"),
        user_email,
        json!({}),
        ctx.as_ref(),
    );
    let run_ref = json!({
        "id": run.get("id").cloned().unwrap_or(Value::Null),
        "status": run.get("status").cloned().unwrap_or(Value::Null),
        "workflow_id": workflow_id,
    });
    Ok(json_ok(&review_item_view(&stored, Some(("run", run_ref)))))
}

pub(crate) async fn bulk_approve(
    State(state): State<GovernanceState>,
    headers: HeaderMap,
    body: axum::body::Bytes,
) -> Result<Response, Response> {
    bulk_action(&state, &headers, &body, "approve").await
}

pub(crate) async fn bulk_dismiss(
    State(state): State<GovernanceState>,
    headers: HeaderMap,
    body: axum::body::Bytes,
) -> Result<Response, Response> {
    bulk_action(&state, &headers, &body, "dismiss").await
}

pub(crate) async fn bulk_action(
    state: &GovernanceState,
    headers: &HeaderMap,
    body: &[u8],
    action: &str,
) -> Result<Response, Response> {
    let user = require_user(state, headers)?;
    let scope = gate_write(headers);
    let parsed = parse_object(body)?;
    let ids = parsed
        .get("ids")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let wanted: Vec<String> = ids
        .iter()
        .filter_map(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .collect();
    if wanted.is_empty() {
        return Err(localized(
            headers,
            StatusCode::UNPROCESSABLE_ENTITY,
            "review.bulk_ids_required",
        ));
    }
    if wanted.len() > BULK_ACTION_CAP {
        let err = messages::http_error(
            422,
            "review.bulk_too_many",
            language(headers),
            &[("cap", &BULK_ACTION_CAP.to_string())],
        );
        let (status, body) = err.into_response_parts();
        return Err(json_status(
            StatusCode::from_u16(status).unwrap_or(StatusCode::UNPROCESSABLE_ENTITY),
            &body,
        ));
    }
    let reason = parsed
        .get("reason")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let mut results = Vec::new();
    let mut succeeded = 0i64;
    for item_id in &wanted {
        let outcome = bulk_one(
            state,
            headers,
            item_id,
            action,
            &user,
            scope.as_deref(),
            &reason,
        )
        .await;
        if map_str(&outcome, "status") == "ok" {
            succeeded += 1;
        }
        results.push(into_value(outcome));
    }
    let mut body = OrderedMap::new();
    body.insert("action", json!(action));
    body.insert("requested", json!(wanted.len() as i64));
    body.insert("succeeded", json!(succeeded));
    body.insert("failed", json!(wanted.len() as i64 - succeeded));
    body.insert("results", Value::Array(results));
    Ok(json_ok(&body))
}

pub(crate) async fn bulk_one(
    state: &GovernanceState,
    _headers: &HeaderMap,
    item_id: &str,
    action: &str,
    user: &Identity,
    scope: Option<&str>,
    reason: &str,
) -> OrderedMap {
    let result = if let Err(error) = load_own_review_item(state, item_id, scope, &user.email) {
        Err(error)
    } else if action == "dismiss" {
        transition_dismiss(
            state,
            item_id,
            scope,
            if reason.is_empty() {
                None
            } else {
                Some(reason)
            },
            "dismiss",
        )
    } else {
        approve_one_result(state, item_id, user, scope).await
    };
    let mut row = OrderedMap::new();
    row.insert("id", json!(item_id));
    match result {
        Ok(item) => {
            row.insert("status", json!("ok"));
            row.insert(
                "item_status",
                item.get("status").cloned().unwrap_or(Value::Null),
            );
            row.insert("detail", Value::Null);
        }
        Err(ReviewError::NotFound) => {
            row.insert("status", json!("not_found"));
            row.insert("item_status", Value::Null);
            row.insert("detail", Value::Null);
        }
        Err(ReviewError::Conflict(msg)) => {
            row.insert("status", json!("conflict"));
            row.insert("item_status", Value::Null);
            row.insert("detail", json!(msg));
        }
        Err(ReviewError::Failed(msg) | ReviewError::Storage(msg)) => {
            row.insert("status", json!("failed"));
            row.insert("item_status", Value::Null);
            row.insert("detail", json!(msg));
        }
        Err(ReviewError::Invalid(msg)) => {
            row.insert("status", json!("failed"));
            row.insert("item_status", Value::Null);
            row.insert("detail", json!(msg));
        }
    }
    row
}

pub(crate) async fn approve_one(
    state: &GovernanceState,
    headers: &HeaderMap,
    item_id: &str,
    user: &Identity,
    scope: Option<&str>,
) -> Result<Value, Response> {
    match approve_one_result(state, item_id, user, scope).await {
        Ok(item) => Ok(item),
        Err(ReviewError::NotFound) => Err(not_found_localized(headers, "review.item_not_found")),
        Err(ReviewError::Conflict(msg)) => {
            if let Ok(detail) = serde_json::from_str::<Value>(&msg) {
                if detail.get("error").is_some() {
                    let mut body = OrderedMap::new();
                    body.insert("detail", detail);
                    return Err(json_status(StatusCode::CONFLICT, &into_value(body)));
                }
            }
            Err(http_detail(StatusCode::CONFLICT, &msg))
        }
        Err(ReviewError::Invalid(msg)) => Err(http_detail(StatusCode::UNPROCESSABLE_ENTITY, &msg)),
        Err(ReviewError::Failed(msg)) => Err(http_detail(StatusCode::BAD_REQUEST, &msg)),
        Err(ReviewError::Storage(msg)) => Err(save_failed(&msg, headers)),
    }
}

pub(crate) async fn approve_one_result(
    state: &GovernanceState,
    item_id: &str,
    user: &Identity,
    scope: Option<&str>,
) -> Result<Value, ReviewError> {
    let stored = load_own_review_item(state, item_id, scope, &user.email)?;
    if stored.get("source").and_then(Value::as_str) == Some("change_proposal") {
        let effective = effective_status(&stored);
        if effective != "pending" && effective != "snoozed" && effective != "applying" {
            return Err(ReviewError::Conflict(format!(
                "cannot 'approve' a review item in status '{}'",
                stored
                    .get("status")
                    .and_then(Value::as_str)
                    .unwrap_or("pending")
            )));
        }
        match change_proposals::apply_proposal(state, item_id, user, scope).await {
            Ok(applied) => Ok(applied.get("item").cloned().unwrap_or_else(|| json!({}))),
            Err(ProposalConflict::NotFound(_)) => Err(ReviewError::NotFound),
            Err(ProposalConflict::Conflict(detail)) => {
                Err(ReviewError::Conflict(detail_to_string(&detail)))
            }
            Err(ProposalConflict::BadRequest(msg) | ProposalConflict::Unavailable(msg)) => {
                Err(ReviewError::Failed(msg))
            }
            Err(ProposalConflict::Storage(msg)) => Err(ReviewError::Storage(msg)),
        }
    } else if stored.get("source").and_then(Value::as_str)
        == Some(learned_procedures::REVIEW_SOURCE)
    {
        learned_procedures::ProcedureLedger::approve(state, &stored, user, scope)
    } else {
        carry_out(state, stored, user, scope).await?;
        transition_approve(state, item_id, scope)
    }
}

/// Does what an open item says before it counts as approved.
async fn carry_out(
    state: &GovernanceState,
    item: Value,
    user: &Identity,
    scope: Option<&str>,
) -> Result<(), ReviewError> {
    let kind = item.get("kind").and_then(Value::as_str).unwrap_or("");
    let effective = effective_status(&item);
    let Some(effects) = state
        .effects(kind)
        .filter(|_| effective == "pending" || effective == "snoozed")
    else {
        return Ok(());
    };
    let (user, scope) = (user.email.clone(), scope.map(str::to_owned));
    tokio::task::spawn_blocking(move || effects.carry_out(&item, &user, scope.as_deref()))
        .await
        .map_err(|error| ReviewError::Failed(error.to_string()))?
        .map(drop)
        .map_err(ReviewError::Failed)
}

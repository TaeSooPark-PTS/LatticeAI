use axum::extract::{Path as AxumPath, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::Response;
use axum::routing::{get, post};
use axum::Router;
use lattice_agent::tools::sandbox::Workspace;
use lattice_auth::messages::save_failed;
use lattice_auth::Identity;
use lattice_base::pyjson::OrderedMap;
use serde_json::{json, Value};

use super::document_edits::{self, is_document_kind, NotApplied};
use lattice_auth::audit as admin;
use lattice_base::runtime::sha256_text;
use lattice_platform::review_queue;
use lattice_platform::review_queue::{
    create_review_item, gate_read, gate_write, http_detail, json_ok, load_own_review_item,
    parse_object_optional, require_user, review_item_raw_view, GovernanceState, ReviewError,
};

pub const MOUNTED: &[(&str, &str)] = &[
    ("GET", "/api/proposals"),
    ("GET", "/api/proposals/counts"),
    ("GET", "/api/proposals/:item_id"),
    ("POST", "/api/proposals/:item_id/approve"),
    ("POST", "/api/proposals/:item_id/reject"),
];

const REBASE_HINT: &str = "제안 생성 이후 파일 상태가 바뀌었습니다. 이 제안을 거부하고 현재 파일 내용을 기준으로 제안을 다시 생성하세요.";
const ALREADY_HINT: &str = "이미 처리된 제안입니다. 다시 적용할 수 없습니다.";

const REORG_KIND: &str = "folder_reorganization";

const MAX_STAGED_BYTES: usize = lattice_auth::governance::proposals::MAX_STAGED_BYTES;

#[derive(Debug)]
pub enum ProposalConflict {
    NotFound(String),
    Conflict(Value),
    BadRequest(String),
    Unavailable(String),
    Storage(String),
}

pub fn router(state: GovernanceState) -> Router {
    Router::new()
        .route("/api/proposals", get(list_proposals))
        .route("/api/proposals/counts", get(proposal_counts))
        .route("/api/proposals/{item_id}", get(get_proposal))
        .route("/api/proposals/{item_id}/approve", post(approve_proposal))
        .route("/api/proposals/{item_id}/reject", post(reject_proposal))
        .with_state(state)
}

async fn list_proposals(
    State(state): State<GovernanceState>,
    headers: HeaderMap,
) -> Result<Response, Response> {
    let user = require_user(&state, &headers)?;
    let scope = gate_read(&headers);
    let raw: Vec<_> =
        review_queue::store::pending_changes(&state, scope.as_deref(), &user.email, |items| {
            items
                .map(review_item_raw_view)
                .map(review_queue::into_value)
                .collect()
        });
    let mut body = OrderedMap::new();
    let count = raw.len();
    body.insert("items", Value::Array(raw));
    body.insert("count", json!(count));
    let mut contract = OrderedMap::new();
    contract.insert("additive_writes", json!("auto"));
    contract.insert("mutations", json!("proposal"));
    contract.insert("deletions", json!("proposal"));
    contract.insert("applied_content", json!("exactly_as_reviewed"));
    body.insert("contract", review_queue::into_value(contract));
    Ok(json_ok(&body))
}

async fn proposal_counts(
    State(state): State<GovernanceState>,
    headers: HeaderMap,
) -> Result<Response, Response> {
    let user = require_user(&state, &headers)?;
    let scope = gate_read(&headers);
    let pending =
        review_queue::store::pending_changes(&state, scope.as_deref(), &user.email, |items| {
            items.count()
        });
    let mut body = OrderedMap::new();
    body.insert("pending", json!(pending));
    Ok(json_ok(&body))
}

async fn get_proposal(
    State(state): State<GovernanceState>,
    headers: HeaderMap,
    AxumPath(item_id): AxumPath<String>,
) -> Result<Response, Response> {
    let user = require_user(&state, &headers)?;
    let scope = gate_read(&headers);
    match load_proposal(&state, &item_id, scope.as_deref(), &user.email) {
        Ok(item) => Ok(json_ok(&review_item_raw_view(&item))),
        Err(ProposalConflict::NotFound(msg)) => Err(http_detail(StatusCode::NOT_FOUND, &msg)),
        Err(ProposalConflict::BadRequest(msg)) => Err(http_detail(StatusCode::BAD_REQUEST, &msg)),
        Err(other) => Err(http_detail(StatusCode::BAD_REQUEST, &format!("{other:?}"))),
    }
}

async fn approve_proposal(
    State(state): State<GovernanceState>,
    headers: HeaderMap,
    AxumPath(item_id): AxumPath<String>,
) -> Result<Response, Response> {
    let user = require_user(&state, &headers)?;
    let scope = gate_write(&headers);
    match apply_proposal(&state, &item_id, &user, scope.as_deref()).await {
        Ok(result) => {
            let mut body = OrderedMap::new();
            if let Some(item) = result.get("item") {
                body.insert("item", item.clone());
            }
            body.insert("applied", json!(true));
            if let Some(path) = result.get("path") {
                body.insert("path", path.clone());
            }
            if let Some(kind) = result.get("kind") {
                body.insert("kind", kind.clone());
            }
            if let Some(moves) = result.get("moves") {
                body.insert("moves", moves.clone());
            }
            Ok(json_ok(&body))
        }
        Err(ProposalConflict::NotFound(msg)) => Err(http_detail(StatusCode::NOT_FOUND, &msg)),
        Err(ProposalConflict::Conflict(detail)) => {
            let reason = detail
                .get("reason")
                .and_then(Value::as_str)
                .unwrap_or("conflict");
            let path = detail.get("path").and_then(Value::as_str).unwrap_or("");
            Err(http_detail(
                StatusCode::BAD_REQUEST,
                &format!("change proposal conflict ({reason}): {path}"),
            ))
        }
        Err(ProposalConflict::BadRequest(msg)) => Err(http_detail(StatusCode::BAD_REQUEST, &msg)),
        Err(ProposalConflict::Unavailable(msg)) => {
            Err(http_detail(StatusCode::SERVICE_UNAVAILABLE, &msg))
        }
        Err(ProposalConflict::Storage(msg)) => Err(save_failed(&msg, &headers)),
    }
}

async fn reject_proposal(
    State(state): State<GovernanceState>,
    headers: HeaderMap,
    AxumPath(item_id): AxumPath<String>,
    body: axum::body::Bytes,
) -> Result<Response, Response> {
    let user = require_user(&state, &headers)?;
    let scope = gate_write(&headers);
    load_proposal(&state, &item_id, scope.as_deref(), &user.email).map_err(|err| match err {
        ProposalConflict::NotFound(msg) => http_detail(StatusCode::NOT_FOUND, &msg),
        ProposalConflict::BadRequest(msg) => http_detail(StatusCode::BAD_REQUEST, &msg),
        other => http_detail(StatusCode::BAD_REQUEST, &format!("{other:?}")),
    })?;
    let parsed = parse_object_optional(&body)?;
    let reason = parsed
        .get("reason")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .chars()
        .take(500)
        .collect::<String>();
    let dismissed = reject_dismiss(&state, &headers, &item_id, scope.as_deref(), &reason)?;
    let mut body = OrderedMap::new();
    body.insert("item", dismissed);
    body.insert("applied", json!(false));
    body.insert("reason", json!(reason));
    Ok(json_ok(&body))
}

fn reject_dismiss(
    state: &GovernanceState,
    headers: &HeaderMap,
    item_id: &str,
    scope: Option<&str>,
    reason: &str,
) -> Result<Value, Response> {
    let updated = review_queue::transition_dismiss(
        state,
        item_id,
        scope,
        (!reason.is_empty()).then_some(reason),
        "reject",
    )
    .map_err(|error| match error {
        ReviewError::NotFound => http_detail(StatusCode::NOT_FOUND, item_id),
        ReviewError::Conflict(detail) => http_detail(StatusCode::CONFLICT, &detail),
        ReviewError::Invalid(detail) => http_detail(StatusCode::UNPROCESSABLE_ENTITY, &detail),
        ReviewError::Failed(detail) => http_detail(StatusCode::BAD_REQUEST, &detail),
        ReviewError::Storage(detail) => save_failed(&detail, headers),
    })?;
    Ok(review_queue::into_value(review_item_raw_view(&updated)))
}

fn load_proposal(
    state: &GovernanceState,
    item_id: &str,
    scope: Option<&str>,
    email: &str,
) -> Result<Value, ProposalConflict> {
    match load_own_review_item(state, item_id, scope, email) {
        Ok(item) => {
            if item.get("source").and_then(Value::as_str) != Some("change_proposal") {
                return Err(ProposalConflict::NotFound(format!(
                    "'not a change proposal: {item_id}'"
                )));
            }
            Ok(item)
        }
        Err(ReviewError::NotFound) => Err(ProposalConflict::NotFound(item_id.to_string())),
        Err(other) => Err(ProposalConflict::BadRequest(format!("{other:?}"))),
    }
}

pub async fn apply_proposal(
    state: &GovernanceState,
    item_id: &str,
    user: &Identity,
    scope: Option<&str>,
) -> Result<Value, ProposalConflict> {
    let turn = std::fs::File::options()
        .create(true)
        .truncate(false)
        .write(true)
        .open(state.data_dir.join(".proposal-apply.lock"))
        .map_err(|e| ProposalConflict::Storage(e.to_string()))?;
    turn.try_lock()
        .map_err(|_| ProposalConflict::Unavailable("Another approval is in progress".into()))?;
    let item = load_proposal(state, item_id, scope, &user.email)?;
    let payload = &item["payload"];
    let kind = item
        .get("kind")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let path = payload
        .get("path")
        .or_else(|| payload.get("root"))
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let known = ["file_update", "file_delete", REORG_KIND].contains(&kind.as_str());
    if !known && !is_document_kind(&kind) {
        return Err(ProposalConflict::BadRequest(format!(
            "unknown change proposal kind: {kind}"
        )));
    }
    let status = item
        .get("status")
        .and_then(Value::as_str)
        .unwrap_or("pending");
    let resuming = status == "applying";
    if !resuming && status != "pending" && status != "snoozed" {
        return Err(ProposalConflict::Conflict(conflict_body(
            &format!("already_{status}"),
            &path,
            &kind,
            "",
            "",
            ALREADY_HINT,
        )));
    }

    let stored_scope = item["workspace_id"].as_str().or(scope);
    if item["user_email"].as_str().unwrap_or_default() != user.email {
        return Err(ProposalConflict::NotFound(item_id.to_owned()));
    }
    let workspace = super::review_workspace::ReviewWorkspace::new(state)
        .resolve_staged(
            &user.email,
            stored_scope,
            item["provenance"]["workspace_sha256"].as_str(),
        )
        .map_err(ProposalConflict::Unavailable)?;
    let mut started = serde_json::Map::new();
    started.insert("user_email".into(), json!(user.email));
    started.insert("workspace_id".into(), json!(scope));
    started.insert("proposal_id".into(), json!(item_id));
    started.insert("path".into(), json!(path));
    started.insert("kind".into(), json!(kind));
    lattice_auth::audit::begin_action(&state.data_dir, "change_proposal_applied", started)
        .map_err(ProposalConflict::Unavailable)?;
    let receipt = state
        .data_dir
        .join(format!(".applied-{}.json", sha256_text(item_id)));
    let completed = if resuming {
        let saved = lattice_auth::atomic::read_object_for_update(&receipt)
            .map_err(|e| ProposalConflict::Storage(e.to_string()))?;
        if saved.get("id").and_then(Value::as_str) == Some(item_id) {
            Some(Value::Object(saved))
        } else if matches!(kind.as_str(), "file_update" | "file_delete") {
            let (exists, current) = snapshot(&workspace, &path)?;
            let finished = if kind == "file_delete" {
                !exists
            } else {
                exists && payload["new_content"] == current
            };
            finished.then(|| json!({}))
        } else {
            return Err(ProposalConflict::Unavailable(
                "Interrupted approval requires file review".into(),
            ));
        }
    } else {
        review_queue::update_review_item(state, item_id, scope, "claim", |item| {
            item["status"] = json!("applying")
        })
        .map_err(|err| match err {
            ReviewError::Conflict(_) => ProposalConflict::Conflict(conflict_body(
                "already_claimed",
                &path,
                &kind,
                "",
                "",
                ALREADY_HINT,
            )),
            other => ProposalConflict::Storage(other.to_string()),
        })?;
        None
    };
    let (moves, undo_proposal_id) = if let Some(saved) = completed {
        (
            saved.get("moves").filter(|v| !v.is_null()).cloned(),
            saved["undo"].as_str().map(str::to_owned),
        )
    } else {
        let mut moves = match apply_staged_change(&workspace, payload, &path, &kind) {
            Ok(result) => result,
            Err(error) => {
                review_queue::update_review_item(state, item_id, scope, "apply_failed", |item| {
                    item["status"] = json!(if resuming { "pending" } else { status })
                })
                .map_err(|err| ProposalConflict::Storage(err.to_string()))?;
                return Err(error);
            }
        };
        let undo_proposal_id = if kind == REORG_KIND {
            stage_reorganization_undo(
                state,
                &item,
                &path,
                &workspace,
                moves.as_mut(),
                user,
                stored_scope,
            )
        } else {
            None
        };

        let record = json!({"id":item_id,"moves":moves,"undo":undo_proposal_id});
        lattice_auth::atomic::try_write_text(&receipt, &record.to_string())
            .map_err(|e| ProposalConflict::Storage(e.to_string()))?;
        (moves, undo_proposal_id)
    };
    let approved = mark_approved(state, item_id, scope, undo_proposal_id.as_deref())?;
    if let Err(error) = std::fs::remove_file(&receipt) {
        if error.kind() != std::io::ErrorKind::NotFound {
            tracing::warn!(%error,"could not retire a completed approval receipt");
        }
    }
    let view = review_item_raw_view(&approved);
    let mut event = serde_json::Map::new();
    event.insert("user_email".into(), json!(user.email));
    event.insert("proposal_id".into(), json!(item_id));
    event.insert("path".into(), json!(path));
    event.insert("kind".into(), json!(kind));
    if let Some(ref undo_id) = undo_proposal_id {
        event.insert("undo_proposal_id".into(), json!(undo_id));
    }
    admin::append_audit_event(
        &admin::audit_log_path(&state.data_dir),
        "change_proposal_applied",
        event,
    );
    let mut result = json!({
        "item": review_queue::into_value(view),
        "applied": true,
        "path": path,
        "kind": kind,
    });
    if let Some(ref undo_id) = undo_proposal_id {
        result["undo_proposal_id"] = json!(undo_id);
    }
    if let Some(moves) = moves {
        result["moves"] = moves;
    }
    Ok(result)
}

fn stage_reorganization_undo(
    state: &GovernanceState,
    item: &Value,
    path: &str,
    workspace: &Workspace,
    moves_report: Option<&mut Value>,
    user: &Identity,
    scope: Option<&str>,
) -> Option<String> {
    let original_item_id = item["id"].as_str()?;
    let payload = &item["payload"];
    if payload
        .get("is_undo")
        .and_then(Value::as_bool)
        .unwrap_or(false)
    {
        return None;
    }
    let report = moves_report?;
    let applied = report.get("applied")?.as_array()?;
    if applied.is_empty() {
        return None;
    }
    let reverse_moves: Vec<Value> = applied
        .iter()
        .rev()
        .filter_map(|m| {
            let src = m.get("source")?.as_str()?;
            let dst = m.get("target")?.as_str()?;
            Some(json!({
                "source": dst,
                "target": src,
            }))
        })
        .collect();
    if reverse_moves.is_empty() {
        return None;
    }
    let root = payload
        .get("root")
        .and_then(Value::as_str)
        .unwrap_or(path)
        .to_string();
    let label = if root.trim().is_empty() {
        "."
    } else {
        root.as_str()
    };
    let count = reverse_moves.len();
    let undo_item = match create_review_item(
        state,
        &format!("폴더 재구성 되돌리기: {label}"),
        &format!("이동된 파일 {count}개를 원래 위치로 되돌립니다."),
        "change_proposal",
        REORG_KIND,
        json!({
            "root": root,
            "moves": reverse_moves,
            "is_undo": true,
            "undo_of": original_item_id,
        }),
        json!({
            "undo_of": original_item_id,
            "auto_staged_rollback": true,
            "workspace_sha256": sha256_text(&workspace.root().to_string_lossy()),
        }),
        Some(user.email.as_str()),
        scope,
    ) {
        Ok(item) => item,
        Err(error) => {
            tracing::error!(%error, "the undo of a folder reorganization could not be saved");
            report["undo_unavailable"] = json!(true);
            return None;
        }
    };
    let undo_id = undo_item.get("id").and_then(Value::as_str)?.to_string();
    report["undo_proposal_id"] = json!(undo_id);
    Some(undo_id)
}

fn mark_approved(
    state: &GovernanceState,
    item_id: &str,
    scope: Option<&str>,
    undo_proposal_id: Option<&str>,
) -> Result<Value, ProposalConflict> {
    review_queue::update_review_item(state, item_id, scope, "applied", |item| {
        item["status"] = json!("approved");
        if item.get("snoozed_until").is_some_and(|v| !v.is_null()) {
            item["snoozed_until"] = Value::Null;
        }
        if let Some(undo_id) = undo_proposal_id {
            if !item.get("provenance").is_some_and(Value::is_object) {
                item["provenance"] = json!({});
            }
            item["provenance"]["undo_proposal_id"] = json!(undo_id);
        }
    })
    .map_err(|error| match error {
        ReviewError::Conflict(detail)
        | ReviewError::Invalid(detail)
        | ReviewError::Failed(detail) => ProposalConflict::BadRequest(detail),
        ReviewError::Storage(detail) => ProposalConflict::Storage(detail),
        ReviewError::NotFound => ProposalConflict::NotFound(item_id.to_string()),
    })
}

fn conflict_body(
    reason: &str,
    path: &str,
    kind: &str,
    base_sha256: &str,
    current_sha256: &str,
    rebase_hint: &str,
) -> Value {
    let mut body = OrderedMap::new();
    body.insert("error", json!("change_proposal_conflict"));
    body.insert("conflict", json!(true));
    body.insert("reason", json!(reason));
    body.insert("path", json!(path));
    body.insert("kind", json!(kind));
    body.insert("base_sha256", json!(base_sha256));
    body.insert("current_sha256", json!(current_sha256));
    body.insert("rebase_hint", json!(rebase_hint));
    review_queue::into_value(body)
}

pub fn apply_staged_change(
    workspace: &Workspace,
    payload: &Value,
    path: &str,
    kind: &str,
) -> Result<Option<Value>, ProposalConflict> {
    if kind == REORG_KIND {
        return apply_reorganization(workspace, payload).map(Some);
    }
    if is_document_kind(kind) {
        return document_edits::apply(workspace, path, kind, payload)
            .map(|()| None)
            .map_err(|refused| document_conflict(refused, payload, path, kind));
    }
    check_base_unchanged(workspace, payload, path, kind)?;
    let target = resolve(workspace, path)?;
    if kind == "file_update" {
        let content = payload
            .get("new_content")
            .and_then(Value::as_str)
            .ok_or_else(|| ProposalConflict::BadRequest("missing staged content".into()))?;
        if content.len() > MAX_STAGED_BYTES
            || payload
                .get("after_bytes")
                .and_then(Value::as_u64)
                .is_some_and(|n| n != content.len() as u64)
        {
            return Err(ProposalConflict::BadRequest(
                "Invalid staged size. Recreate the proposal.".into(),
            ));
        }
        let write = if payload["base_exists"] == false {
            lattice_auth::atomic::create_text(&target, content)
        } else {
            lattice_auth::atomic::try_edit_text(&target, content)
        };
        write.map_err(|error| {
            if error.kind() == std::io::ErrorKind::AlreadyExists {
                return ProposalConflict::Conflict(conflict_body(
                    "file_created_since_proposal",
                    path,
                    kind,
                    "",
                    "",
                    REBASE_HINT,
                ));
            }
            ProposalConflict::Unavailable(format!("Cannot write {path}. {error}"))
        })?;
    } else if kind == "file_delete" {
        std::fs::remove_file(&target).map_err(|error| {
            if error.kind() == std::io::ErrorKind::NotFound {
                ProposalConflict::Conflict(conflict_body(
                    "file_missing",
                    path,
                    kind,
                    "",
                    "",
                    REBASE_HINT,
                ))
            } else {
                ProposalConflict::Unavailable(format!("Cannot delete {path}. {error}"))
            }
        })?;
    }
    Ok(None)
}

fn document_conflict(
    refused: NotApplied,
    payload: &Value,
    path: &str,
    kind: &str,
) -> ProposalConflict {
    let base = payload
        .get("base_sha256")
        .and_then(Value::as_str)
        .unwrap_or("");
    let (reason, current) = match refused {
        NotApplied::Invalid(detail) => return ProposalConflict::BadRequest(detail),
        NotApplied::Missing => ("file_deleted_since_proposal", String::new()),
        NotApplied::Changed { current_sha256 } => ("file_modified_since_proposal", current_sha256),
    };
    ProposalConflict::Conflict(conflict_body(
        reason,
        path,
        kind,
        base,
        &current,
        REBASE_HINT,
    ))
}

fn check_base_unchanged(
    workspace: &Workspace,
    payload: &Value,
    path: &str,
    kind: &str,
) -> Result<(), ProposalConflict> {
    if !payload["base_sha256"].is_string()
        || !payload["base_exists"].is_boolean()
        || (kind == "file_delete" && payload["base_exists"] != true)
    {
        return Err(ProposalConflict::Conflict(conflict_body(
            "missing_base",
            path,
            kind,
            "",
            "",
            REBASE_HINT,
        )));
    }
    let base_exists = payload
        .get("base_exists")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let base_sha256 = payload
        .get("base_sha256")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let (current_exists, current_content) = snapshot(workspace, path).map_err(|err| match err {
        ProposalConflict::BadRequest(detail) if detail.contains("too large") => {
            ProposalConflict::Conflict(conflict_body(
                "file_modified_since_proposal",
                path,
                kind,
                &base_sha256,
                "",
                REBASE_HINT,
            ))
        }
        other => other,
    })?;
    let current_sha256 = if current_exists {
        sha256_text(&current_content)
    } else {
        String::new()
    };
    if !base_exists {
        if current_exists {
            return Err(ProposalConflict::Conflict(conflict_body(
                "file_created_since_proposal",
                path,
                kind,
                "",
                &current_sha256,
                REBASE_HINT,
            )));
        }
        return Ok(());
    }
    if !current_exists {
        return Err(ProposalConflict::Conflict(conflict_body(
            "file_deleted_since_proposal",
            path,
            kind,
            &base_sha256,
            "",
            REBASE_HINT,
        )));
    }
    if current_sha256 != base_sha256 || current_content.len() > MAX_STAGED_BYTES {
        return Err(ProposalConflict::Conflict(conflict_body(
            "file_modified_since_proposal",
            path,
            kind,
            &base_sha256,
            &current_sha256,
            REBASE_HINT,
        )));
    }
    Ok(())
}

fn apply_reorganization(workspace: &Workspace, payload: &Value) -> Result<Value, ProposalConflict> {
    let root = payload
        .get("root")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim_matches('/')
        .to_string();
    let join = |relative: &str| {
        if root.is_empty() {
            relative.to_string()
        } else {
            format!("{root}/{relative}")
        }
    };
    let mut applied: Vec<Value> = Vec::new();
    let mut skipped: Vec<Value> = Vec::new();
    for move_spec in payload
        .get("moves")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let source_rel = move_spec
            .get("source")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let target_rel = move_spec
            .get("target")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        if source_rel.is_empty() || target_rel.is_empty() {
            skipped.push(json!({"source": source_rel, "reason": "incomplete_move"}));
            continue;
        }
        let (source, target) = match (
            resolve(workspace, &join(&source_rel)),
            resolve(workspace, &join(&target_rel)),
        ) {
            (Ok(source), Ok(target)) => (source, target),
            (Err(ProposalConflict::BadRequest(detail)), _)
            | (_, Err(ProposalConflict::BadRequest(detail))) => {
                skipped.push(json!({"source":source_rel,"target":target_rel,"reason":"move_failed","detail":detail}));
                continue;
            }
            (Err(error), _) | (_, Err(error)) => return Err(error),
        };
        if !source.is_file() {
            skipped.push(json!({"source": source_rel, "reason": "source_missing"}));
            continue;
        }
        if target.exists() {
            skipped.push(json!({"source": source_rel, "reason": "target_exists"}));
            continue;
        }
        let moved = target
            .parent()
            .map_or(Ok(()), std::fs::create_dir_all)
            .and_then(|()| move_new(&source, &target));
        if let Err(error) = moved {
            skipped.push(json!({"source":source_rel,"target":target_rel,"reason":"move_failed","detail":error.to_string()}));
            continue;
        }
        applied.push(json!({"source": source_rel, "target": target_rel}));
    }
    if applied.is_empty() {
        return Err(ProposalConflict::Conflict(json!({
            "error":"change_proposal_conflict","conflict":true,"reason":"no_moves_applied",
            "applied":[],"applied_count":0,"skipped":skipped,"skipped_count":skipped.len()
        })));
    }
    Ok(json!({
        "applied": applied,
        "applied_count": applied.len(),
        "skipped": skipped,
        "skipped_count": skipped.len(),
        "deleted": 0,
    }))
}

fn resolve(workspace: &Workspace, path: &str) -> Result<std::path::PathBuf, ProposalConflict> {
    workspace
        .resolve(path)
        .map_err(|error| ProposalConflict::BadRequest(error.message))
}

pub(super) fn snapshot(
    workspace: &Workspace,
    path: &str,
) -> Result<(bool, String), ProposalConflict> {
    let target = resolve(workspace, path)?;
    match std::fs::metadata(&target) {
        Ok(_) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok((false, String::new()))
        }
        Err(error) => return Err(ProposalConflict::BadRequest(error.to_string())),
    }
    let bytes =
        lattice_agent::tools::safe_io::safe_read_bytes(workspace, &target, MAX_STAGED_BYTES as u64)
            .map_err(|error| ProposalConflict::BadRequest(error.message))?;
    String::from_utf8(bytes)
        .map(|text| (true, text))
        .map_err(|_| ProposalConflict::BadRequest(format!("{path} is not UTF-8")))
}

fn move_new(source: &std::path::Path, target: &std::path::Path) -> std::io::Result<()> {
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    {
        use rustix::fs::{renameat_with, RenameFlags, CWD};
        renameat_with(CWD, source, CWD, target, RenameFlags::NOREPLACE).map_err(Into::into)
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    {
        std::fs::hard_link(source, target)?;
        std::fs::remove_file(source)
    }
}

#[test]
fn missing_bases_large_replacements_and_racing_creates_fail_closed() {
    let dir = tempfile::tempdir().unwrap();
    let ws = Workspace::new(dir.path()).unwrap();
    let target = dir.path().join("target");
    std::fs::write(&target, "mine").unwrap();
    for kind in ["file_delete", "file_update"] {
        assert!(matches!(
            apply_staged_change(&ws, &json!({"new_content":"bad"}), "target", kind),
            Err(ProposalConflict::Conflict(_))
        ));
    }
    let from = dir.path().join("source");
    std::fs::write(&from, "source").unwrap();
    assert!(move_new(&from, &target).is_err());
    assert!(lattice_auth::atomic::create_text(&target, "bad").is_err());
    assert_eq!(std::fs::read(&target).unwrap(), b"mine");
    assert_eq!(std::fs::read(&from).unwrap(), b"source");
    std::fs::File::create(&target)
        .unwrap()
        .set_len(1 << 30)
        .unwrap();
    let payload = json!({"base_exists":true,"base_sha256":sha256_text("mine")});
    assert!(matches!(
        apply_staged_change(&ws, &payload, "target", "file_delete"),
        Err(ProposalConflict::Conflict(_))
    ));
}

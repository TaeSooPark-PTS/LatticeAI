use axum::extract::{Path as AxumPath, Query, State};
use axum::http::HeaderMap;
use axum::response::Response;
use axum::routing::{get, post};
use axum::{http::StatusCode, Router};
use lattice_auth::messages::save_failed;
use lattice_base::pyjson::OrderedMap;
use serde_json::{json, Value};

use lattice_platform::review_queue;
use lattice_platform::review_queue::{
    http_detail, json_ok, language, now_iso, parse_object, require_admin, require_field,
    require_user, string_field, string_field_or, GovernanceState,
};

pub const MOUNTED: &[(&str, &str)] = &[
    ("GET", "/api/hooks"),
    ("POST", "/api/hooks/disable"),
    ("POST", "/api/hooks/enable"),
    ("POST", "/api/hooks/fire"),
    ("POST", "/api/hooks/register"),
    ("POST", "/api/hooks/reorder"),
    ("POST", "/api/hooks/run"),
    ("GET", "/api/hooks/runs"),
    ("DELETE", "/api/hooks/*hook_id"),
    ("GET", "/api/hooks/*hook_id"),
];

pub(crate) const HOOK_KINDS: &[&str] = &[
    "pre_run",
    "post_run",
    "pre_tool",
    "post_tool",
    "pre_workflow",
    "post_workflow",
    "pre_upload",
    "post_upload",
    "pre_index",
    "post_index",
    "agent",
];

pub(crate) const BRAIN_EVENT_TRIGGERS: &str = "user:brain-event-triggers";

pub(crate) fn builtin_hooks() -> Vec<Value> {
    catalog::BUILTIN_HOOKS
        .iter()
        .map(catalog::BuiltinHook::to_json)
        .collect()
}

mod catalog;
mod sink;
mod store;
pub use sink::NativeHookSink;
pub use store::HooksStore;
use store::{alias_kind, HooksError};

pub fn router(state: HooksState) -> Router {
    Router::new()
        .route("/api/hooks", get(list_hooks))
        .route("/api/hooks/runs", get(hook_runs))
        .route("/api/hooks/run", post(run_hooks))
        .route("/api/hooks/fire", post(fire_hooks))
        .route("/api/hooks/enable", post(enable_hook))
        .route("/api/hooks/disable", post(disable_hook))
        .route("/api/hooks/reorder", post(reorder_hooks))
        .route("/api/hooks/register", post(register_hook))
        .route(
            "/api/hooks/{*hook_id}",
            get(inspect_hook).delete(remove_hook),
        )
        .with_state(state)
}

#[derive(Clone)]
pub struct HooksState {
    pub gov: GovernanceState,
    pub hooks: HooksStore,
}

impl HooksState {
    pub fn new(gov: GovernanceState) -> Self {
        let hooks = HooksStore::open(&gov.data_dir);
        Self { gov, hooks }
    }

    pub fn with_store(gov: GovernanceState, hooks: HooksStore) -> Self {
        Self { gov, hooks }
    }
}

#[derive(Debug, Default, serde::Deserialize)]
struct ListQuery {
    kind: Option<String>,
}

#[derive(Debug, Default, serde::Deserialize)]
struct RunsQuery {
    limit: Option<i64>,
    kind: Option<String>,
}

async fn list_hooks(
    State(state): State<HooksState>,
    headers: HeaderMap,
    Query(query): Query<ListQuery>,
) -> Result<Response, Response> {
    require_user(&state.gov, &headers)?;
    let _ = language(&headers);
    Ok(json_ok(&state.hooks.list(query.kind.as_deref())))
}

async fn hook_runs(
    State(state): State<HooksState>,
    headers: HeaderMap,
    Query(query): Query<RunsQuery>,
) -> Result<Response, Response> {
    require_user(&state.gov, &headers)?;
    let limit = query.limit.unwrap_or(50);
    Ok(json_ok(
        &state.hooks.recent_runs(limit, query.kind.as_deref()),
    ))
}

async fn inspect_hook(
    State(state): State<HooksState>,
    headers: HeaderMap,
    AxumPath(hook_id): AxumPath<String>,
) -> Result<Response, Response> {
    require_user(&state.gov, &headers)?;
    match state.hooks.inspect(&hook_id) {
        Some(hook) => {
            let mut body = OrderedMap::new();
            body.insert("hook", hook);
            Ok(json_ok(&body))
        }
        None => Err(http_detail(
            StatusCode::NOT_FOUND,
            &format!("Hook not found: {hook_id}"),
        )),
    }
}

fn refuse(error: HooksError, hook_id: &str, headers: &HeaderMap) -> Response {
    match error {
        HooksError::NotFound => {
            http_detail(StatusCode::NOT_FOUND, &format!("Hook not found: {hook_id}"))
        }
        HooksError::BadRequest(detail) => http_detail(StatusCode::BAD_REQUEST, &detail),
        HooksError::Storage(error) => save_failed(&error, headers),
    }
}

async fn enable_hook(
    State(state): State<HooksState>,
    headers: HeaderMap,
    body: axum::body::Bytes,
) -> Result<Response, Response> {
    require_admin(&state.gov, &headers)?;
    let parsed = parse_object(&body)?;
    require_field(&parsed, "hook_id")?;
    let hook_id = string_field(&parsed, "hook_id");
    let enabled = parsed
        .get("enabled")
        .and_then(Value::as_bool)
        .unwrap_or(true);
    let hook = state
        .hooks
        .set_enabled(&hook_id, enabled)
        .map_err(|error| refuse(error, &hook_id, &headers))?;
    let mut body = OrderedMap::new();
    body.insert("hook", hook);
    Ok(json_ok(&body))
}

async fn disable_hook(
    State(state): State<HooksState>,
    headers: HeaderMap,
    body: axum::body::Bytes,
) -> Result<Response, Response> {
    require_admin(&state.gov, &headers)?;
    let parsed = parse_object(&body)?;
    require_field(&parsed, "hook_id")?;
    let hook_id = string_field(&parsed, "hook_id");
    let hook = state
        .hooks
        .set_enabled(&hook_id, false)
        .map_err(|error| refuse(error, &hook_id, &headers))?;
    let mut body = OrderedMap::new();
    body.insert("hook", hook);
    Ok(json_ok(&body))
}

async fn reorder_hooks(
    State(state): State<HooksState>,
    headers: HeaderMap,
    body: axum::body::Bytes,
) -> Result<Response, Response> {
    require_admin(&state.gov, &headers)?;
    let parsed = parse_object(&body)?;
    require_field(&parsed, "kind")?;
    let kind = string_field(&parsed, "kind");
    let ids: Vec<String> = parsed
        .get("ordered_ids")
        .and_then(Value::as_array)
        .map(|rows| {
            rows.iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default();
    let listed = state
        .hooks
        .reorder(&kind, &ids)
        .map_err(|error| refuse(error, "", &headers))?;
    Ok(json_ok(&listed))
}

async fn register_hook(
    State(state): State<HooksState>,
    headers: HeaderMap,
    body: axum::body::Bytes,
) -> Result<Response, Response> {
    require_admin(&state.gov, &headers)?;
    let parsed = parse_object(&body)?;
    let name = string_field(&parsed, "name");
    let kind = string_field(&parsed, "kind");
    match state.hooks.register(
        &name,
        &kind,
        &string_field_or(&parsed, "description", ""),
        &string_field_or(&parsed, "command", ""),
        parsed
            .get("order")
            .and_then(Value::as_i64)
            .map(|n| n as i32),
        parsed
            .get("enabled")
            .and_then(Value::as_bool)
            .unwrap_or(true),
    ) {
        Ok(entry) => {
            let mut body = OrderedMap::new();
            body.insert("hook", entry);
            Ok(json_ok(&body))
        }
        Err(error) => Err(refuse(error, &name, &headers)),
    }
}

async fn remove_hook(
    State(state): State<HooksState>,
    headers: HeaderMap,
    AxumPath(hook_id): AxumPath<String>,
) -> Result<Response, Response> {
    require_admin(&state.gov, &headers)?;
    match state.hooks.remove(&hook_id) {
        Ok(removed) => {
            let mut body = OrderedMap::new();
            body.insert("removed", json!(removed));
            Ok(json_ok(&body))
        }
        Err(error) => Err(refuse(error, &hook_id, &headers)),
    }
}

async fn run_hooks(
    State(state): State<HooksState>,
    headers: HeaderMap,
    body: axum::body::Bytes,
) -> Result<Response, Response> {
    require_admin(&state.gov, &headers)?;
    let parsed = parse_object(&body)?;
    let hook_id = parsed
        .get("hook_id")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let kind = parsed
        .get("kind")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    if hook_id.is_none() && kind.is_none() {
        return Err(http_detail(
            StatusCode::BAD_REQUEST,
            "Provide a 'kind' or a 'hook_id' to run.",
        ));
    }
    if let Some(id) = hook_id {
        match state.hooks.get(&id) {
            None => {
                return Err(http_detail(
                    StatusCode::NOT_FOUND,
                    &format!("Hook not found: '{id}'"),
                ));
            }
            Some(hook) => {
                return dispatch_one(&state, &hook, &parsed).await;
            }
        }
    }
    let kind = kind.expect("kind present");
    dispatch_kind(&state, &kind, &parsed).await
}

async fn fire_hooks(
    state: State<HooksState>,
    headers: HeaderMap,
    body: axum::body::Bytes,
) -> Result<Response, Response> {
    run_hooks(state, headers, body).await
}

async fn dispatch_one(
    state: &HooksState,
    hook: &Value,
    req: &serde_json::Map<String, Value>,
) -> Result<Response, Response> {
    let command = hook
        .get("command")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_string();
    if command.is_empty() {
        let result = state.hooks.record_advisory(hook, req);
        return Ok(json_status_value(result));
    }
    Ok(json_status_value(run_command_hook(state, hook, req).await))
}

async fn run_command_hook(
    state: &HooksState,
    hook: &Value,
    req: &serde_json::Map<String, Value>,
) -> Value {
    let (hooks, hook, req) = (state.hooks.clone(), hook.clone(), req.clone());
    match tokio::task::spawn_blocking(move || sink::run_manual(&hooks, &hook, &req)).await {
        Ok(entry) => entry,
        Err(join) => json!({"status": "error", "detail": format!("hook task failed: {join}")}),
    }
}

async fn dispatch_kind(
    state: &HooksState,
    kind: &str,
    req: &serde_json::Map<String, Value>,
) -> Result<Response, Response> {
    let kind = alias_kind(kind);
    if !HOOK_KINDS.contains(&kind) {
        return Err(http_detail(
            StatusCode::BAD_REQUEST,
            &format!("kind must be one of {}", HOOK_KINDS.join(", ")),
        ));
    }
    let hooks = state.hooks.enabled_of_kind(kind);
    let mut results = Vec::new();
    for hook in hooks {
        let command = hook
            .get("command")
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim();
        if command.is_empty() {
            results.push(state.hooks.record_advisory(&hook, req));
            continue;
        }
        results.push(run_command_hook(state, &hook, req).await);
    }
    let mut body = OrderedMap::new();
    body.insert("kind", json!(kind));
    body.insert(
        "event",
        json!(req.get("event").and_then(Value::as_str).unwrap_or(kind)),
    );
    body.insert("ran", json!(results.len() as i64));
    body.insert("blocked", json!(false));
    body.insert("block_reason", json!(""));
    body.insert("results", Value::Array(results));
    body.insert("generated_at", json!(now_iso()));
    Ok(json_ok(&body))
}

fn json_status_value(value: Value) -> Response {
    review_queue::json_status(StatusCode::OK, &value)
}

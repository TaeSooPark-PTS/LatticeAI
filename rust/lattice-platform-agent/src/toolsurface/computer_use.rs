use std::path::PathBuf;
use std::sync::Arc;

use axum::body::Bytes;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::response::Response;
use axum::routing::{get, post};
use axum::Router;
use lattice_agent::tools::pointer::{self, OnBehalf, PointerActuator};
use lattice_agent::tools::CallScope;
use lattice_auth::{AuthState, TrustLabel};
use lattice_base::pyjson::OrderedMap;
use lattice_harness_api::actionable::{ActionCode, ActionableError};
use serde_json::{json, Value};

use lattice_auth::http_reply::{json_ok, missing_fields, parse_json_object};

pub const MOUNTED: &[(&str, &str)] = &[
    ("GET", "/tools/chrome_status"),
    ("GET", "/tools/computer_use_status"),
    ("GET", "/cu/status"),
    ("GET", "/cu/screenshot"),
    ("POST", "/cu/open_app"),
    ("POST", "/cu/open_url"),
    ("POST", "/cu/click"),
    ("POST", "/cu/type"),
    ("POST", "/cu/key"),
    ("POST", "/cu/scroll"),
    ("POST", "/cu/move"),
    ("POST", "/cu/drag"),
    ("POST", "/cu/agent"),
];

#[derive(Clone)]
pub struct ComputerUseState {
    pub auth: Arc<AuthState>,
    pub pointer: Option<Arc<dyn PointerActuator>>,
    pub agent_root: PathBuf,
    pub model_loaded: bool,
}

impl ComputerUseState {
    pub fn new(
        auth: Arc<AuthState>,
        pointer: Option<Arc<dyn PointerActuator>>,
        agent_root: PathBuf,
    ) -> Self {
        Self {
            auth,
            pointer,
            agent_root,
            model_loaded: false,
        }
    }
}

pub fn router(state: ComputerUseState) -> Router {
    Router::new()
        .route("/tools/chrome_status", get(chrome_status))
        .route("/tools/computer_use_status", get(computer_use_status))
        .route("/cu/status", get(cu_status))
        .route("/cu/screenshot", get(cu_screenshot))
        .route("/cu/open_app", post(cu_open_app))
        .route("/cu/open_url", post(cu_open_url))
        .route("/cu/click", post(cu_click))
        .route("/cu/type", post(cu_type))
        .route("/cu/key", post(cu_key))
        .route("/cu/scroll", post(cu_scroll))
        .route("/cu/move", post(cu_move))
        .route("/cu/drag", post(cu_drag))
        .route("/cu/agent", post(cu_agent))
        .with_state(state)
}

fn wrapped(state: &ComputerUseState, result: Value) -> OrderedMap {
    let mut map = OrderedMap::new();
    map.insert("status", json!("ok"));
    map.insert(
        "workspace",
        json!(state.agent_root.to_string_lossy().to_string()),
    );
    map.insert("result", result);
    map
}

fn pointer_status(state: &ComputerUseState) -> Value {
    match &state.pointer {
        Some(actuator) => actuator.status(),
        None => json!({
            "available": false,
            "reason": "worker is not configured",
        }),
    }
}

async fn chrome_status(State(state): State<ComputerUseState>, headers: HeaderMap) -> Response {
    if let Err(refusal) = state.auth.require_user(&headers) {
        return refusal;
    }
    super::unsupported("Chrome automation")
}

async fn computer_use_status(
    State(state): State<ComputerUseState>,
    headers: HeaderMap,
) -> Response {
    if let Err(refusal) = state.auth.require_user(&headers) {
        return refusal;
    }
    json_ok(wrapped(&state, pointer_status(&state)))
}

async fn cu_status(State(state): State<ComputerUseState>, headers: HeaderMap) -> Response {
    if let Err(refusal) = state.auth.require_user(&headers) {
        return refusal;
    }
    json_ok(pointer_status(&state))
}

async fn cu_screenshot(State(state): State<ComputerUseState>, headers: HeaderMap) -> Response {
    if let Err(refusal) = state.auth.require_user(&headers) {
        return refusal;
    }
    dispatch(
        &state,
        CallScope::default(),
        "computer_screenshot",
        json!({}),
    )
    .await
}

async fn cu_open_app(
    State(state): State<ComputerUseState>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    if let Err(refusal) = state.auth.require_user(&headers) {
        return refusal;
    }
    if !body.is_empty() {
        if let Err(r) = parse_json_object(&body) {
            return r;
        }
    }
    super::unsupported("Desktop application launching")
}

async fn cu_open_url(
    State(state): State<ComputerUseState>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    if let Err(refusal) = require_after_validation(&state, &headers, &body, &["url"]) {
        return refusal;
    }
    super::unsupported("Browser URL launching")
}

async fn cu_click(
    State(state): State<ComputerUseState>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let user = match require_after_validation(&state, &headers, &body, &["x", "y"]) {
        Ok(user) => user,
        Err(refusal) => return refusal,
    };
    let object = parse_json_object(&body).unwrap_or_default();
    dispatch(
        &state,
        user,
        "computer_click",
        json!({
            "x": object.get("x"),
            "y": object.get("y"),
            "button": object.get("button").cloned().unwrap_or(json!("left")),
            "double": object.get("double").cloned().unwrap_or(json!(false)),
        }),
    )
    .await
}

async fn cu_type(
    State(state): State<ComputerUseState>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let user = match require_after_validation(&state, &headers, &body, &["text"]) {
        Ok(user) => user,
        Err(refusal) => return refusal,
    };
    let object = parse_json_object(&body).unwrap_or_default();
    dispatch(
        &state,
        user,
        "computer_type",
        json!({
            "text": object.get("text"),
            "interval": object.get("interval").cloned().unwrap_or(json!(0.04)),
        }),
    )
    .await
}

async fn cu_key(
    State(state): State<ComputerUseState>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let user = match require_after_validation(&state, &headers, &body, &["key"]) {
        Ok(user) => user,
        Err(refusal) => return refusal,
    };
    let object = parse_json_object(&body).unwrap_or_default();
    dispatch(
        &state,
        user,
        "computer_key",
        json!({"key": object.get("key")}),
    )
    .await
}

async fn cu_scroll(
    State(state): State<ComputerUseState>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let user = match require_after_validation(&state, &headers, &body, &["x", "y"]) {
        Ok(user) => user,
        Err(refusal) => return refusal,
    };
    let object = parse_json_object(&body).unwrap_or_default();
    dispatch(
        &state,
        user,
        "computer_scroll",
        json!({
            "x": object.get("x"),
            "y": object.get("y"),
            "direction": object.get("direction").cloned().unwrap_or(json!("down")),
            "clicks": object.get("clicks").cloned().unwrap_or(json!(3)),
        }),
    )
    .await
}

async fn cu_move(
    State(state): State<ComputerUseState>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let user = match require_after_validation(&state, &headers, &body, &["x", "y"]) {
        Ok(user) => user,
        Err(refusal) => return refusal,
    };
    let object = parse_json_object(&body).unwrap_or_default();
    dispatch(
        &state,
        user,
        "computer_move",
        json!({"x": object.get("x"), "y": object.get("y")}),
    )
    .await
}

async fn cu_drag(
    State(state): State<ComputerUseState>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let user = match require_after_validation(&state, &headers, &body, &["x1", "y1", "x2", "y2"]) {
        Ok(user) => user,
        Err(refusal) => return refusal,
    };
    let object = parse_json_object(&body).unwrap_or_default();
    dispatch(
        &state,
        user,
        "computer_drag",
        json!({
            "x1": object.get("x1"),
            "y1": object.get("y1"),
            "x2": object.get("x2"),
            "y2": object.get("y2"),
        }),
    )
    .await
}

async fn cu_agent(
    State(state): State<ComputerUseState>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    if let Err(refusal) = state.auth.require_user(&headers) {
        return refusal;
    }
    let object = match parse_json_object(&body) {
        Ok(v) => v,
        Err(refusal) => return refusal,
    };
    if !object.contains_key("task") {
        return missing_fields(&object, &["task"]);
    }
    super::unsupported("Computer and browser automation")
}

fn require_after_validation(
    state: &ComputerUseState,
    headers: &HeaderMap,
    body: &[u8],
    required: &[&str],
) -> Result<CallScope, Response> {
    let object = parse_json_object(body)?;
    let missing: Vec<&str> = required
        .iter()
        .copied()
        .filter(|name| !object.contains_key(*name))
        .collect();
    if !missing.is_empty() {
        return Err(missing_fields(&object, &missing));
    }
    state.auth.require_user(headers).map(|user| CallScope {
        user_email: Some(user.email),
        workspace_id: None,
    })
}

fn unavailable() -> Response {
    use axum::response::IntoResponse;
    let mut error = ActionableError::new(ActionCode::BackendOffline);
    error.action_target = None;
    error.message = "Desktop control is unavailable.".into();
    error.remediation_steps = vec!["Check the native actuator and desktop permissions.".into()];
    (
        StatusCode::SERVICE_UNAVAILABLE,
        axum::Json(json!({"status":"error","error":error})),
    )
        .into_response()
}

async fn dispatch(state: &ComputerUseState, user: CallScope, tool: &str, args: Value) -> Response {
    let Some(pointer) = state
        .pointer
        .as_ref()
        .filter(|p| p.status()["available"] == true)
    else {
        return unavailable();
    };
    let outcome = if tool == "computer_screenshot" {
        pointer.screenshot().await
    } else {
        pointer::pointer_tool(
            state.pointer.as_ref(),
            tool,
            &args.as_object().cloned().unwrap_or_default(),
            OnBehalf {
                scope: &user,
                origin: TrustLabel::UserDirect,
            },
        )
        .await
    };
    match outcome {
        Ok(result) if tool == "computer_screenshot" => json_ok(result),
        Ok(result) => json_ok(wrapped(state, result)),
        Err(_) => unavailable(),
    }
}

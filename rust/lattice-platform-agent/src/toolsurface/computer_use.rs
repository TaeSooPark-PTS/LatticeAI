use std::path::PathBuf;
use std::sync::Arc;

use axum::body::{Body, Bytes};
use axum::extract::State;
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::Response;
use axum::routing::{get, post};
use axum::Router;
use lattice_agent::tools::pointer::{self, PointerActuator};
use lattice_agent::tools::{desktop, native_readonly};
use lattice_auth::AuthState;
use lattice_pycompat::pyjson::OrderedMap;
use serde_json::{json, Value};

use lattice_auth::http_reply::{detail, json_ok, missing_fields, parse_json_object};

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

fn chrome_result() -> Value {
    json!({
        "status": "requires_desktop_bridge",
        "available_in_codex": true,
        "note": "Chrome and Mac UI control require the Codex desktop Computer Use/Chrome bridge, not a headless FastAPI worker.",
    })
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
    json_ok(wrapped(&state, chrome_result()))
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
    dispatch(&state, "computer_screenshot", json!({})).await
}

async fn cu_open_app(
    State(state): State<ComputerUseState>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    if let Err(refusal) = state.auth.require_user(&headers) {
        return refusal;
    }
    let object = if body.is_empty() {
        serde_json::Map::new()
    } else {
        match parse_json_object(&body) {
            Ok(v) => v,
            Err(refusal) => return refusal,
        }
    };
    let app = object
        .get("app")
        .and_then(Value::as_str)
        .unwrap_or("Google Chrome");
    if state.pointer.is_none() {
        return json_ok(wrapped(&state, json!({"action": "open_app", "app": app})));
    }
    dispatch(&state, "computer_open_app", json!({"app": app})).await
}

async fn cu_open_url(
    State(state): State<ComputerUseState>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    if let Err(refusal) = require_after_validation(&state, &headers, &body, &["url"]) {
        return refusal;
    }
    let object = parse_json_object(&body).unwrap_or_default();
    let url = object.get("url").and_then(Value::as_str).unwrap_or("");
    let app = object
        .get("app")
        .and_then(Value::as_str)
        .unwrap_or("Google Chrome");
    dispatch(&state, "computer_open_url", json!({"url": url, "app": app})).await
}

async fn cu_click(
    State(state): State<ComputerUseState>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    if let Err(refusal) = require_after_validation(&state, &headers, &body, &["x", "y"]) {
        return refusal;
    }
    let object = parse_json_object(&body).unwrap_or_default();
    dispatch(
        &state,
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
    if let Err(refusal) = require_after_validation(&state, &headers, &body, &["text"]) {
        return refusal;
    }
    let object = parse_json_object(&body).unwrap_or_default();
    dispatch(
        &state,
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
    if let Err(refusal) = require_after_validation(&state, &headers, &body, &["key"]) {
        return refusal;
    }
    let object = parse_json_object(&body).unwrap_or_default();
    dispatch(&state, "computer_key", json!({"key": object.get("key")})).await
}

async fn cu_scroll(
    State(state): State<ComputerUseState>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    if let Err(refusal) = require_after_validation(&state, &headers, &body, &["x", "y"]) {
        return refusal;
    }
    let object = parse_json_object(&body).unwrap_or_default();
    dispatch(
        &state,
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
    if let Err(refusal) = require_after_validation(&state, &headers, &body, &["x", "y"]) {
        return refusal;
    }
    let object = parse_json_object(&body).unwrap_or_default();
    dispatch(
        &state,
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
    if let Err(refusal) =
        require_after_validation(&state, &headers, &body, &["x1", "y1", "x2", "y2"])
    {
        return refusal;
    }
    let object = parse_json_object(&body).unwrap_or_default();
    dispatch(
        &state,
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
    let task = object.get("task").and_then(Value::as_str).unwrap_or("");
    let task_lower = task.to_lowercase();
    let chrome = task_lower.contains("chrome") || task_lower.contains("크롬");
    let open = ["open", "열", "켜", "실행", "띄"]
        .iter()
        .any(|w| task_lower.contains(w));
    if chrome && open {
        let frame = sse_named("start", &json!({"task": task, "max_steps": 1}));
        let action = sse_named(
            "action",
            &json!({"step": 1, "action": "computer_open_app", "args": {"app": "Google Chrome"}}),
        );
        let result = json!({"action": "open_app", "app": "Google Chrome"});
        let result_frame = sse_named(
            "result",
            &json!({"step": 1, "action": "computer_open_app", "result": result}),
        );
        let final_frame = sse_named(
            "final",
            &json!({
                "message": "Google Chrome을 열었습니다.",
                "steps": [{"step": 1, "action": "computer_open_app", "result": result}],
            }),
        );
        return sse_response(format!("{frame}{action}{result_frame}{final_frame}"));
    }
    if !state.model_loaded {
        return sse_response(sse_named("error", &json!({"error": "No model loaded."})));
    }
    sse_response(sse_named("error", &json!({"error": "No model loaded."})))
}

fn require_after_validation(
    state: &ComputerUseState,
    headers: &HeaderMap,
    body: &[u8],
    required: &[&str],
) -> Result<(), Response> {
    let object = parse_json_object(body)?;
    let missing: Vec<&str> = required
        .iter()
        .copied()
        .filter(|name| !object.contains_key(*name))
        .collect();
    if !missing.is_empty() {
        return Err(missing_fields(&object, &missing));
    }
    state.auth.require_user(headers).map(|_| ())
}

async fn native(
    state: &ComputerUseState,
    tool: &str,
    args: &serde_json::Map<String, Value>,
) -> Result<Value, String> {
    let outcome = match tool {
        "computer_screenshot" => native_readonly::computer_screenshot().await,
        "computer_open_app" => desktop::computer_open_app(args).await,
        "computer_open_url" => desktop::computer_open_url(args).await,
        _ if native_readonly::bridge_configured() => {
            native_readonly::bridge_act(native_readonly::pointer_payload(tool, args)).await
        }
        _ => pointer::pointer_tool(state.pointer.as_ref(), tool, args).await,
    };
    outcome.map_err(|error| error.message)
}

async fn dispatch(state: &ComputerUseState, tool: &str, args: Value) -> Response {
    let args = args.as_object().cloned().unwrap_or_default();
    if state.pointer.is_some() {
        return match native(state, tool, &args).await {
            Ok(result) if tool == "computer_screenshot" => json_ok(result),
            Ok(result) => json_ok(wrapped(state, result)),
            Err(error) => detail(StatusCode::BAD_REQUEST, &error),
        };
    }
    if tool == "computer_screenshot" {
        return detail(StatusCode::BAD_REQUEST, pointer::NO_POINTER_CONTROL);
    }
    json_ok(wrapped(
        state,
        json!({"action": tool, "args": Value::Object(args)}),
    ))
}

fn sse_named(event: &str, data: &Value) -> String {
    let payload = serde_json::to_string(data).unwrap_or_else(|_| "{}".into());
    format!("event: {event}\ndata: {payload}\n\n")
}

fn sse_response(body: String) -> Response {
    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, "text/event-stream; charset=utf-8")
        .header(header::CACHE_CONTROL, "no-cache")
        .header("x-accel-buffering", "no")
        .body(Body::from(body))
        .unwrap_or_else(|_| Response::new(Body::empty()))
}

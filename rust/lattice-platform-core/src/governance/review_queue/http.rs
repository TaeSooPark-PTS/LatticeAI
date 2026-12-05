use axum::http::{HeaderMap, StatusCode};
use axum::response::Response;
use lattice_auth::response::json_response;
use lattice_auth::{Identity, OrderedMap};
pub use lattice_base::runtime::sha256_text;
use lattice_core::messages::{self, LANGUAGE_HEADER};
pub use lattice_platform_state::review_queue::clock::{
    json_hash, naive_now_secs, now_iso, parse_iso, ParsedIso,
};
use serde_json::{json, Value};

use super::{GovernanceState, DEFAULT_WORKSPACE_ID};

#[derive(Debug, Default, serde::Deserialize)]
pub struct ListQuery {
    pub status: Option<String>,
    pub source: Option<String>,
}

pub fn require_user(state: &GovernanceState, headers: &HeaderMap) -> Result<Identity, Response> {
    state.auth.require_user(headers)
}

pub fn require_admin(state: &GovernanceState, headers: &HeaderMap) -> Result<Identity, Response> {
    state.auth.require_admin(headers)
}

pub fn gate_read(headers: &HeaderMap) -> Option<String> {
    requested_workspace(headers).or_else(|| Some(DEFAULT_WORKSPACE_ID.to_string()))
}

pub fn gate_write(headers: &HeaderMap) -> Option<String> {
    gate_read(headers)
}

fn requested_workspace(headers: &HeaderMap) -> Option<String> {
    headers
        .get("x-workspace-id")
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

pub fn language(headers: &HeaderMap) -> &'static str {
    messages::resolve_language(
        headers.get(LANGUAGE_HEADER).and_then(|v| v.to_str().ok()),
        headers
            .get(axum::http::header::ACCEPT_LANGUAGE)
            .and_then(|v| v.to_str().ok()),
    )
}

pub fn localized(headers: &HeaderMap, status: StatusCode, id: &str) -> Response {
    let err = messages::http_error(status.as_u16(), id, language(headers), &[]);
    let (code, body) = err.into_response_parts();
    json_status(StatusCode::from_u16(code).unwrap_or(status), &body)
}

pub fn not_found_localized(headers: &HeaderMap, id: &str) -> Response {
    localized(headers, StatusCode::NOT_FOUND, id)
}

pub fn http_detail(status: StatusCode, detail: &str) -> Response {
    let mut body = OrderedMap::new();
    body.insert("detail", json!(detail));
    json_status(status, &into_value(body))
}

pub fn json_ok(body: &OrderedMap) -> Response {
    json_status(StatusCode::OK, &into_value(body.clone()))
}

pub fn json_status(status: StatusCode, body: &Value) -> Response {
    let text = serde_json::to_string(body).unwrap_or_else(|_| "{\"detail\":\"error\"}".into());
    json_response(status, &text, None)
}

pub fn parse_object(bytes: &[u8]) -> Result<serde_json::Map<String, Value>, Response> {
    if bytes.is_empty() {
        return Ok(serde_json::Map::new());
    }
    match serde_json::from_slice::<Value>(bytes) {
        Ok(Value::Object(map)) => Ok(map),
        Ok(other) => Err(pydantic_model_type(other)),
        Err(error) => Err(pydantic_json_invalid(&error.to_string())),
    }
}

pub fn parse_object_optional(bytes: &[u8]) -> Result<serde_json::Map<String, Value>, Response> {
    if bytes.is_empty() {
        return Ok(serde_json::Map::new());
    }
    parse_object(bytes)
}

pub fn require_field(parsed: &serde_json::Map<String, Value>, name: &str) -> Result<(), Response> {
    if parsed.contains_key(name) {
        Ok(())
    } else {
        Err(pydantic_missing(name, Value::Object(parsed.clone())))
    }
}

pub fn string_field(parsed: &serde_json::Map<String, Value>, name: &str) -> String {
    match parsed.get(name) {
        Some(Value::String(text)) => text.clone(),
        Some(other) => other.as_str().unwrap_or("").to_string(),
        None => String::new(),
    }
}

pub fn string_field_or(
    parsed: &serde_json::Map<String, Value>,
    name: &str,
    default: &str,
) -> String {
    if parsed.contains_key(name) {
        string_field(parsed, name)
    } else {
        default.to_string()
    }
}

fn pydantic_missing(name: &str, input: Value) -> Response {
    let mut entry = OrderedMap::new();
    entry.insert("type", json!("missing"));
    entry.insert("loc", json!(["body", name]));
    entry.insert("msg", json!("Field required"));
    entry.insert("input", input);
    let mut body = OrderedMap::new();
    body.insert("detail", Value::Array(vec![into_value(entry)]));
    json_status(StatusCode::UNPROCESSABLE_ENTITY, &into_value(body))
}

fn pydantic_model_type(input: Value) -> Response {
    let mut entry = OrderedMap::new();
    entry.insert("type", json!("model_attributes_type"));
    entry.insert("loc", json!(["body"]));
    entry.insert(
        "msg",
        json!("Input should be a valid dictionary or object to extract fields from"),
    );
    entry.insert("input", input);
    let mut body = OrderedMap::new();
    body.insert("detail", Value::Array(vec![into_value(entry)]));
    json_status(StatusCode::UNPROCESSABLE_ENTITY, &into_value(body))
}

fn pydantic_json_invalid(error: &str) -> Response {
    let mut ctx = OrderedMap::new();
    ctx.insert("error", json!(error));
    let mut entry = OrderedMap::new();
    entry.insert("type", json!("json_invalid"));
    entry.insert("loc", json!(["body", 0]));
    entry.insert("msg", json!("JSON decode error"));
    entry.insert("input", json!({}));
    entry.insert("ctx", into_value(ctx));
    let mut body = OrderedMap::new();
    body.insert("detail", Value::Array(vec![into_value(entry)]));
    json_status(StatusCode::UNPROCESSABLE_ENTITY, &into_value(body))
}

pub fn into_value(map: OrderedMap) -> Value {
    serde_json::to_value(map).unwrap_or(Value::Null)
}

pub fn detail_to_string(detail: &Value) -> String {
    match detail {
        Value::String(text) => text.clone(),
        other => serde_json::to_string(other).unwrap_or_else(|_| other.to_string()),
    }
}

pub fn map_str<'a>(map: &'a OrderedMap, key: &str) -> &'a str {
    map.get(key).and_then(Value::as_str).unwrap_or("")
}

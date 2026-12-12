use std::sync::Arc;

use axum::routing::{get, post};
use axum::Router;

use crate::cloud::keyref::CloudConfigRequest;
use crate::history;
use crate::history::json_body;
use crate::pipeline;
use crate::state::ChatState;

pub const MOUNTED: &[(&str, &str)] = &[
    ("DELETE", "/api/cloud/config"),
    ("POST", "/api/cloud/config"),
    ("GET", "/api/cloud/status"),
    ("POST", "/chat"),
    ("DELETE", "/history"),
    ("GET", "/history"),
    ("GET", "/history/conversations"),
    ("DELETE", "/history/conversations/*conversation_id"),
    ("GET", "/history/conversations/*conversation_id"),
    ("GET", "/history/search"),
];

pub fn router(state: ChatState) -> Router {
    router_from_arc(Arc::new(state))
}

pub fn router_from_arc(state: Arc<ChatState>) -> Router {
    Router::new()
        .route(
            "/api/cloud/config",
            post(configure_cloud).delete(delete_cloud_config),
        )
        .route("/api/cloud/status", get(cloud_status))
        .route("/chat", post(pipeline::chat))
        .route(
            "/history",
            get(history::fetch_history).delete(history::delete_history),
        )
        .route("/history/conversations", get(history::fetch_conversations))
        .route(
            "/history/conversations/{*conversation_id}",
            get(history::fetch_conversation).delete(history::delete_conversation),
        )
        .route("/history/search", get(history::search))
        .with_state((*state).clone())
}

fn cloud_status_body(state: &ChatState, status: serde_json::Value) -> serde_json::Value {
    let mut body = status;
    let storage = state.cloud_keys.status(&state.config.data_dir);
    if let Some(object) = body.as_object_mut() {
        object.insert(
            "key_storage".into(),
            serde_json::to_value(&storage).unwrap_or(serde_json::Value::Null),
        );
    }
    body
}

async fn status_response(
    state: &ChatState,
    code: axum::http::StatusCode,
) -> axum::response::Response {
    let status = state.cloud_status().await.to_value();
    json_body(code, &cloud_status_body(state, status))
}

async fn cloud_status(
    axum::extract::State(state): axum::extract::State<ChatState>,
    headers: axum::http::HeaderMap,
) -> axum::response::Response {
    if let Err(refusal) = state.auth.require_user(&headers) {
        return refusal;
    }
    status_response(&state, axum::http::StatusCode::OK).await
}

async fn configure_cloud(
    axum::extract::State(state): axum::extract::State<ChatState>,
    headers: axum::http::HeaderMap,
    body: axum::body::Bytes,
) -> axum::response::Response {
    if let Err(refusal) = state.auth.require_user(&headers) {
        return refusal;
    }
    let request: CloudConfigRequest = match serde_json::from_slice(&body) {
        Ok(parsed) => parsed,
        Err(error) => {
            return json_body(
                axum::http::StatusCode::BAD_REQUEST,
                &serde_json::json!({
                    "detail": format!(
                        "invalid cloud config payload ({:?} error at line {}, column {})",
                        error.classify(),
                        error.line(),
                        error.column()
                    )
                }),
            );
        }
    };
    if let Err(detail) = state
        .cloud_keys
        .save(&state.config.data_dir, &request)
        .await
    {
        let storage = state.cloud_keys.status(&state.config.data_dir);
        return json_body(
            axum::http::StatusCode::BAD_REQUEST,
            &serde_json::json!({ "detail": detail, "key_storage": storage }),
        );
    }
    let storage = state.cloud_keys.status(&state.config.data_dir);
    state.audit(
        "cloud_config_updated",
        &serde_json::json!({
            "mode": request.mode,
            "provider": request.provider,
            "model": request.model,
            "has_api_key": request.api_key.as_deref().is_some_and(|v| !v.trim().is_empty()),
            "key_location": storage.location,
            "key_cleanup": storage.cleanup.state,
        }),
    );
    status_response(&state, axum::http::StatusCode::OK).await
}

async fn delete_cloud_config(
    axum::extract::State(state): axum::extract::State<ChatState>,
    headers: axum::http::HeaderMap,
) -> axum::response::Response {
    if let Err(refusal) = state.auth.require_user(&headers) {
        return refusal;
    }
    if let Err(detail) = state.cloud_keys.clear(&state.config.data_dir).await {
        return json_body(
            axum::http::StatusCode::BAD_REQUEST,
            &serde_json::json!({ "detail": detail }),
        );
    }
    let storage = state.cloud_keys.status(&state.config.data_dir);
    state.audit(
        "cloud_config_cleared",
        &serde_json::json!({
            "key_cleanup": storage.cleanup.state,
            "pending": storage.cleanup.pending,
        }),
    );
    status_response(&state, axum::http::StatusCode::OK).await
}

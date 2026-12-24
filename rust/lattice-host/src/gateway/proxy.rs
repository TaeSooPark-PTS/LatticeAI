use std::net::SocketAddr;
use std::sync::Arc;

use axum::body::Body;
use axum::extract::{ConnectInfo, Request, State};
use axum::http::header::{CONTENT_LENGTH, HOST, LOCATION};
use axum::http::{HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};

use crate::supervisor::proxy::*;

use super::GatewayState;

pub fn worker_unavailable(state: &GatewayState, detail: String) -> Response {
    let mut payload = crate::supervisor::proxy::actionable_body(
        "worker_unavailable",
        &lattice_harness_api::ActionableError::new(lattice_harness_api::ActionCode::BackendOffline)
            .with_detail(detail),
    );
    if let Some(map) = payload.as_object_mut() {
        map.insert("worker".into(), serde_json::json!(state.status()));
    }
    (StatusCode::BAD_GATEWAY, axum::Json(payload)).into_response()
}

pub async fn proxy_handler(State(state): State<Arc<GatewayState>>, request: Request) -> Response {
    let origin = state.worker_origin();
    let (parts, body) = request.into_parts();
    let url = match target_url(&origin, &parts.uri) {
        Ok(url) => url,
        Err(detail) => return worker_unavailable(&state, detail),
    };

    let inbound_host = parts.headers.get(HOST).cloned();
    let peer = parts
        .extensions
        .get::<ConnectInfo<SocketAddr>>()
        .map(|ConnectInfo(addr)| *addr);
    let mut headers = forwardable_headers(&parts.headers);
    apply_forwarded(&mut headers, inbound_host.as_ref(), peer);
    let plan = body_plan(&parts.headers);
    let upstream_body = match plan {
        BodyPlan::Empty => {
            headers.remove(CONTENT_LENGTH);
            None
        }
        BodyPlan::Buffer(limit) => match axum::body::to_bytes(body, limit.max(1)).await {
            Ok(bytes) => Some(lattice_egress::Body::from(bytes)),
            Err(err) => {
                return (
                    StatusCode::BAD_REQUEST,
                    axum::Json(serde_json::json!({
                        "error": "invalid_request_body",
                        "detail": err.to_string(),
                    })),
                )
                    .into_response()
            }
        },
        BodyPlan::Stream => {
            headers.remove(CONTENT_LENGTH);
            Some(lattice_egress::Body::wrap_stream(body.into_data_stream()))
        }
    };

    let mut request = state
        .proxy_client()
        .clone()
        .for_origin(&origin)
        .request(parts.method, url)
        .headers(headers);
    if let Some(body) = upstream_body {
        request = request.body(body);
    }

    let response = match request.send().await {
        Ok(response) => response,
        Err(err) => {
            return worker_unavailable(
                &state,
                format!("upstream request to {origin} failed: {err}"),
            )
        }
    };

    let status = StatusCode::from_u16(response.status().as_u16())
        .unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
    let gateway = gateway_origin(inbound_host.as_ref());
    let mut builder = Response::builder().status(status);
    for (name, value) in response.headers().iter() {
        if is_hop_by_hop(name) {
            continue;
        }
        if name == LOCATION {
            if let Some(rewritten) = value
                .to_str()
                .ok()
                .and_then(|raw| rewrite_location(raw, &origin, gateway.as_deref()))
                .and_then(|rewritten| HeaderValue::from_str(&rewritten).ok())
            {
                builder = builder.header(LOCATION, rewritten);
                continue;
            }
        }
        builder = builder.header(name.clone(), value.clone());
    }
    if needs_buffering_hint(response.headers()) {
        builder = builder.header(ACCEL_BUFFERING, HeaderValue::from_static("no"));
    }
    match builder.body(Body::from_stream(response.bytes_stream())) {
        Ok(response) => response,
        Err(err) => worker_unavailable(&state, format!("malformed upstream response: {err}")),
    }
}

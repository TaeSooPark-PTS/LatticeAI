use std::net::Ipv4Addr;

use axum::body::Body;
use axum::extract::{Request, State};
use axum::http::{header, Method, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::{Json, Router};
use futures_util::StreamExt;
use serde_json::json;
use tokio::net::TcpListener;
use tokio::task::JoinHandle;

use crate::supervisor::proxy::{forwardable_headers, rewrite_location, target_url};

use super::usage::rest_when_idle;
use super::{proxy_client, HostProbe, Supervisor, SupervisorError};

pub(super) fn providers_are_native(probe: &dyn HostProbe) -> bool {
    let provider = |name| {
        probe
            .env_var(name)
            .unwrap_or_default()
            .trim()
            .to_ascii_lowercase()
    };
    let embed = provider("LATTICEAI_EMBEDDING_PROVIDER");
    let llm = provider("LATTICEAI_LLM_PROVIDER");
    matches!(
        embed.as_str(),
        "hash" | "ollama" | "openai" | "openai-compatible" | "openai_compatible"
    ) && (lattice_egress::llm_http::Provider::parse(&llm).is_some()
        || matches!(llm.as_str(), "none" | "disabled")
        || (llm.is_empty()
            && probe
                .env_var("LATTICEAI_CLOUD_API_KEY")
                .is_some_and(|key| !key.trim().is_empty())))
}

#[derive(Clone)]
struct LazyWorker {
    supervisor: Supervisor,
    client: lattice_egress::Client,
}

pub(super) async fn serve(supervisor: Supervisor) -> Result<JoinHandle<()>, SupervisorError> {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, supervisor.port()))
        .await
        .map_err(|error| {
            SupervisorError::Spawn(format!("cannot bind lazy worker endpoint: {error}"))
        })?;
    let client = proxy_client().map_err(|error| SupervisorError::Client(error.to_string()))?;
    let mut stop = supervisor.stop_tx.subscribe();
    let resting = rest_when_idle(supervisor.clone());
    let app = Router::new()
        .fallback(forward)
        .with_state(LazyWorker { supervisor, client });
    Ok(tokio::spawn(async move {
        let serving = axum::serve(listener, app).with_graceful_shutdown(async move {
            let _ = stop.wait_for(|stopped| *stopped).await;
        });
        tokio::select! {
            _ = serving => {}
            () = resting => {}
        }
    }))
}

async fn forward(State(state): State<LazyWorker>, request: Request) -> Response {
    let supervisor = &state.supervisor;
    let question =
        request.method() == Method::GET && matches!(request.uri().path(), "/health" | "/models");
    let in_use = supervisor.usage.begin(!question);
    if question && !supervisor.status().healthy {
        match request.uri().path() {
            "/health" => return Json(json!({"status": "ready", "worker": "idle"})).into_response(),
            "/models" => return Json(json!({"loaded": [], "current": null})).into_response(),
            _ => {}
        }
    }
    if let Err(error) = supervisor.ensure_worker().await {
        return (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(crate::supervisor::proxy::actionable_body(
                "worker_unavailable",
                &lattice_harness_api::ActionableError::new(
                    lattice_harness_api::ActionCode::BackendOffline,
                )
                .with_detail(error.to_string()),
            )),
        )
            .into_response();
    }
    let origin = supervisor.shared.origin();
    let (parts, body) = request.into_parts();
    let Ok(url) = target_url(&origin, &parts.uri) else {
        return StatusCode::BAD_REQUEST.into_response();
    };
    let mut headers = forwardable_headers(&parts.headers);
    let has_body = !matches!(parts.method, Method::GET | Method::HEAD)
        || headers.contains_key(header::CONTENT_LENGTH)
        || parts.headers.contains_key(header::TRANSFER_ENCODING);
    let mut request = state.client.request(parts.method, url);
    if has_body {
        headers.remove(header::CONTENT_LENGTH);
        request = request.body(lattice_egress::Body::wrap_stream(body.into_data_stream()));
    }
    let Ok(upstream) = request.headers(headers).send().await else {
        return StatusCode::BAD_GATEWAY.into_response();
    };
    let mut headers = forwardable_headers(upstream.headers());
    if let Some(location) = headers
        .get(header::LOCATION)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| rewrite_location(value, &origin, Some(&supervisor.worker_origin())))
        .and_then(|value| header::HeaderValue::from_str(&value).ok())
    {
        headers.insert(header::LOCATION, location);
    }
    let status = upstream.status();
    let body = upstream.bytes_stream().map(move |part| {
        let _held = &in_use;
        part
    });
    let mut response = Response::new(Body::from_stream(body));
    *response.status_mut() = status;
    *response.headers_mut() = headers;
    response
}

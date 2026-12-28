#![allow(dead_code)]

use std::path::Path;

use axum::body::{to_bytes, Body};
use axum::http::{HeaderMap, Method, Request, StatusCode};
use axum::Router;
use lattice_agent::surface::looproutes::LoopConfig;
use lattice_auth::{stable_user_id, AuthConfig, Users};
use lattice_base::store::RuntimeConfig;
use lattice_host::gateway::onedoor::OneDoorState;
use serde_json::{json, Value};
use tower::ServiceExt;

pub fn product(directory: &Path, emails: &[&str]) -> (OneDoorState, Vec<String>) {
    product_with_worker(directory, emails, "http://127.0.0.1:1")
}

/// The same product, talking to a model worker at `origin`.
pub fn product_with_worker(
    directory: &Path,
    emails: &[&str],
    origin: &str,
) -> (OneDoorState, Vec<String>) {
    let root = directory.join("agent");
    std::fs::create_dir_all(&root).unwrap();
    let config = RuntimeConfig::resolve(directory.to_str(), None, Some(origin), Some(directory));
    let state = OneDoorState::open_with_auth(
        config,
        origin,
        lattice_egress::http_client::HttpClientSpec::new(
            lattice_egress::http_client::HttpPurpose::LocalService,
        )
        .build()
        .expect("client"),
        &root,
        LoopConfig {
            worker_origin: origin.into(),
            runs_dir: directory.join("agent_runs"),
            client: None,
            seam: None,
            proposals: None,
            hooks: None,
            external: None,
            pointer: None,
            formats: None,
            sources: None,
            code: Default::default(),
            completion: None,
            interruptions: Default::default(),
            procedures: None,
            journals: None,
            bench: None,
        },
        AuthConfig {
            require_auth: true,
            data_dir: directory.into(),
            ..AuthConfig::default()
        },
    )
    .unwrap();
    let mut users = Users::new();
    for email in emails {
        let user =
            json!({"email": email, "id": stable_user_id(email), "role": "user", "disabled": false});
        users.insert(*email, user.as_object().unwrap().clone());
    }
    state.auth.users().save(&users).unwrap();
    let tokens = emails
        .iter()
        .map(|email| {
            state
                .auth
                .sessions()
                .create(&stable_user_id(email), Some(email))
        })
        .collect();
    (state, tokens)
}

pub async fn request(
    router: &Router,
    method: Method,
    path: &str,
    token: &str,
    workspace: Option<&str>,
    body: Value,
) -> (StatusCode, HeaderMap, Value) {
    let mut request = Request::builder()
        .method(method)
        .uri(path)
        .header("authorization", format!("Bearer {token}"))
        .header("content-type", "application/json")
        .header("x-lattice-language", "en");
    if let Some(workspace) = workspace {
        request = request.header("x-workspace-id", workspace);
    }
    let response = router
        .clone()
        .oneshot(request.body(Body::from(body.to_string())).unwrap())
        .await
        .unwrap();
    let (parts, body) = response.into_parts();
    let bytes = to_bytes(body, 1 << 20).await.unwrap();
    let value = serde_json::from_slice(&bytes)
        .unwrap_or_else(|_| panic!("non-JSON response: {}", String::from_utf8_lossy(&bytes)));
    (parts.status, parts.headers, value)
}

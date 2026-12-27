#[path = "common/product_controls.rs"]
mod product_controls;

use axum::http::{Method, StatusCode};
use lattice_auth::stable_user_id;
use lattice_graph_store::cloud_budget::{budget_for, record_budget, scope_key};
use lattice_host::gateway::product::product_router;
use lattice_platform::workspace::orgs;
use serde_json::json;

use product_controls::{product, request};

#[tokio::test]
async fn the_meter_and_preview_read_the_chat_budget_for_the_resolved_user_and_workspace() {
    let dir = tempfile::tempdir().unwrap();
    let owner = "budget-owner@lattice.test";
    let other = "budget-other@lattice.test";
    let (state, tokens) = product(dir.path(), &[owner, other]);
    let owner_id = stable_user_id(owner);
    let workspace = orgs::create_organization_workspace(
        &state.workspace_state.store,
        "Budget",
        Some(&owner_id),
        None,
    )
    .unwrap();
    let workspace = workspace["workspace_id"].as_str().unwrap();
    orgs::add_member(
        &state.workspace_state.store,
        workspace,
        &stable_user_id(other),
        "member",
        Some(&owner_id),
    )
    .unwrap();
    let router = product_router(&state);

    let key = scope_key(Some(owner), Some("personal"));
    let limit = budget_for(&key).max_tokens_per_session;
    let expected = record_budget(&key, limit).snapshot();
    for path in ["/api/network-boundary", "/api/network-boundary/ui-state"] {
        let (status, _, data) =
            request(&router, Method::GET, path, &tokens[0], None, json!({})).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(data["token_budget"], expected);
    }
    let (_, _, preview) = request(
        &router,
        Method::POST,
        "/api/network-boundary/preview",
        &tokens[0],
        None,
        json!({"message": "budget"}),
    )
    .await;
    assert_eq!(preview["token_budget"], expected);
    assert!(preview["would_block"]
        .as_str()
        .unwrap()
        .contains("session budget"));

    let too_long = "x".repeat((budget_for(&key).max_tokens_per_turn as usize + 1) * 4);
    let (_, _, preview) = request(
        &router,
        Method::POST,
        "/api/network-boundary/preview",
        &tokens[0],
        Some(workspace),
        json!({"message": too_long}),
    )
    .await;
    assert!(preview["would_block"]
        .as_str()
        .unwrap()
        .contains("per-turn limit"));

    for (token, scope) in [(&tokens[1], "personal"), (&tokens[0], workspace)] {
        let (status, _, data) = request(
            &router,
            Method::GET,
            "/api/network-boundary/ui-state",
            token,
            Some(scope),
            json!({}),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(data["token_budget"]["session_used"], 0);
    }
}

async fn cloud_charge(case: &str) {
    use axum::body::Body;
    use axum::http::Request;
    use axum::response::IntoResponse;
    use axum::routing::post;
    use futures_util::{stream, StreamExt};
    use lattice_chat::cloud::{estimated_prompt_tokens, CloudProvider, OpenAiCompatibleAdapter};
    use lattice_chat::{ChatConfig, ChatState};
    use std::time::Duration;
    use tower::ServiceExt;

    let directory = tempfile::tempdir().unwrap();
    let user = format!("budget-{case}@fixture.local");
    let (state, tokens) = product(directory.path(), &[&user]);
    std::fs::write(
        directory.path().join("network_boundary.json"),
        r#"{"default":"cloud_allowed"}"#,
    )
    .unwrap();
    let failed = case == "rejected";
    let partial = case == "partial";
    let mock = axum::Router::new().route(
        "/chat/completions",
        post(move || async move {
            if failed {
                return StatusCode::INTERNAL_SERVER_ERROR.into_response();
            }
            let delta = "data: {\"choices\":[{\"delta\":{\"content\":\"서울. \"}}]}\n\n";
            let body = if partial {
                let pieces = stream::iter([Ok::<_, std::convert::Infallible>(delta)])
                    .chain(stream::pending());
                Body::from_stream(pieces)
            } else {
                Body::from(format!("{delta}data: [DONE]\n\n"))
            };
            ([("content-type", "text/event-stream")], body).into_response()
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = if case == "invalid" {
        "not-an-endpoint".to_string()
    } else {
        format!("http://{}", listener.local_addr().unwrap())
    };
    let server = tokio::spawn(async move { axum::serve(listener, mock).await.unwrap() });
    let provider = CloudProvider::api_key(
        OpenAiCompatibleAdapter::from_parts("fixture", base, "model").unwrap(),
        "openai_compatible",
    );
    let chat = ChatState::new(
        state.auth.clone(),
        ChatConfig {
            data_dir: directory.path().to_owned(),
            agent_root: directory.path().join("agent"),
            ..Default::default()
        },
    )
    .with_cloud_provider(provider);
    let router = lattice_chat::router(chat);
    let key = scope_key(Some(&user), Some("personal"));
    let before = budget_for(&key).session_used;
    let question = "Which city is the capital of Korea?";
    let input = estimated_prompt_tokens(question, "");
    let expected = before
        + match case {
            "invalid" => 0,
            "rejected" => input,
            _ => input + 3,
        };
    if partial {
        let req = Request::post("/chat")
            .header("authorization", format!("Bearer {}", tokens[0]))
            .header("x-workspace-id", "personal")
            .header("content-type", "application/json")
            .body(Body::from(
                json!({"message":question,"stream":true}).to_string(),
            ))
            .unwrap();
        let mut body = router
            .oneshot(req)
            .await
            .unwrap()
            .into_body()
            .into_data_stream();
        tokio::time::timeout(Duration::from_secs(4), async {
            let mut frames = String::new();
            while let Some(frame) = body.next().await {
                frames.push_str(&String::from_utf8_lossy(&frame.unwrap()));
                if frames.contains("서울") {
                    return;
                }
            }
            panic!("no partial response: {frames}");
        })
        .await
        .unwrap();
        drop(body);
        for _ in 0..100 {
            if budget_for(&key).session_used == expected {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    } else {
        let (status, _, answer) = request(
            &router,
            Method::POST,
            "/chat",
            &tokens[0],
            Some("personal"),
            json!({"message":question,"stream":false}),
        )
        .await;
        let code = if failed || case == "invalid" {
            StatusCode::BAD_GATEWAY
        } else {
            StatusCode::OK
        };
        assert_eq!(status, code, "{answer}");
        if code == StatusCode::OK {
            assert_eq!(answer["token_estimate"], input);
            assert_eq!(answer["token_budget"]["session_used"], expected);
        }
    }
    server.abort();
    assert_eq!(budget_for(&key).session_used, expected, "{case}");
}

#[tokio::test]
async fn cloud_charges_the_reserved_prompt_and_answer() {
    cloud_charge("success").await;
}

#[tokio::test]
async fn cloud_charges_the_prompt_after_http_rejection() {
    cloud_charge("rejected").await;
}

#[tokio::test]
async fn cloud_charges_nothing_before_dispatch() {
    cloud_charge("invalid").await;
}

#[tokio::test]
async fn cloud_charges_the_prompt_and_partial_reply_after_disconnect() {
    cloud_charge("partial").await;
}

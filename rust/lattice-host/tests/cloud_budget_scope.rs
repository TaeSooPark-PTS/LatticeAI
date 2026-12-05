#[path = "common/product_controls.rs"]
mod product_controls;

use axum::http::{Method, StatusCode};
use lattice_auth::stable_user_id;
use lattice_chat::cloud::{budget_for, record_budget, scope_key};
use lattice_host::gateway::product::product_router;
use lattice_platform_core::workspaceos::workspace::orgs;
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

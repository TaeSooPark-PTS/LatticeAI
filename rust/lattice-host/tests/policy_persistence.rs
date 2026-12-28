#[path = "common/product_controls.rs"]
mod product_controls;

use axum::http::{Method, StatusCode};
use lattice_auth::org_policy::{save_org_governance_policy, OrganizationGovernancePolicy};
use lattice_host::gateway::product::product_router;
use serde_json::{json, Value};

use product_controls::{product, request};

async fn reject_failed_save(file: &str, route: &str, body: Value) {
    let dir = tempfile::tempdir().unwrap();
    let (state, tokens) = product(dir.path(), &["owner@policy.test"]);
    let router = product_router(&state);
    let path = dir.path().join(file);
    std::fs::create_dir(&path).unwrap();
    let save = || request(&router, Method::POST, route, &tokens[0], None, body.clone());
    assert_eq!(save().await.0, StatusCode::INTERNAL_SERVER_ERROR);
    std::fs::remove_dir(&path).unwrap();
    for damaged in ["{", "null", r#"{"users":false}"#, r#"{"workspaces":false}"#] {
        std::fs::write(&path, damaged).unwrap();
        assert_eq!(
            save().await.0,
            StatusCode::INTERNAL_SERVER_ERROR,
            "{damaged}"
        );
        assert_eq!(std::fs::read_to_string(&path).unwrap(), damaged);
    }
    std::fs::remove_file(&path).unwrap();
    assert_eq!(save().await.0, StatusCode::OK);
    assert!(path.is_file());
}

#[tokio::test]
async fn network_mode_requires_a_successful_save() {
    reject_failed_save(
        "network_boundary.json",
        "/api/network-boundary",
        json!({"mode":"local_only"}),
    )
    .await;
}

#[tokio::test]
async fn hybrid_policy_requires_a_successful_save() {
    reject_failed_save(
        "hybrid_policy.json",
        "/api/network-boundary/policy",
        json!({"allow_multimodal":true}),
    )
    .await;
}

#[test]
fn governance_requires_a_successful_save() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("org_governance_policies.json");
    let policy = OrganizationGovernancePolicy::default_for("team");
    let save = || save_org_governance_policy(dir.path(), "team", &policy, None);
    std::fs::create_dir(&path).unwrap();
    assert!(save().is_err());
    std::fs::remove_dir(&path).unwrap();
    for damaged in ["{", "null"] {
        std::fs::write(&path, damaged).unwrap();
        assert!(save().is_err());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), damaged);
    }
    std::fs::remove_file(&path).unwrap();
    assert_eq!(save().unwrap().organization_id, "team");
    assert!(path.is_file());
}

async fn reject_broken_setting(file: &str, method: Method, route: &str, body: Value) {
    for damaged in [None, Some("{"), Some("null")] {
        let dir = tempfile::tempdir().unwrap();
        let email = "admin@policy.test";
        let (state, tokens) = product(dir.path(), &[email]);
        let mut users = state.auth.users().load();
        let mut admin = users.get(email).unwrap().clone();
        admin.insert("role".into(), json!("admin"));
        users.insert(email, admin);
        state.auth.users().save(&users).unwrap();
        let router = product_router(&state);
        let path = dir.path().join(file);
        match damaged {
            Some(data) => std::fs::write(&path, data).unwrap(),
            None => std::fs::create_dir(&path).unwrap(),
        }
        let (status, _, reply) = request(
            &router,
            method.clone(),
            route,
            &tokens[0],
            None,
            body.clone(),
        )
        .await;
        assert_eq!(
            status,
            StatusCode::INTERNAL_SERVER_ERROR,
            "{route} {damaged:?} {reply}"
        );
        if method == Method::DELETE {
            assert_ne!(reply["status"], "removed");
        }
        if let Some(data) = damaged {
            assert_eq!(std::fs::read_to_string(&path).unwrap(), data);
        } else {
            assert!(path.is_dir());
        }
    }
}

#[tokio::test]
async fn broken_peer_registry_does_not_report_missing_or_removed() {
    reject_broken_setting(
        "brain_peers.json",
        Method::DELETE,
        "/network/peers/peer-x",
        json!({}),
    )
    .await;
}

#[tokio::test]
async fn broken_permission_store_rejects_changes() {
    reject_broken_setting(
        "permission_mode.json",
        Method::POST,
        "/api/permission-mode",
        json!({"mode":"strict"}),
    )
    .await;
}

#[tokio::test]
async fn broken_feature_store_rejects_changes() {
    reject_broken_setting(
        "feature_toggles.json",
        Method::POST,
        "/api/features/vault_watch",
        json!({"value":true}),
    )
    .await;
}

#[tokio::test]
async fn broken_vpc_store_rejects_changes() {
    reject_broken_setting(
        "vpc_config.json",
        Method::PATCH,
        "/admin/vpc",
        json!({"enabled":true}),
    )
    .await;
}

#[tokio::test]
async fn broken_sso_store_rejects_changes() {
    reject_broken_setting(
        "sso_config.json",
        Method::PATCH,
        "/admin/sso",
        json!({"provider_name":"Demo"}),
    )
    .await;
}

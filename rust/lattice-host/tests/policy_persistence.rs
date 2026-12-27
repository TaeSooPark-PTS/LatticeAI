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

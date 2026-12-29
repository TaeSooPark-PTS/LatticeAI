//! Prompts cached before an access change or a graph restore must not be reachable afterwards.

#[path = "common/product_controls.rs"]
mod controls;

use axum::http::Method;
use axum::Router;
use lattice_base::runtime::epoch::{self, CacheEpoch};
use lattice_host::gateway::product;
use serde_json::{json, Value};

const OWNER: &str = "owner@example.com";

async fn post(router: &Router, path: &str, token: &str, body: Value) -> Value {
    let (status, _, value) = controls::request(router, Method::POST, path, token, None, body).await;
    assert!(status.is_success(), "{path}: {status} {value}");
    value
}

#[tokio::test]
async fn access_changes_and_restores_start_a_new_cache_epoch() {
    let home = tempfile::tempdir().expect("home");
    let (state, tokens) = controls::product(home.path(), &[OWNER]);
    let mut users = state.auth.users().load();
    let mut owner = users.get(OWNER).expect("owner").clone();
    let before = epoch::policy();
    owner.insert("role".into(), json!("admin"));
    users.insert(OWNER, owner);
    state.auth.users().save(&users).unwrap();
    assert_ne!(epoch::policy(), before);
    let router = product::product_router(&state);
    let token = tokens[0].as_str();

    let opened = epoch::current();
    assert_ne!(opened.lineage, CacheEpoch::default().lineage);
    let org = post(&router, "/workspace/orgs", token, json!({"name": "Team"})).await;
    let id = org["workspace"]["workspace_id"]
        .as_str()
        .expect("workspace id");
    let created = epoch::current();
    let member = json!({"user_id": "user:2", "role": "viewer"});
    let members = format!("/workspace/orgs/{id}/members");
    post(&router, &members, token, member).await;
    let joined = epoch::current();
    assert_ne!(joined.policy, created.policy);
    assert_eq!(joined.lineage, opened.lineage);

    let backup = post(&router, "/api/knowledge-graph/backup", token, json!({})).await;
    let path = backup["path"].as_str().expect("backup path");
    let restore = "/api/knowledge-graph/restore";
    post(
        &router,
        restore,
        token,
        json!({"path": path, "dry_run": true}),
    )
    .await;
    assert_eq!(epoch::current(), joined);
    post(
        &router,
        restore,
        token,
        json!({"path": path, "confirm": true}),
    )
    .await;
    assert_ne!(epoch::current().lineage, joined.lineage);
}

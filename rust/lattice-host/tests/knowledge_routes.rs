#[path = "common/product_controls.rs"]
mod product_controls;

use axum::http::{Method, StatusCode};
use lattice_base::store::tables::state_files;
use lattice_host::gateway::product::product_router;
use product_controls::{product, request};
use serde_json::json;

#[tokio::test]
async fn hardening_reads_the_mounted_identity_and_local_backups() {
    let directory = tempfile::tempdir().unwrap();
    let email = "admin@lattice.test";
    let (state, tokens) = product(directory.path(), &[email, "member@lattice.test"]);
    let mut users = state.auth.users().load();
    let mut admin = users.get(email).unwrap().clone();
    admin.insert("role".into(), json!("admin"));
    users.insert(email, admin);
    state.auth.users().save(&users).unwrap();
    let router = product_router(&state);
    let exports = directory.path().join(state_files::WORKSPACE_EXPORTS);
    std::fs::create_dir_all(&exports).unwrap();
    std::fs::write(exports.join("example.latticebrain"), b"backup").unwrap();

    let get = |path, token| request(&router, Method::GET, path, token, None, json!({}));
    let (status, _, identity) = get("/network/identity", &tokens[1]).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(identity["algorithm"], "ed25519");

    let path = "/admin/product-hardening";
    assert_eq!(get(path, &tokens[1]).await.0, StatusCode::FORBIDDEN);
    let (status, _, report) = get(path, &tokens[0]).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(report["device_identity"], identity);
    assert_eq!(report["storage"]["active"]["engine"], "sqlite");
    assert_eq!(report["backup"]["count"], 1);
    assert_eq!(report["backup"]["latest_bytes"], 6);
    assert_eq!(report["backup"], report["storage"]["backup_health"]);
}

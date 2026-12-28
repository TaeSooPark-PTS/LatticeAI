//! A change of access runs only once its audit event is in the hash chain.

#[path = "common/product_controls.rs"]
mod controls;

use axum::http::{Method, StatusCode};
use lattice_auth::audit::record_in_chain;
use lattice_auth::audit_sqlite::{query_recent_events, sqlite_path, verify_audit_chain};
use lattice_auth::{AuditReceipt, AuditRisk};
use lattice_host::gateway::product::product_router;
use rusqlite::Connection;
use serde_json::{json, Map, Value};

const ADMIN: &str = "admin@example.com";
const TARGET: &str = "leaver@example.com";

#[tokio::test]
async fn a_full_audit_queue_refuses_the_change_until_it_can_be_recorded() {
    let home = tempfile::tempdir().expect("home");
    let (state, tokens) = controls::product(home.path(), &[ADMIN, TARGET]);
    let mut users = state.auth.users().load();
    let mut admin = users.get(ADMIN).expect("admin").clone();
    admin.insert("role".into(), json!("admin"));
    users.insert(ADMIN, admin);
    state.auth.users().save(&users).unwrap();
    let router = product_router(&state);
    let path = format!("/admin/users/{TARGET}");
    record_in_chain(home.path(), "login", Map::new(), AuditRisk::High).expect("chain");

    let blocker = Connection::open(sqlite_path(home.path())).expect("second connection");
    blocker.execute_batch("BEGIN IMMEDIATE").expect("lock");
    while record_in_chain(home.path(), "login", Map::new(), AuditRisk::Low).expect("low risk")
        != AuditReceipt::Dropped
    {}
    let (status, _, body) = controls::request(
        &router,
        Method::DELETE,
        &path,
        &tokens[0],
        None,
        Value::Null,
    )
    .await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{body}");
    assert!(state.auth.users().load().get(TARGET).is_some());
    blocker.execute_batch("COMMIT").expect("unlock");

    query_recent_events(home.path(), 1, None).expect("drained");
    let (status, _, body) = controls::request(
        &router,
        Method::DELETE,
        &path,
        &tokens[0],
        None,
        Value::Null,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(state.auth.users().load().get(TARGET).is_none());

    let events = query_recent_events(home.path(), 5000, None).expect("events");
    let deletions: Vec<_> = events
        .iter()
        .filter(|event| event["event_type"] == "user_delete")
        .map(|event| event["outcome"].as_str())
        .collect();
    assert_eq!(deletions, [Some("started"), None]);
    assert!(events
        .iter()
        .any(|event| event["event_type"] == "audit_events_dropped"));
    assert!(verify_audit_chain(home.path()).expect("chain").is_intact());

    let (_, _, report) = controls::request(
        &router,
        Method::GET,
        "/admin/audit",
        &tokens[0],
        None,
        Value::Null,
    )
    .await;
    assert_eq!(report["chain"]["status"], "intact");
    let editor = Connection::open(sqlite_path(home.path())).expect("editor");
    editor
        .execute_batch("DROP TRIGGER IF EXISTS audit_events_no_update; UPDATE audit_events SET detail_json='{}' WHERE rowid=2")
        .expect("an edit that goes around the triggers");
    let (_, _, report) = controls::request(
        &router,
        Method::GET,
        "/admin/audit",
        &tokens[0],
        None,
        Value::Null,
    )
    .await;
    assert_eq!(report["chain"]["status"], "broken");
}

use std::path::Path;
use std::sync::Arc;

use lattice_auth::audit_sqlite::{
    query_recent_events, record_event, sqlite_path, store_for, verify_audit_chain, AuditStore,
};
use lattice_auth::{AuditReceipt, AuditRisk, AuditSinkError, QueuedAuditSink};
use rusqlite::Connection;
use serde_json::{json, Map, Value};

fn event(id: &str, action: &str) -> Map<String, Value> {
    let mut map = Map::new();
    map.insert("event_id".into(), json!(id));
    map.insert("event_type".into(), json!(action));
    map.insert("timestamp".into(), json!("2026-12-01T00:00:00+00:00"));
    map
}

fn seeded(dir: &Path) -> Connection {
    for id in ["a", "b", "c"] {
        record_event(dir, &event(id, "login")).unwrap();
    }
    assert!(verify_audit_chain(dir).unwrap().is_intact());
    Connection::open(sqlite_path(dir)).unwrap()
}

#[test]
fn stored_events_cannot_be_changed_deleted_or_replaced() {
    let dir = tempfile::tempdir().unwrap();
    let raw = seeded(dir.path());
    for sql in [
        "UPDATE audit_events SET outcome='x'",
        "DELETE FROM audit_events WHERE event_id='b'",
        "INSERT OR REPLACE INTO audit_events SELECT * FROM audit_events WHERE event_id='b'",
        "INSERT OR REPLACE INTO audit_events(rowid,event_id,workspace_id,actor_id,action,target,outcome,detail_json,created_at) VALUES(2,'z','','','','','','','')",
    ] {
        let error = raw.execute(sql, []).expect_err(sql).to_string();
        assert!(error.contains("append-only"), "{sql}: {error}");
    }
    assert!(record_event(dir.path(), &event("b", "login")).is_err());
    let report = verify_audit_chain(dir.path()).unwrap();
    assert!(report.is_intact());
    assert_eq!(report.events, 3);
}

#[test]
fn tampering_that_bypasses_the_triggers_is_detected() {
    for (sql, position) in [
        ("UPDATE audit_events SET outcome='x' WHERE event_id='b'", 2),
        ("DELETE FROM audit_events WHERE event_id='b'", 2),
        ("DELETE FROM audit_events WHERE event_id='c'", 2),
        ("DELETE FROM audit_events", 0),
        ("INSERT INTO audit_events(event_id,workspace_id,actor_id,action,target,outcome,detail_json,created_at) VALUES('z','','','','','','','')", 4),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let raw = seeded(dir.path());
        raw.execute_batch(
            "DROP TRIGGER audit_events_no_update; DROP TRIGGER audit_events_no_delete;",
        )
        .unwrap();
        raw.execute(sql, []).unwrap();
        let broken = verify_audit_chain(dir.path()).unwrap().broken_at.expect(sql);
        assert_eq!(broken.position, position, "{sql}: {broken:?}");
    }
}

#[test]
fn an_unchained_store_is_migrated_with_its_events() {
    let dir = tempfile::tempdir().unwrap();
    let mut raw = Connection::open(sqlite_path(dir.path())).unwrap();
    let tx = raw.transaction().unwrap();
    lattice_base::store::schema_v15::apply_v15_migrations(&tx).unwrap();
    tx.execute_batch(
        "INSERT INTO audit_events VALUES('e1','w','u','login','','ok','{\"event_id\":\"e1\"}','1');
         INSERT INTO audit_events VALUES('e2','w','u','login','','ok','{\"event_id\":\"e2\"}','2');",
    )
    .unwrap();
    tx.commit().unwrap();
    record_event(dir.path(), &event("e3", "login")).unwrap();
    let report = verify_audit_chain(dir.path()).unwrap();
    assert!(report.is_intact(), "{report:?}");
    assert_eq!(report.events, 3);
    assert_eq!(query_recent_events(dir.path(), 9, None).unwrap().len(), 3);
    drop(AuditStore::open(dir.path()).unwrap());
    assert_eq!(verify_audit_chain(dir.path()).unwrap(), report);
}

#[test]
fn separate_writers_share_one_chain() {
    let dir = tempfile::tempdir().unwrap();
    let handles: Vec<_> = (0..4)
        .map(|writer| {
            let store = AuditStore::open(dir.path()).unwrap();
            std::thread::spawn(move || {
                for index in 0..20 {
                    store
                        .record(&event(&format!("{writer}-{index}"), "login"))
                        .unwrap();
                }
            })
        })
        .collect();
    for handle in handles {
        handle.join().unwrap();
    }
    let report = verify_audit_chain(dir.path()).unwrap();
    assert!(report.is_intact(), "{report:?}");
    assert_eq!(report.events, 80);
}

#[test]
fn a_full_queue_refuses_high_risk_events_and_counts_low_risk_ones() {
    let dir = tempfile::tempdir().unwrap();
    let store = store_for(dir.path()).unwrap();
    let blocker = Connection::open(sqlite_path(dir.path())).unwrap();
    let sink = QueuedAuditSink::with_store(Arc::clone(&store), 1).unwrap();
    blocker.execute_batch("BEGIN IMMEDIATE").unwrap();
    let mut low = 0u64;
    let mut dropped = 0u64;
    while dropped < 3 {
        match sink
            .try_record(event(&format!("low-{low}"), "file_read"))
            .unwrap()
        {
            AuditReceipt::Dropped => dropped += 1,
            receipt => assert_eq!(receipt, AuditReceipt::Queued),
        }
        low += 1;
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert_eq!(sink.unrecorded_drops(), dropped);
    assert_eq!(
        sink.try_record(event("high", "policy_change")),
        Err(AuditSinkError::AuditSinkFull { capacity: 1 })
    );
    blocker.execute_batch("COMMIT").unwrap();
    sink.close();
    assert_eq!(sink.write_failures(), 0);
    let stored = query_recent_events(dir.path(), 100, None).unwrap();
    let counted: u64 = stored
        .iter()
        .filter(|event| event["event_type"] == "audit_events_dropped")
        .filter_map(|event| event["dropped"].as_u64())
        .sum();
    assert_eq!(counted, dropped);
    assert!(!stored.iter().any(|event| event["event_id"] == "high"));
    assert!(verify_audit_chain(dir.path()).unwrap().is_intact());
    assert_eq!(
        sink.try_record(event("late", "execute")),
        Err(AuditSinkError::Closed)
    );
}

#[test]
fn a_high_risk_event_is_acknowledged_only_once_stored() {
    let dir = tempfile::tempdir().unwrap();
    let sink = QueuedAuditSink::open(dir.path(), 8).unwrap();
    assert_eq!(
        sink.try_record(event("x", "execute")),
        Ok(AuditReceipt::Stored)
    );
    assert_eq!(query_recent_events(dir.path(), 9, None).unwrap().len(), 1);
    assert!(matches!(
        sink.try_record(event("x", "execute")),
        Err(AuditSinkError::Store(_))
    ));
}

#[test]
fn unknown_actions_and_control_changes_are_high_risk() {
    assert_eq!(AuditRisk::of_action("ipc_call"), AuditRisk::Low);
    assert_eq!(AuditRisk::of_action("something_new"), AuditRisk::High);
    let mut tiered = event("t", "tool_run");
    tiered.insert("action_tier".into(), json!("A1"));
    assert_eq!(AuditRisk::of_event(&tiered), AuditRisk::Low);
    tiered.insert("event_type".into(), json!("policy_change"));
    assert_eq!(AuditRisk::of_event(&tiered), AuditRisk::High);
    let mut disguised = event("d", "login");
    disguised.insert("action_tier".into(), json!("A4"));
    assert_eq!(AuditRisk::of_event(&disguised), AuditRisk::High);
}

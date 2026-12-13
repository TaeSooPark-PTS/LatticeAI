use std::path::PathBuf;

use lattice_audit::audit::{
    audit_log_path, load_audit_log, try_append_audit_event, try_prune_audit_events_before,
};
use lattice_audit::audit_sqlite::query_recent_events;
use serde_json::{json, Map, Value};

fn payload(index: usize) -> Map<String, Value> {
    let mut map = Map::new();
    map.insert("command".into(), json!(format!("c{index}")));
    map
}

#[test]
fn concurrent_appends_keep_every_event_in_both_stores() {
    let dir = tempfile::tempdir().unwrap();
    let path: PathBuf = audit_log_path(dir.path());
    let handles: Vec<_> = (0..8)
        .map(|thread| {
            let path = path.clone();
            std::thread::spawn(move || {
                (0..20)
                    .map(|index| {
                        try_append_audit_event(&path, "tool_run", payload(thread * 100 + index))
                            .unwrap()
                    })
                    .collect::<Vec<String>>()
            })
        })
        .collect();
    let mut ids: Vec<String> = handles
        .into_iter()
        .flat_map(|handle| handle.join().unwrap())
        .collect();
    ids.sort();
    ids.dedup();
    assert_eq!(
        ids.len(),
        160,
        "identical-second events still get distinct ids"
    );
    assert_eq!(load_audit_log(&path).len(), 160);
    assert_eq!(
        query_recent_events(dir.path(), 1000, None).unwrap().len(),
        160
    );
}

#[test]
fn identical_events_in_the_same_second_are_both_kept() {
    let dir = tempfile::tempdir().unwrap();
    let path = audit_log_path(dir.path());
    let first = try_append_audit_event(&path, "login", payload(1)).unwrap();
    let second = try_append_audit_event(&path, "login", payload(1)).unwrap();
    assert_ne!(first, second);
    assert_eq!(query_recent_events(dir.path(), 10, None).unwrap().len(), 2);
}

#[test]
fn a_failed_write_is_reported_not_swallowed() {
    let dir = tempfile::tempdir().unwrap();
    let blocker = dir.path().join("not-a-dir");
    std::fs::write(&blocker, "x").unwrap();
    let path = blocker.join("audit_log.json");
    let error = try_append_audit_event(&path, "login", payload(1)).unwrap_err();
    assert!(error.contains("audit"), "{error}");
}

#[test]
fn prune_keeps_recent_events_under_the_writer_lock() {
    let dir = tempfile::tempdir().unwrap();
    let path = audit_log_path(dir.path());
    try_append_audit_event(&path, "old", payload(1)).unwrap();
    let (kept, pruned) = try_prune_audit_events_before(&path, "9999-01-01T00:00:00+00:00").unwrap();
    assert_eq!((kept, pruned), (0, 1));
    try_append_audit_event(&path, "new", payload(2)).unwrap();
    let (kept, pruned) = try_prune_audit_events_before(&path, "1970-01-01T00:00:00+00:00").unwrap();
    assert_eq!((kept, pruned), (1, 0));
}

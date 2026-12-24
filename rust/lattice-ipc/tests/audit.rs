use lattice_harness_api::security::{AuditEvent, AuditSink, ProcessRole};
use lattice_ipc::audit::AUDIT_FILE;
use lattice_ipc::JsonlAuditSink;
use serde_json::{json, Value};

fn event(index: u64) -> AuditEvent {
    AuditEvent {
        at_ms: index,
        actor: ProcessRole::Orchestrator,
        run_id: None,
        action: "ipc_call".into(),
        decision: "allow".into(),
        detail: json!({"index": index}),
    }
}

#[test]
fn events_are_appended_as_jsonl_across_reopens() {
    let dir = tempfile::tempdir().expect("tempdir");
    let audit_dir = dir.path().join("audit");
    let sink = JsonlAuditSink::open(&audit_dir).expect("open");
    for index in 0..10 {
        sink.record(event(index));
    }
    sink.flush().expect("flush");
    sink.close();
    sink.record(event(99));
    assert_eq!(sink.dropped(), 1);
    drop(sink);

    let reopened = JsonlAuditSink::open(&audit_dir).expect("reopen");
    reopened.record(event(10));
    reopened.flush().expect("flush");
    drop(reopened);

    let path = audit_dir.join(AUDIT_FILE);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&path).expect("file").permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
    }
    let lines: Vec<Value> = std::fs::read_to_string(&path)
        .expect("read")
        .lines()
        .map(|line| serde_json::from_str(line).expect("json line"))
        .collect();
    assert_eq!(lines.len(), 11);
    for (index, line) in lines.iter().enumerate() {
        assert_eq!(line["detail"]["index"], json!(index));
    }
}

#[test]
fn record_never_blocks_when_the_queue_is_full() {
    let dir = tempfile::tempdir().expect("tempdir");
    let sink = JsonlAuditSink::with_capacity(dir.path(), 1).expect("open");
    let started = std::time::Instant::now();
    for index in 0..5_000 {
        sink.record(event(index));
    }
    assert!(started.elapsed() < std::time::Duration::from_secs(5));
    sink.flush().expect("flush");
    let written = std::fs::read_to_string(sink.path())
        .expect("read")
        .lines()
        .count() as u64;
    assert_eq!(written + sink.dropped(), 5_000);
    assert_eq!(sink.write_failures(), 0);
}

#[test]
fn an_action_is_acknowledged_only_with_its_line_in_the_file() {
    let dir = tempfile::tempdir().expect("tempdir");
    let sink = std::sync::Arc::new(JsonlAuditSink::with_capacity(dir.path(), 1).expect("open"));
    let noise = std::sync::Arc::clone(&sink);
    let writer = std::thread::spawn(move || {
        for index in 0..5_000 {
            noise.record(event(index));
        }
    });
    let mut stored = Vec::new();
    for index in 10_000..10_200 {
        if sink.record_before_action(event(index)).is_ok() {
            let written = std::fs::read_to_string(sink.path()).expect("read");
            assert!(written.contains(&format!("\"index\":{index}")));
            stored.push(index);
        }
    }
    writer.join().expect("writer");
    sink.close();
    assert!(sink.record_before_action(event(1)).is_err());
    let acknowledged = std::fs::read_to_string(sink.path())
        .expect("read")
        .lines()
        .map(|line| serde_json::from_str::<Value>(line).expect("json line"))
        .filter_map(|line| line["detail"]["index"].as_u64())
        .filter(|index| *index >= 10_000)
        .collect::<Vec<_>>();
    assert_eq!(acknowledged, stored);
}

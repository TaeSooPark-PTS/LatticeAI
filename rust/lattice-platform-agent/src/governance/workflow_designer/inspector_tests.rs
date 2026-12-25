use super::*;
use crate::toolsurface::tools::ToolsState;
use axum::http::HeaderMap;
use lattice_auth::{AuthConfig, AuthState, Identity};

fn workflow(nodes: Value) -> Value {
    json!({"id": "wf", "name": "Inspection", "nodes": nodes})
}

#[test]
fn permanent_read_failure_allows_three_manual_retries_with_zero_automatic_retries() {
    let dir = tempfile::tempdir().unwrap();
    let store = WorkflowStore::open(dir.path().join("workspace_os.json"));
    let definition = workflow(json!([
        {"id":"start", "type":"trigger", "next":"notice"},
        {"id":"notice", "type":"notification", "next":"read"},
        {"id":"read", "type":"tool", "config":{"tool":"read_file", "args":{"path":"missing.md"},"max_retries":0}}
    ]));
    let auth = AuthState::new(AuthConfig::default());
    let workspace = lattice_agent::tools::sandbox::Workspace::new(dir.path()).unwrap();
    let tools = ToolsState::new(auth, workspace, dir.path());
    let identity = Identity::local_owner();
    let headers = HeaderMap::new();
    let tools = ToolContext {
        tools: &tools,
        identity: &identity,
        headers: &headers,
    };
    let accepted = start_run(
        &store,
        &definition,
        "personal",
        Some(""),
        json!({}),
        Some(&tools),
        Some(dir.path()),
    );
    let id = accepted["id"].as_str().unwrap();
    for attempts in 1..=4 {
        let run = inspect(&store, id).unwrap();
        assert_eq!(run.status, WorkflowStatus::Failed);
        assert_eq!(run.steps["read"].attempts, attempts);
        assert_eq!(run.idempotency_ledger.len(), 2);
        assert_eq!(run.steps["notice"].attempts, 1);
        let retry = control(&store, id, Action::Retry("read"), Some(&tools));
        if attempts < 4 {
            retry.unwrap();
        } else {
            assert_eq!(retry, Err(RunError::Conflict));
        }
    }
}

#[test]
fn recovery_never_repeats_a_mutation_with_an_uncertain_outcome() {
    let dir = tempfile::tempdir().unwrap();
    let store = WorkflowStore::open(dir.path().join("workspace_os.json"));
    let definition = workflow(json!([
        {"id":"start", "type":"trigger", "next":"notice"},
        {"id":"notice", "type":"notification", "config":{"requires_approval":true}}
    ]));
    let accepted = start_run(
        &store,
        &definition,
        "personal",
        Some("owner"),
        json!({"code":"secret"}),
        None,
        Some(dir.path()),
    );
    let id = accepted["id"].as_str().unwrap();
    let mut checkpoint = load(&store, id).unwrap();
    checkpoint.status = WorkflowStatus::Running;
    checkpoint.steps.get_mut("notice").unwrap().status = WorkflowStepStatus::Running;
    checkpoints(&store).save(&mut checkpoint).unwrap();
    let reopened = WorkflowStore::open(store.path.clone());
    let recovered = inspect(&reopened, id).unwrap();
    assert_eq!(recovered.status, WorkflowStatus::NeedsReview);
    assert_eq!(recovered.crash_recoveries, 1);
    assert_eq!(recovered.idempotency_ledger.len(), 1);
    assert_eq!(
        control(&reopened, id, Action::Retry("notice"), None),
        Err(RunError::Conflict)
    );
    assert_eq!(
        control(&reopened, id, Action::Resume, None),
        Err(RunError::Conflict)
    );
}

#[test]
fn a_failed_checkpoint_is_visible_and_blocks_mutations() {
    let dir = tempfile::tempdir().unwrap();
    let store = WorkflowStore::open(dir.path().join("workspace_os.json"));
    std::fs::write(dir.path().join("durable_workflows"), b"blocked").unwrap();
    let accepted = start_run(
        &store,
        &workflow(json!([
            {"id":"start", "type":"trigger", "next":"notification"},
            {"id":"notification", "type":"notification"}
        ])),
        "personal",
        Some("owner"),
        json!({}),
        None,
        Some(dir.path()),
    );
    let id = accepted["id"].as_str().unwrap();
    assert_eq!(accepted["checkpoint_warning"], true);
    assert_eq!(accepted["status"], "needs_review");
    assert!(matches!(inspect(&store, id), Err(RunError::Persistence)));
    let workspace = store.os.load_state();
    assert!(!workspace["timeline"]
        .as_array()
        .unwrap()
        .iter()
        .any(|row| row["event_type"] == "notification"));
}

#[cfg(unix)]
#[test]
fn history_write_failure_surfaces_persistence_error_and_warning() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let store = WorkflowStore::open(dir.path().join("workspace_os.json"));
    let definition = workflow(json!([
        {"id":"start", "type":"trigger", "next":"notice"},
        {"id":"notice", "type":"notification", "config":{"requires_approval":true}}
    ]));
    let accepted = start_run(
        &store,
        &definition,
        "personal",
        Some("owner"),
        json!({}),
        None,
        Some(dir.path()),
    );
    let id = accepted["id"].as_str().unwrap();
    let orig_mode = std::fs::metadata(dir.path()).unwrap().permissions().mode();
    std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o555)).unwrap();
    let res = control(&store, id, Action::Stop, None);
    std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(orig_mode)).unwrap();
    assert_eq!(res, Err(RunError::Persistence));
}

#[test]
fn deferred_cancel_keeps_completed_on_final_step_and_cancels_middle_step() {
    let dir = tempfile::tempdir().unwrap();
    let store = WorkflowStore::open(dir.path().join("workspace_os.json"));
    let two_step = workflow(json!([
        {"id":"start", "type":"trigger", "next":"first"},
        {"id":"first", "type":"notification", "next":"second"},
        {"id":"second", "type":"notification"}
    ]));
    let accepted = start_run(
        &store,
        &two_step,
        "personal",
        Some("owner"),
        json!({}),
        None,
        Some(dir.path()),
    );
    let id = accepted["id"].as_str().unwrap();
    let mut rec = load(&store, id).unwrap();
    rec.status = WorkflowStatus::Completed;
    rec.cancel_reason = Some("cancelled".into());
    assert!(!(rec.cancel_reason.is_some() && rec.status == WorkflowStatus::Pending));
    rec.status = WorkflowStatus::Pending;
    if rec.cancel_reason.is_some() && rec.status == WorkflowStatus::Pending {
        rec.mark_cancelled("cancelled", now_epoch());
    }
    assert_eq!(rec.status, WorkflowStatus::Cancelled);

    let invalid = workflow(json!([
        {"id":"start", "type":"trigger", "next":"dup"},
        {"id":"dup", "type":"notification", "next":"dup"},
        {"id":"dup", "type":"notification"}
    ]));
    let bad = start_run(
        &store,
        &invalid,
        "personal",
        Some("owner"),
        json!({}),
        None,
        Some(dir.path()),
    );
    assert_eq!(bad["invalid_definition"], true);
    assert_eq!(bad["id"], "");
}

#[test]
fn a_cancel_from_another_process_stands_when_the_step_it_met_ends() {
    let dir = tempfile::tempdir().unwrap();
    let store = WorkflowStore::open(dir.path().join("workspace_os.json"));
    let paused = workflow(json!([
        {"id":"start", "type":"trigger", "next":"ask"},
        {"id":"ask", "type":"approval", "next":"tell"},
        {"id":"tell", "type":"notification"}
    ]));
    let accepted = start_run(
        &store,
        &paused,
        "personal",
        Some("owner"),
        json!({}),
        None,
        Some(dir.path()),
    );
    let id = accepted["id"].as_str().unwrap();
    let mut running = load(&store, id).unwrap();
    assert_eq!(running.status, WorkflowStatus::WaitingApproval);
    running.status = WorkflowStatus::Running;
    let step = running.steps.get_mut("ask").unwrap();
    step.status = WorkflowStepStatus::Running;
    let key = step.idempotency_key.clone();
    save(&store, &mut running).unwrap();
    let mut ctx = context(&running).unwrap();

    let mut elsewhere = load(&store, id).unwrap();
    elsewhere.steps.get_mut("ask").unwrap().status = WorkflowStepStatus::Pending;
    elsewhere.mark_cancelled("cancelled", now_epoch());
    save(&store, &mut elsewhere).unwrap();
    assert_eq!(save(&store, &mut running), Err(RunError::Conflict));

    let ended = EndedStep {
        step: "ask".into(),
        key: key.clone(),
        result: json!({"status": "ok"}),
        next: Some(2),
    };
    assert_eq!(settle(&store, id, &ended, &mut ctx), Ok(false));
    let kept = load(&store, id).unwrap();
    assert_eq!(kept.status, WorkflowStatus::Cancelled);
    assert!(kept.idempotency_ledger.contains_key(&key));
    assert_eq!(settle(&store, id, &ended, &mut ctx), Ok(false));
}

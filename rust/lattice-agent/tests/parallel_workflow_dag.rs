use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

use lattice_agent::kernel::workflow::{
    CancellationToken, DurableWorkflowStore, StepExecOutput, WorkflowAdvanceOutcome,
    WorkflowRunRecord, WorkflowSpec, WorkflowStatus, WorkflowStepSpec, WorkflowStepStatus,
};
use serde_json::json;

fn step(id: &str, deps: &[&str], mutating: bool, requires_approval: bool) -> WorkflowStepSpec {
    WorkflowStepSpec {
        step_id: id.into(),
        title: id.into(),
        action: if mutating {
            "write_file".into()
        } else {
            "read_file".into()
        },
        args: json!({"path": format!("{id}.txt")}),
        depends_on: deps.iter().map(|d| (*d).to_string()).collect(),
        mutating,
        requires_approval,
        max_retries: 0,
        rollback_path: None,
        consulted_node_ids: Vec::new(),
    }
}

#[tokio::test]
async fn parallel_waves_sqlite_recovery_approval_and_rollback_hold() {
    let dir = tempfile::tempdir().unwrap();
    let store = DurableWorkflowStore::new(dir.path());
    let spec = WorkflowSpec {
        workflow_id: "wf-parallel-1".into(),
        goal: "Parallel read fanout".into(),
        user_email: Some("owner@lattice.test".into()),
        workspace_id: Some("ws-team".into()),
        rollback_on_failure: false,
        steps: vec![
            step("r1", &[], false, false),
            step("r2", &[], false, false),
            step("r3", &[], false, false),
            step("r4", &[], false, false),
            step("gate", &["r1", "r2", "r3", "r4"], true, true),
        ],
    };
    let mut record = WorkflowRunRecord::from_spec(spec, 100.0).unwrap();
    let rollback_target = dir.path().join("mutable.txt");
    std::fs::write(&rollback_target, "before").unwrap();
    record.steps.get_mut("gate").unwrap().spec.rollback_path = Some(rollback_target.clone());
    store.create_checkpoint(&mut record).unwrap();

    let count = Arc::new(AtomicUsize::new(0));
    let barrier = Arc::new(tokio::sync::Barrier::new(4));
    let outcome = tokio::time::timeout(
        Duration::from_secs(8),
        store.run_until_yield_parallel("wf-parallel-1", 101.0, {
            let count = count.clone();
            move |spec| {
                let count = count.clone();
                let barrier = barrier.clone();
                async move {
                    count.fetch_add(1, Ordering::SeqCst);
                    barrier.wait().await;
                    Ok(StepExecOutput {
                        value: json!({"step": spec.step_id}),
                        generated_artifacts: Vec::new(),
                    })
                }
            }
        }),
    )
    .await
    .expect("all four readers must be concurrently in flight")
    .unwrap();

    assert_eq!(count.load(Ordering::SeqCst), 4);
    let token = match outcome {
        WorkflowAdvanceOutcome::PausedForApproval {
            step_id,
            approval_token,
            ..
        } => {
            assert_eq!(step_id, "gate");
            approval_token
        }
        other => panic!("unexpected outcome: {other:?}"),
    };

    let reloaded = DurableWorkflowStore::new(dir.path());
    let mut rx = reloaded.subscribe();
    let summaries = reloaded.list_runs(Some("ws-team")).unwrap();
    assert_eq!(summaries.len(), 1);
    assert_eq!(summaries[0].status, "waiting_approval");

    let mut paused = reloaded.load("wf-parallel-1", 102.0).unwrap().unwrap();
    assert!(paused
        .consume_step_approval("gate", "wrong-token", Some("owner@lattice.test"), 102.0)
        .is_err());
    paused
        .consume_step_approval("gate", &token, Some("owner@lattice.test"), 102.0)
        .unwrap();
    reloaded.save(&mut paused).unwrap();

    let done = reloaded
        .run_until_yield_parallel("wf-parallel-1", 103.0, |_| async {
            Ok(StepExecOutput {
                value: json!({"ok": true}),
                generated_artifacts: Vec::new(),
            })
        })
        .await
        .unwrap();
    assert!(matches!(done, WorkflowAdvanceOutcome::Completed { .. }));
    let mut events = Vec::new();
    while let Ok(ev) = rx.try_recv() {
        events.push(ev.name().to_string());
    }
    assert!(events.contains(&"wave_started".to_string()));
    assert!(events.contains(&"run_completed".to_string()));

    let cancel_store = DurableWorkflowStore::new(dir.path());
    let cancel_spec = WorkflowSpec {
        workflow_id: "wf-rollback-1".into(),
        goal: "Rollback failure".into(),
        user_email: None,
        workspace_id: Some("ws-team".into()),
        rollback_on_failure: true,
        steps: vec![
            step("mutate_first", &[], true, false),
            step("explode", &["mutate_first"], true, false),
        ],
    };
    let mut rb_record = WorkflowRunRecord::from_spec(cancel_spec, 200.0).unwrap();
    rb_record
        .steps
        .get_mut("mutate_first")
        .unwrap()
        .spec
        .rollback_path = Some(rollback_target.clone());
    cancel_store.create_checkpoint(&mut rb_record).unwrap();

    let failed = cancel_store
        .run_until_yield("wf-rollback-1", 201.0, |spec| {
            if spec.step_id == "mutate_first" {
                std::fs::write(&rollback_target, "mutated").unwrap();
                Ok(StepExecOutput::default())
            } else {
                Err("terminal error".into())
            }
        })
        .unwrap();
    assert!(matches!(
        failed,
        WorkflowAdvanceOutcome::Failed {
            rolled_back: true,
            ..
        }
    ));
    assert_eq!(std::fs::read_to_string(&rollback_target).unwrap(), "before");
    let final_rec = cancel_store.load("wf-rollback-1", 202.0).unwrap().unwrap();
    assert_eq!(final_rec.status, WorkflowStatus::RolledBack);
    assert_eq!(
        final_rec.steps["mutate_first"].status,
        WorkflowStepStatus::RolledBack
    );
    let tok = CancellationToken::new();
    assert!(!tok.is_cancelled());
}

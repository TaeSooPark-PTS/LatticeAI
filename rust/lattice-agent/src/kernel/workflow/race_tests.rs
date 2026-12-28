use super::turns::every_order;
use super::*;
use serde_json::json;
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

const NOW: f64 = 100.0;
const RUN: &str = "wf_race";

#[derive(Debug, PartialEq)]
enum Did {
    Approved(bool),
    Cancelled(bool),
    Issued(bool),
    Ran(Result<WorkflowAdvanceOutcome, String>),
}

fn step(id: &str, requires_approval: bool) -> WorkflowStepSpec {
    WorkflowStepSpec {
        step_id: id.into(),
        title: id.into(),
        action: "note".into(),
        args: json!({}),
        depends_on: vec![],
        mutating: false,
        requires_approval,
        max_retries: 0,
        rollback_path: None,
        consulted_node_ids: vec![],
    }
}

fn seeded(dir: &Path, requires_approval: bool) -> (DurableWorkflowStore, String) {
    let store = DurableWorkflowStore::new(dir);
    let spec = WorkflowSpec {
        workflow_id: RUN.into(),
        goal: "race".into(),
        user_email: None,
        workspace_id: None,
        rollback_on_failure: false,
        steps: vec![step("only", requires_approval)],
    };
    let mut record = store.create(spec, NOW).unwrap();
    let mut token = String::new();
    if requires_approval {
        token = record.request_step_approval("only", NOW).unwrap().0;
        store.save(&mut record).unwrap();
    }
    (store, token)
}

fn stored(store: &DurableWorkflowStore) -> WorkflowRunRecord {
    store.read_checkpoint(RUN).unwrap().unwrap()
}

type Job = Box<dyn FnOnce() -> Did + Send>;

fn approve(store: &DurableWorkflowStore, token: &str) -> Job {
    let (store, token) = (store.clone(), token.to_owned());
    Box::new(move || Did::Approved(store.approve_step(RUN, "only", &token, None, NOW).is_ok()))
}

fn cancel(store: &DurableWorkflowStore) -> Job {
    let store = store.clone();
    Box::new(move || Did::Cancelled(store.cancel(RUN, "stop", NOW).is_ok()))
}

fn hand_off(store: &DurableWorkflowStore) -> Job {
    let store = store.clone();
    Box::new(move || Did::Issued(store.export_handoff(RUN, "", "model", NOW).is_ok()))
}

#[test]
fn two_approvals_of_one_token_count_once_in_every_order() {
    let mut place = tempfile::tempdir().unwrap();
    let mut store = None;
    let orders = every_order(
        || {
            place = tempfile::tempdir().unwrap();
            let (fresh, token) = seeded(place.path(), true);
            let jobs = vec![approve(&fresh, &token), approve(&fresh, &token)];
            store = Some(fresh);
            jobs
        },
        |did, order| {
            let approved = did.iter().filter(|did| **did == Did::Approved(true));
            assert_eq!(approved.count(), 1, "order {order}");
        },
    );
    assert!(orders >= 6, "{orders}");
}

#[test]
fn an_approval_never_undoes_a_cancel_in_any_order() {
    let mut place = tempfile::tempdir().unwrap();
    let store = std::cell::RefCell::new(None);
    let orders = every_order(
        || {
            place = tempfile::tempdir().unwrap();
            let (fresh, token) = seeded(place.path(), true);
            let jobs = vec![approve(&fresh, &token), cancel(&fresh), hand_off(&fresh)];
            store.replace(Some(fresh));
            jobs
        },
        |did, order| {
            let store = store.borrow();
            let record = stored(store.as_ref().unwrap());
            assert_eq!(did[1], Did::Cancelled(true), "order {order}");
            assert_eq!(did[2], Did::Issued(true), "order {order}");
            assert_eq!(record.status, WorkflowStatus::Cancelled, "order {order}");
            assert_eq!(record.steps["only"].approved, did[0] == Did::Approved(true));
            assert_eq!(record.handoffs.len(), 1, "order {order}");
        },
    );
    assert!(orders >= 90, "{orders}");
}

#[test]
fn a_cancel_during_a_run_stands_and_keeps_the_receipt_of_what_ran() {
    let mut place = tempfile::tempdir().unwrap();
    let store = std::cell::RefCell::new(None);
    let ran = Arc::new(AtomicUsize::new(0));
    let orders = every_order(
        || {
            place = tempfile::tempdir().unwrap();
            let fresh = seeded(place.path(), false).0;
            ran.store(0, Ordering::SeqCst);
            let (runner, ran) = (fresh.clone(), ran.clone());
            let run: Job = Box::new(move || {
                Did::Ran(runner.run_until_yield(RUN, NOW, |_| {
                    ran.fetch_add(1, Ordering::SeqCst);
                    Ok(StepExecOutput {
                        value: json!("done"),
                        generated_artifacts: vec![],
                    })
                }))
            });
            let jobs = vec![run, cancel(&fresh)];
            store.replace(Some(fresh));
            jobs
        },
        |did, order| {
            let store = store.borrow();
            let record = stored(store.as_ref().unwrap());
            assert_eq!(did[1], Did::Cancelled(true), "order {order}");
            assert_eq!(record.status, WorkflowStatus::Cancelled, "order {order}");
            let receipts = record.idempotency_ledger.len();
            assert_eq!(receipts, ran.load(Ordering::SeqCst), "order {order}");
            assert!(matches!(did[0], Did::Ran(Ok(_))), "order {order}: {did:?}");
        },
    );
    assert!(orders >= 10, "{orders}");
}

#[test]
fn a_stale_or_removed_run_is_not_written() {
    let dir = tempfile::tempdir().unwrap();
    let (store, _) = seeded(dir.path(), false);
    let mut stale = stored(&store);
    store.cancel(RUN, "stop", NOW).unwrap();
    assert_eq!(store.save(&mut stale), Err(SaveError::Superseded));
    let mut current = stored(&store);
    std::fs::remove_file(store.database_path()).unwrap();
    assert_eq!(store.save(&mut current), Err(SaveError::Superseded));
    assert_eq!(store.read_checkpoint(RUN), Ok(None));
}

#[test]
fn querying_a_running_step_cannot_replay_it() {
    let dir = tempfile::tempdir().unwrap();
    let (store, _) = seeded(dir.path(), false);
    let second = DurableWorkflowStore::new(dir.path());
    let _ = store.run_until_yield(RUN, NOW, |_| {
        let viewed = second.load(RUN, NOW + 1.0)?.unwrap();
        assert_eq!(viewed.crash_recoveries, 0);
        assert!(second
            .run_until_yield(RUN, NOW + 2.0, |_| panic!("replayed"))
            .is_err());
        Err("stop".into())
    });
    assert_eq!(stored(&store).crash_recoveries, 0);
}

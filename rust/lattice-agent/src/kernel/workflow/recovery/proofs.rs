//! What a decision leaves of a run with one step, whatever state the run and the step are in.
//!
//! The comparison that keeps two writers apart is a statement of the database and is not part of
//! this. `race_tests.rs` runs it in every order.

use super::*;

const STEP: &str = "s";

const EVERY_STATUS: [WorkflowStatus; 9] = [
    WorkflowStatus::Pending,
    WorkflowStatus::Running,
    WorkflowStatus::WaitingApproval,
    WorkflowStatus::Completed,
    WorkflowStatus::PartialSuccess,
    WorkflowStatus::NeedsReview,
    WorkflowStatus::Failed,
    WorkflowStatus::Cancelled,
    WorkflowStatus::RolledBack,
];

fn any_step_status() -> WorkflowStepStatus {
    match kani::any::<u8>() {
        0 => WorkflowStepStatus::Pending,
        1 => WorkflowStepStatus::Running,
        2 => WorkflowStepStatus::WaitingApproval,
        3 => WorkflowStepStatus::Completed,
        4 => WorkflowStepStatus::Failed,
        5 => WorkflowStepStatus::Cancelled,
        _ => WorkflowStepStatus::RolledBack,
    }
}

fn any_time() -> f64 {
    f64::from(kani::any::<u32>())
}

fn any_run(status: WorkflowStatus, open: bool) -> WorkflowRunRecord {
    let spec = WorkflowStepSpec {
        step_id: String::from(STEP),
        title: String::new(),
        action: String::new(),
        args: Value::Null,
        depends_on: Vec::new(),
        mutating: false,
        requires_approval: true,
        max_retries: kani::any(),
        rollback_path: None,
        consulted_node_ids: Vec::new(),
    };
    let step = WorkflowStepState {
        spec,
        idempotency_key: String::new(),
        status: any_step_status(),
        attempts: kani::any(),
        approved: false,
        replayed_from_ledger: false,
        last_error: None,
        output: None,
        updated_at: 0.0,
    };
    let mut steps = BTreeMap::new();
    steps.insert(String::from(STEP), step);
    let pending = PendingStepApproval {
        step_id: String::from(STEP),
        token_sha256: String::new(),
        expires_at: any_time(),
    };
    WorkflowRunRecord {
        spec: WorkflowSpec {
            workflow_id: String::new(),
            goal: String::new(),
            user_email: None,
            workspace_id: None,
            rollback_on_failure: false,
            steps: Vec::new(),
        },
        status,
        steps,
        idempotency_ledger: BTreeMap::new(),
        crash_recoveries: 0,
        cancel_reason: None,
        updated_at: 0.0,
        revision: 0,
        designer_context: None,
        handoffs: Vec::new(),
        pending_approval: open.then_some(pending),
        rollback_snapshots: Vec::new(),
    }
}

/// Stands in for the comparison of the two hashes: any answer at all.
fn any_match(_: &str, _: &str) -> bool {
    kani::any()
}

#[kani::proof]
#[kani::unwind(4)]
#[kani::stub(token_matches, any_match)]
fn an_approval_counts_only_in_time_and_is_used_up() {
    let mut run = any_run(WorkflowStatus::WaitingApproval, true);
    let expires = run.pending_approval.as_ref().map(|open| open.expires_at);
    let now = any_time();
    let answer = run.consume_step_approval(STEP, "", None, now).is_ok();
    if answer {
        assert!(expires.is_some_and(|end| now < end));
        assert!(run.status == WorkflowStatus::Pending);
        assert!(run.pending_approval.is_none());
    } else {
        assert!(run.status == WorkflowStatus::WaitingApproval);
        assert!(run.pending_approval.is_some());
    }
    kani::cover!(answer);
    std::mem::forget(run);
}

/// Together with the proof above: an approval that was used up is refused the second time.
#[kani::proof]
#[kani::unwind(10)]
#[kani::stub(token_matches, any_match)]
fn nothing_is_approved_without_an_open_question() {
    for status in EVERY_STATUS {
        for open in [false, true] {
            if open && status == WorkflowStatus::WaitingApproval {
                continue;
            }
            let mut run = any_run(status, open);
            let answer = run.consume_step_approval(STEP, "", None, any_time());
            assert!(answer.is_err());
            assert!(run.status == status);
            std::mem::forget((run, answer));
        }
    }
}

#[kani::proof]
#[kani::unwind(4)]
#[kani::stub(token_matches, any_match)]
fn no_approval_reaches_a_cancelled_run() {
    let index: usize = kani::any_where(|index: &usize| *index < EVERY_STATUS.len());
    let mut run = any_run(EVERY_STATUS[index], kani::any());
    run.mark_cancelled("", any_time());
    assert!(run.status == WorkflowStatus::Cancelled);
    assert!(!matches!(
        run.steps[STEP].status,
        WorkflowStepStatus::Pending | WorkflowStepStatus::WaitingApproval
    ));
    let late = run.consume_step_approval(STEP, "", None, any_time());
    assert!(late.is_err());
    assert!(run.status == WorkflowStatus::Cancelled);
    assert!(!run.steps[STEP].approved);
    std::mem::forget((run, late));
}

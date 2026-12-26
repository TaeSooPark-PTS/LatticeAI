use std::sync::Arc;
use std::time::{Duration, Instant};

use lattice_harness_api::exec::{
    BudgetCell, ExecContext, ExecContextInit, ExecIds, InMemoryTraceSink, Ports, Principal,
    Priority, RunScope, WorkspaceScope,
};
use lattice_harness_api::ids::RunId;

fn request(deadline: Option<Instant>) -> ExecContext {
    ExecContext::new(ExecContextInit {
        ids: ExecIds {
            run_id: RunId::new("http-1"),
            session_id: "http-1".into(),
            label: "POST /agent".into(),
        },
        principal: Principal::local_owner(),
        workspace: WorkspaceScope {
            workspace_id: "personal".into(),
            root: None,
        },
        priority: Priority::Interactive,
        deadline,
        budget: Arc::new(BudgetCell::new(500, 5, 1_000)),
        trace: Arc::new(InMemoryTraceSink::new()),
        ports: Arc::new(Ports::default()),
    })
}

fn alice_scope() -> RunScope {
    RunScope::new(
        "agent-7",
        "agent.run",
        Principal {
            subject: "alice@example.com".into(),
            role: "user".into(),
            local_user: false,
        },
        WorkspaceScope {
            workspace_id: "team-a".into(),
            root: Some("/srv/team-a".into()),
        },
    )
}

#[test]
fn narrowing_carries_the_verified_identity_and_shares_budget_and_cancel() {
    let parent = request(None);
    let run = parent.narrow(alice_scope());
    assert_eq!(run.principal().subject, "alice@example.com");
    assert_eq!(run.workspace().workspace_id, "team-a");
    assert_eq!(run.ids().run_id.as_str(), "agent-7");
    assert_eq!(run.ids().session_id, "agent-7");
    assert_eq!(run.priority(), Priority::Interactive);
    run.budget().consume_tokens(100).expect("tokens");
    assert_eq!(parent.budget().tokens_left(), 400);
    assert!(!run.is_cancelled());
    parent.cancel();
    assert!(run.is_cancelled());
}

#[test]
fn cancelling_the_run_does_not_cancel_the_request() {
    let parent = request(None);
    let run = parent.narrow(alice_scope());
    run.cancel();
    assert!(run.is_cancelled());
    assert!(!parent.is_cancelled());
}

#[test]
fn the_tighter_deadline_wins() {
    let soon = Instant::now() + Duration::from_secs(5);
    let later = Instant::now() + Duration::from_secs(50);
    let parent = request(Some(later));
    let run = parent.narrow(alice_scope().with_deadline(Some(soon)));
    assert_eq!(run.deadline(), Some(soon));
    let parent = request(Some(soon));
    let run = parent.narrow(alice_scope().with_deadline(Some(later)));
    assert_eq!(run.deadline(), Some(soon));
    let run = request(None).narrow(alice_scope());
    assert_eq!(run.deadline(), None);
}

#[test]
fn a_scope_without_a_request_binds_to_a_detached_context() {
    let run = alice_scope()
        .with_session("session-9")
        .bind(None, Priority::Agent);
    assert_eq!(run.priority(), Priority::Agent);
    assert_eq!(run.ids().session_id, "session-9");
    assert_eq!(run.principal().subject, "alice@example.com");
    assert!(run.check().is_ok());
    let echoed = run.scope();
    assert_eq!(echoed.workspace.root.as_deref(), Some("/srv/team-a"));
    let bound = alice_scope().bind(Some(&request(None)), Priority::Background);
    assert_eq!(bound.priority(), Priority::Interactive);
}

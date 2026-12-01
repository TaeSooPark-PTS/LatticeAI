use lattice_harness_api::ids::RunId;
use lattice_harness_api::security::{
    ActionKind, ActionRequest, ApprovalBroker, ApprovalOutcome, AutonomyMode, ProcessRole,
    RiskLevel,
};
use lattice_ipc::approvals::{action_risk, PROPOSAL_KIND, PROPOSAL_SOURCE};
use lattice_ipc::ProposalApprovalBroker;
use serde_json::{json, Value};

fn tool_request(risk: RiskLevel) -> ActionRequest {
    ActionRequest::new(
        ProcessRole::Orchestrator,
        AutonomyMode::Trusted,
        ActionKind::ToolCall {
            tool: "edit_file".into(),
            risk,
        },
    )
    .for_run(RunId::new("run-1"))
    .with_context(json!({"path": "src/main.rs"}))
}

fn review_items(dir: &std::path::Path) -> Vec<Value> {
    let text = std::fs::read_to_string(dir.join("workspace_os.json")).unwrap_or_default();
    serde_json::from_str::<Value>(&text)
        .ok()
        .and_then(|state| state.get("review_items").and_then(Value::as_array).cloned())
        .unwrap_or_default()
}

#[tokio::test]
async fn mutation_is_staged_as_a_real_change_proposal() {
    let dir = tempfile::tempdir().expect("tempdir");
    let broker = ProposalApprovalBroker::json(dir.path()).with_user_email("me@example.com");
    let outcome = broker
        .request(&tool_request(RiskLevel::Mutation), "edits an existing file")
        .await
        .expect("broker");
    let ApprovalOutcome::Staged { proposal_id } = outcome else {
        panic!("mutation must be staged, got {outcome:?}");
    };
    let items = review_items(dir.path());
    assert_eq!(items.len(), 1);
    let item = &items[0];
    assert_eq!(item["id"], json!(proposal_id));
    assert_eq!(item["status"], json!("pending"));
    assert_eq!(item["source"], json!(PROPOSAL_SOURCE));
    assert_eq!(item["kind"], json!(PROPOSAL_KIND));
    assert_eq!(item["summary"], json!("edits an existing file"));
    assert_eq!(item["payload"]["risk"], json!("mutation"));
    assert_eq!(item["payload"]["run_id"], json!("run-1"));
    assert_eq!(item["user_email"], json!("me@example.com"));
}

#[tokio::test]
async fn destructive_is_rejected_without_staging() {
    let dir = tempfile::tempdir().expect("tempdir");
    let broker = ProposalApprovalBroker::json(dir.path());
    let outcome = broker
        .request(&tool_request(RiskLevel::Destructive), "delete everything")
        .await
        .expect("broker");
    assert!(matches!(outcome, ApprovalOutcome::Rejected { .. }));
    assert!(review_items(dir.path()).is_empty());
}

#[tokio::test]
async fn the_broker_never_auto_approves() {
    let dir = tempfile::tempdir().expect("tempdir");
    let broker = ProposalApprovalBroker::json(dir.path());
    let mut ids = Vec::new();
    for risk in [
        RiskLevel::ReadOnly,
        RiskLevel::Additive,
        RiskLevel::Exec,
        RiskLevel::External,
    ] {
        match broker
            .request(&tool_request(risk), "")
            .await
            .expect("broker")
        {
            ApprovalOutcome::Staged { proposal_id } => ids.push(proposal_id),
            other => panic!("{risk:?} produced {other:?}"),
        }
    }
    let items = review_items(dir.path());
    assert_eq!(items.len(), 4);
    ids.sort();
    ids.dedup();
    assert_eq!(ids.len(), 4);
}

#[test]
fn non_tool_actions_map_to_a_risk() {
    assert_eq!(
        action_risk(&ActionKind::FileWrite {
            path: "a".into(),
            creates: false
        }),
        RiskLevel::Mutation
    );
    assert_eq!(
        action_risk(&ActionKind::FileWrite {
            path: "a".into(),
            creates: true
        }),
        RiskLevel::Additive
    );
    assert_eq!(
        action_risk(&ActionKind::Execute {
            program: "ls".into(),
            args: Vec::new(),
            network: false
        }),
        RiskLevel::Exec
    );
}

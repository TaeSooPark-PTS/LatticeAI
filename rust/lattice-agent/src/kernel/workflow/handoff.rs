use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::dag::WorkflowStepStatus;
use super::recovery::WorkflowRunRecord;
use super::sha256_hex;

pub const HANDOFF_SCHEMA: &str = "lattice.workflow.handoff.v1";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HandoffStep {
    pub step_id: String,
    pub title: String,
    pub idempotency_key: String,
    pub completed_at: f64,
    #[serde(default)]
    pub generated_artifacts: Vec<String>,
    #[serde(default)]
    pub consulted_node_ids: Vec<String>,
    pub approved: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HandoffQuestion {
    pub step_id: String,
    pub status: String,
    pub detail: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HandoffBody {
    pub workflow_id: String,
    pub workspace_id: Option<String>,
    pub goal: String,
    pub from_model: String,
    pub completed: Vec<HandoffStep>,
    pub remaining: Vec<String>,
    pub open_questions: Vec<HandoffQuestion>,
    pub evidence_node_ids: Vec<String>,
    pub approval_receipts: Vec<String>,
    pub created_at: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HandoffCheckpoint {
    pub schema: String,
    pub body: HandoffBody,
    pub sha256: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HandoffRefusal {
    Tampered,
    WrongWorkflow,
    WrongSchema,
    Diverged(Vec<String>),
}

impl std::fmt::Display for HandoffRefusal {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            HandoffRefusal::Tampered => write!(formatter, "the handoff checksum does not match"),
            HandoffRefusal::WrongWorkflow => {
                write!(formatter, "the handoff belongs to another workflow")
            }
            HandoffRefusal::WrongSchema => write!(formatter, "unknown handoff schema"),
            HandoffRefusal::Diverged(steps) => write!(
                formatter,
                "the run changed since the handoff: {}",
                steps.join(", ")
            ),
        }
    }
}

fn digest(body: &HandoffBody) -> String {
    sha256_hex(&serde_json::to_string(body).unwrap_or_default())
}

fn status_name(status: WorkflowStepStatus) -> &'static str {
    match status {
        WorkflowStepStatus::Pending => "pending",
        WorkflowStepStatus::Running => "running",
        WorkflowStepStatus::WaitingApproval => "waiting_approval",
        WorkflowStepStatus::Completed => "completed",
        WorkflowStepStatus::Failed => "failed",
        WorkflowStepStatus::Cancelled => "cancelled",
        WorkflowStepStatus::RolledBack => "rolled_back",
    }
}

pub fn build_handoff(
    record: &WorkflowRunRecord,
    from_model: &str,
    now_secs: f64,
) -> HandoffCheckpoint {
    let mut completed = Vec::new();
    let mut remaining = Vec::new();
    let mut open_questions = Vec::new();
    let mut evidence = BTreeSet::new();
    let mut receipts = Vec::new();
    for step in &record.spec.steps {
        let Some(state) = record.steps.get(&step.step_id) else {
            remaining.push(step.step_id.clone());
            continue;
        };
        evidence.extend(step.consulted_node_ids.iter().cloned());
        match state.status {
            WorkflowStepStatus::Completed => {
                let receipt = record.idempotency_ledger.get(&state.idempotency_key);
                if step.requires_approval && state.approved {
                    receipts.push(state.idempotency_key.clone());
                }
                completed.push(HandoffStep {
                    step_id: step.step_id.clone(),
                    title: step.title.clone(),
                    idempotency_key: state.idempotency_key.clone(),
                    completed_at: receipt.map_or(state.updated_at, |receipt| receipt.completed_at),
                    generated_artifacts: receipt
                        .map(|receipt| receipt.generated_artifacts.clone())
                        .unwrap_or_default(),
                    consulted_node_ids: step.consulted_node_ids.clone(),
                    approved: state.approved,
                });
            }
            WorkflowStepStatus::Failed | WorkflowStepStatus::WaitingApproval => {
                remaining.push(step.step_id.clone());
                open_questions.push(HandoffQuestion {
                    step_id: step.step_id.clone(),
                    status: status_name(state.status).to_string(),
                    detail: state
                        .last_error
                        .clone()
                        .unwrap_or_else(|| "waiting for an approval decision".to_string()),
                });
            }
            _ => remaining.push(step.step_id.clone()),
        }
    }
    let body = HandoffBody {
        workflow_id: record.spec.workflow_id.clone(),
        workspace_id: record.spec.workspace_id.clone(),
        goal: record.spec.goal.clone(),
        from_model: from_model.to_string(),
        completed,
        remaining,
        open_questions,
        evidence_node_ids: evidence.into_iter().collect(),
        approval_receipts: receipts,
        created_at: now_secs,
    };
    HandoffCheckpoint {
        schema: HANDOFF_SCHEMA.to_string(),
        sha256: digest(&body),
        body,
    }
}

pub fn verify_handoff(
    checkpoint: &HandoffCheckpoint,
    record: &WorkflowRunRecord,
) -> Result<Vec<String>, HandoffRefusal> {
    if checkpoint.schema != HANDOFF_SCHEMA {
        return Err(HandoffRefusal::WrongSchema);
    }
    if digest(&checkpoint.body) != checkpoint.sha256 {
        return Err(HandoffRefusal::Tampered);
    }
    if checkpoint.body.workflow_id != record.spec.workflow_id
        || checkpoint.body.workspace_id != record.spec.workspace_id
    {
        return Err(HandoffRefusal::WrongWorkflow);
    }
    let diverged: Vec<String> = checkpoint
        .body
        .completed
        .iter()
        .filter(|step| {
            !record
                .idempotency_ledger
                .contains_key(&step.idempotency_key)
        })
        .map(|step| step.step_id.clone())
        .collect();
    if !diverged.is_empty() {
        return Err(HandoffRefusal::Diverged(diverged));
    }
    Ok(checkpoint.body.remaining.clone())
}

pub fn handoff_value(checkpoint: &HandoffCheckpoint) -> Value {
    serde_json::to_value(checkpoint).unwrap_or(Value::Null)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::super::dag::{WorkflowSpec, WorkflowStepSpec};
    use super::super::recovery::StepReceipt;
    use super::*;

    fn step(id: &str, approval: bool, nodes: &[&str]) -> WorkflowStepSpec {
        WorkflowStepSpec {
            step_id: id.into(),
            title: id.to_uppercase(),
            action: "write".into(),
            args: json!({ "id": id }),
            depends_on: vec![],
            mutating: approval,
            requires_approval: approval,
            max_retries: 0,
            rollback_path: None,
            consulted_node_ids: nodes.iter().map(|node| node.to_string()).collect(),
        }
    }

    fn record() -> WorkflowRunRecord {
        let spec = WorkflowSpec {
            workflow_id: "wf_handoff".into(),
            goal: "monthly report".into(),
            user_email: None,
            workspace_id: Some("team".into()),
            rollback_on_failure: true,
            steps: vec![
                step("a", false, &["n1"]),
                step("b", true, &["n2", "n1"]),
                step("c", false, &[]),
                step("d", true, &[]),
            ],
        };
        let mut record = WorkflowRunRecord::from_spec(spec, 1.0).expect("record");
        for (id, status) in [
            ("a", WorkflowStepStatus::Completed),
            ("b", WorkflowStepStatus::Completed),
            ("c", WorkflowStepStatus::Failed),
            ("d", WorkflowStepStatus::WaitingApproval),
        ] {
            let state = record.steps.get_mut(id).expect("state");
            state.status = status;
            if id == "b" {
                state.approved = true;
            }
            if id == "c" {
                state.last_error = Some("source file missing".into());
            }
            if status == WorkflowStepStatus::Completed {
                record.idempotency_ledger.insert(
                    state.idempotency_key.clone(),
                    StepReceipt {
                        idempotency_key: state.idempotency_key.clone(),
                        step_id: id.into(),
                        output: json!({}),
                        generated_artifacts: vec![format!("{id}.md")],
                        completed_at: 5.0,
                    },
                );
            }
        }
        record
    }

    #[test]
    fn a_handoff_carries_completed_work_open_questions_evidence_and_receipts() {
        let record = record();
        let checkpoint = build_handoff(&record, "local:small", 9.0);
        assert_eq!(checkpoint.schema, HANDOFF_SCHEMA);
        let body = &checkpoint.body;
        assert_eq!(
            body.completed
                .iter()
                .map(|step| step.step_id.as_str())
                .collect::<Vec<_>>(),
            ["a", "b"]
        );
        assert_eq!(body.completed[0].generated_artifacts, ["a.md"]);
        assert_eq!(body.remaining, ["c", "d"]);
        assert_eq!(body.open_questions.len(), 2);
        assert_eq!(body.open_questions[0].detail, "source file missing");
        assert_eq!(body.open_questions[1].status, "waiting_approval");
        assert_eq!(body.evidence_node_ids, ["n1", "n2"]);
        assert_eq!(
            body.approval_receipts,
            [record.steps["b"].idempotency_key.clone()]
        );
        assert_eq!(
            verify_handoff(&checkpoint, &record),
            Ok(vec!["c".into(), "d".into()])
        );
        assert_eq!(
            handoff_value(&checkpoint)["body"]["from_model"],
            "local:small"
        );
    }

    #[test]
    fn a_tampered_foreign_or_diverged_handoff_is_refused() {
        let mut record = record();
        let checkpoint = build_handoff(&record, "local:small", 9.0);
        let mut tampered = checkpoint.clone();
        tampered.body.remaining.clear();
        assert_eq!(
            verify_handoff(&tampered, &record),
            Err(HandoffRefusal::Tampered)
        );
        let mut schema = checkpoint.clone();
        schema.schema = "other".into();
        assert_eq!(
            verify_handoff(&schema, &record),
            Err(HandoffRefusal::WrongSchema)
        );
        let mut foreign = record.clone();
        foreign.spec.workspace_id = Some("personal".into());
        assert_eq!(
            verify_handoff(&checkpoint, &foreign),
            Err(HandoffRefusal::WrongWorkflow)
        );
        let key = record.steps["a"].idempotency_key.clone();
        record.idempotency_ledger.remove(&key);
        let refusal = verify_handoff(&checkpoint, &record).expect_err("diverged");
        assert_eq!(refusal, HandoffRefusal::Diverged(vec!["a".into()]));
        assert!(refusal.to_string().contains("a"));
    }
}

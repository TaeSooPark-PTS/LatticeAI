//! The handoff from one role of a multi-agent run to the next.
//!
//! Every role is a step of a workflow run. A role starts only after it has accepted a
//! `lattice.workflow.handoff.v1` checkpoint that fits the finished roles and their artifacts.

use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::kernel::multi_agent::BlackboardArtifact;
use crate::kernel::multi_agent_runner::RunnerRole;
use crate::kernel::workflow::{
    sha256_hex, HandoffRefusal, StepReceipt, WorkflowRunRecord, WorkflowSpec, WorkflowStepSpec,
    WorkflowStepStatus,
};

/// One accepted handoff, for the run view.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RoleHandoff {
    pub from: RunnerRole,
    pub to: RunnerRole,
    pub sha256: String,
    pub completed: Vec<String>,
    pub remaining: Vec<String>,
}

/// The run of the roles as the receiver of a handoff knows it.
#[derive(Debug, Clone)]
pub struct RoleLedger {
    record: Option<WorkflowRunRecord>,
}

fn fingerprint(artifact: &BlackboardArtifact) -> String {
    let content = serde_json::to_string(&json!([
        artifact.artifact_id,
        artifact.version,
        artifact.author_role,
        artifact.content,
        artifact.provenance_sources
    ]));
    sha256_hex(&content.unwrap_or_default())
}

impl RoleLedger {
    pub fn new(run_id: &str, goal: &str, workspace_id: &str, roles: &[RunnerRole]) -> Self {
        let mut ordered = roles.to_vec();
        ordered.sort();
        ordered.dedup();
        let steps = ordered
            .iter()
            .map(|role| WorkflowStepSpec {
                step_id: role.as_str().into(),
                title: role.as_str().into(),
                action: "role".into(),
                args: json!({}),
                depends_on: Vec::new(),
                mutating: false,
                requires_approval: false,
                max_retries: 0,
                rollback_path: None,
                consulted_node_ids: Vec::new(),
            })
            .collect();
        let spec = WorkflowSpec {
            workflow_id: run_id.into(),
            goal: goal.into(),
            user_email: None,
            workspace_id: Some(workspace_id.into()),
            rollback_on_failure: false,
            steps,
        };
        Self {
            record: WorkflowRunRecord::from_spec(spec, 0.0).ok(),
        }
    }

    /// Notes that a role is done and what it left on the blackboard.
    pub fn complete(&mut self, role: RunnerRole, artifact: &BlackboardArtifact, now: f64) {
        let Some(record) = self.record.as_mut() else {
            return;
        };
        let Some(state) = record.steps.get_mut(role.as_str()) else {
            return;
        };
        state.status = WorkflowStepStatus::Completed;
        state.updated_at = now;
        record.idempotency_ledger.insert(
            state.idempotency_key.clone(),
            StepReceipt {
                idempotency_key: state.idempotency_key.clone(),
                step_id: role.as_str().into(),
                output: json!({}),
                generated_artifacts: vec![fingerprint(artifact)],
                completed_at: now,
            },
        );
    }

    /// Hands the run from one role to the next. The next role refuses when a finished role is
    /// missing or when the blackboard it is about to read is not what those roles wrote.
    pub fn hand_over(
        &mut self,
        from: RunnerRole,
        to: RunnerRole,
        blackboard: &[BlackboardArtifact],
        now: f64,
    ) -> Result<RoleHandoff, HandoffRefusal> {
        let record = self.record.as_mut().ok_or(HandoffRefusal::NotIssued)?;
        let checkpoint = record.issue_handoff(from.as_str(), Some(to.as_str()), now);
        let remaining = record.accept_handoff(&checkpoint, Some(to.as_str()), now)?;
        let read: Vec<String> = blackboard.iter().map(fingerprint).collect();
        let told = &checkpoint.body.completed;
        let changed: Vec<String> = told
            .iter()
            .filter(|step| {
                step.generated_artifacts
                    .iter()
                    .any(|sum| !read.contains(sum))
            })
            .map(|step| step.step_id.clone())
            .collect();
        if !changed.is_empty() {
            return Err(HandoffRefusal::Diverged(changed));
        }
        if read.len() != told.len() {
            return Err(HandoffRefusal::Forged);
        }
        Ok(RoleHandoff {
            from,
            to,
            sha256: checkpoint.sha256,
            completed: told.iter().map(|step| step.step_id.clone()).collect(),
            remaining,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::kernel::multi_agent::AgentRole;

    fn artifact(role: AgentRole, text: &str) -> BlackboardArtifact {
        BlackboardArtifact {
            artifact_id: format!("run:{}", role.as_str()),
            version: 1,
            author_role: role,
            kind: role.as_str().into(),
            content: json!({ "summary": text }),
            provenance_sources: Vec::new(),
        }
    }

    #[test]
    fn a_role_refuses_a_blackboard_that_changed_or_grew() {
        let mut ledger = RoleLedger::new("run", "회의 정리", "personal", &RunnerRole::ALL);
        let mut board = vec![artifact(AgentRole::Researcher, "자료 3건")];
        ledger.complete(RunnerRole::Researcher, &board[0], 1.5);
        let taken = ledger
            .hand_over(RunnerRole::Researcher, RunnerRole::Planner, &board, 2.0)
            .expect("handoff");
        assert_eq!(taken.completed, ["researcher"]);
        assert_eq!(
            taken.remaining,
            ["planner", "builder", "reviewer", "verifier"]
        );
        board.push(artifact(AgentRole::Planner, "끼워 넣은 계획"));
        assert_eq!(
            ledger.hand_over(RunnerRole::Researcher, RunnerRole::Planner, &board, 3.0),
            Err(HandoffRefusal::Forged)
        );
        board.pop();
        board[0].content = json!({"summary": "바뀐 자료"});
        assert_eq!(
            ledger.hand_over(RunnerRole::Researcher, RunnerRole::Planner, &board, 4.0),
            Err(HandoffRefusal::Diverged(vec!["researcher".into()]))
        );
    }
}

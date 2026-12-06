use std::path::PathBuf;
use std::sync::Arc;

use lattice_governance_core::proposals::{JsonProposalStore, NewReviewItem, ProposalStore};
use lattice_harness_api::security::{
    ActionKind, ActionRequest, ApprovalBroker, ApprovalOutcome, RiskLevel,
};
use lattice_harness_api::{BoxFuture, HarnessError, HarnessResult};
use serde_json::{json, Value};

pub const PROPOSAL_SOURCE: &str = "change_proposal";
pub const PROPOSAL_KIND: &str = "harness_action";

pub struct ProposalApprovalBroker {
    store: Arc<dyn ProposalStore>,
    user_email: Option<String>,
    workspace_id: Option<String>,
}

impl ProposalApprovalBroker {
    pub fn new(store: Arc<dyn ProposalStore>) -> Self {
        Self {
            store,
            user_email: None,
            workspace_id: None,
        }
    }

    pub fn json(data_dir: impl Into<PathBuf>) -> Self {
        Self::new(Arc::new(JsonProposalStore::new(data_dir)))
    }

    pub fn with_user_email(mut self, email: impl Into<String>) -> Self {
        self.user_email = Some(email.into());
        self
    }

    pub fn with_workspace_id(mut self, workspace_id: impl Into<String>) -> Self {
        self.workspace_id = Some(workspace_id.into());
        self
    }
}

pub fn action_risk(kind: &ActionKind) -> RiskLevel {
    match kind {
        ActionKind::ToolCall { risk, .. } => *risk,
        ActionKind::FileRead { .. }
        | ActionKind::UiInspect { .. }
        | ActionKind::LocalInference { .. } => RiskLevel::ReadOnly,
        ActionKind::FileWrite { creates: true, .. } => RiskLevel::Additive,
        ActionKind::FileWrite { creates: false, .. } | ActionKind::InputInject { .. } => {
            RiskLevel::Mutation
        }
        ActionKind::Execute { .. } => RiskLevel::Exec,
        ActionKind::NetworkConnect { .. }
        | ActionKind::ScreenCapture { .. }
        | ActionKind::SecretAccess { .. }
        | ActionKind::ModelEgress { .. }
        | ActionKind::IpcCall { .. } => RiskLevel::External,
    }
}

fn review_item(
    request: &ActionRequest,
    reason: &str,
    risk: RiskLevel,
    user_email: Option<String>,
    workspace_id: Option<String>,
) -> NewReviewItem {
    let label = request.kind.label();
    let subject = match &request.kind {
        ActionKind::ToolCall { tool, .. } => tool.clone(),
        ActionKind::FileWrite { path, .. } | ActionKind::FileRead { path } => path.clone(),
        ActionKind::Execute { program, .. } => program.clone(),
        _ => label.to_string(),
    };
    NewReviewItem {
        title: format!("Agent action awaiting approval: {subject}"),
        summary: if reason.trim().is_empty() {
            format!("The agent asked to perform a {label} action that needs review.")
        } else {
            reason.to_string()
        },
        source: PROPOSAL_SOURCE.to_string(),
        kind: PROPOSAL_KIND.to_string(),
        payload: json!({
            "action": request.kind,
            "actor": request.actor,
            "autonomy": request.autonomy,
            "run_id": request.run_id,
            "risk": risk,
            "context": request.context,
        }),
        provenance: json!({
            "proposed_by": "harness",
            "reason": reason,
            "risk": risk,
            "run_id": request.run_id,
            "source_detail": "harness approval broker",
        }),
        user_email,
        workspace_id,
    }
}

impl ApprovalBroker for ProposalApprovalBroker {
    fn request<'a>(
        &'a self,
        request: &'a ActionRequest,
        reason: &'a str,
    ) -> BoxFuture<'a, HarnessResult<ApprovalOutcome>> {
        Box::pin(async move {
            let risk = action_risk(&request.kind);
            if risk == RiskLevel::Destructive {
                return Ok(ApprovalOutcome::Rejected {
                    reason: format!(
                        "destructive {} actions are never approved for autonomous runs",
                        request.kind.label()
                    ),
                });
            }
            let item = review_item(
                request,
                reason,
                risk,
                self.user_email.clone(),
                self.workspace_id.clone(),
            );
            let store = self.store.clone();
            let stored: Value = tokio::task::spawn_blocking(move || store.create(&item))
                .await
                .map_err(|error| HarnessError::internal(format!("proposal worker: {error}")))?
                .map_err(|detail| HarnessError::Storage {
                    detail: format!("staging proposal failed: {detail}"),
                })?;
            let proposal_id = stored
                .get("id")
                .and_then(Value::as_str)
                .filter(|id| !id.is_empty())
                .ok_or_else(|| HarnessError::Storage {
                    detail: "the proposal store returned an item without an id".into(),
                })?;
            Ok(ApprovalOutcome::Staged {
                proposal_id: proposal_id.to_string(),
            })
        })
    }
}

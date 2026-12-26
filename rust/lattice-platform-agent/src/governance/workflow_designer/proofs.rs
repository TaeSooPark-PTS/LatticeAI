//! The proof that every changing step of a workflow run leaves in the audit chain.

use lattice_agent::kernel::workflow::{WorkflowRunRecord, WorkflowStepSpec};
use lattice_auth::step_proof::{digest, Actor, Observed, Outcome, RunProof, StepClaim, StepEnd};
use lattice_auth::TrustLabel;
use serde_json::{json, Value};

use super::durable_runs::DesignerContext;
use super::executor::store_data_dir;
use super::store::WorkflowStore;

fn claim(
    record: &WorkflowRunRecord,
    spec: &WorkflowStepSpec,
    step: &Value,
    context: &DesignerContext,
) -> StepClaim {
    let config = &step["config"];
    let tool = config["tool"].as_str().or_else(|| config["name"].as_str());
    let approval = if spec.requires_approval {
        "person"
    } else {
        "started_workflow"
    };
    let results: Vec<_> = context
        .order
        .iter()
        .filter_map(|id| record.steps.get(id)?.output.as_ref())
        .collect();
    StepClaim {
        tool: format!("workflow.{}", tool.unwrap_or(&spec.action)),
        tier: "A3",
        origin: TrustLabel::VerifiedLocal,
        approval: approval.into(),
        policy: json!({
            "step": spec.step_id,
            "action": spec.action,
            "mutating": spec.mutating,
            "requires_approval": spec.requires_approval,
            "max_retries": spec.max_retries,
        }),
        args_hash: digest(step),
        evidence_hash: Some(digest(&json!({"inputs": context.inputs, "steps": results}))),
        before: Observed::default(),
    }
}

/// Runs a step between its two records. A changing step that cannot be recorded does not run.
pub(super) fn proven(
    store: &WorkflowStore,
    record: &WorkflowRunRecord,
    spec: &WorkflowStepSpec,
    step: &Value,
    context: &DesignerContext,
    run: impl FnOnce() -> Value,
) -> Value {
    if !spec.mutating {
        return run();
    }
    let data_dir = &store_data_dir(store);
    let actor = Actor {
        user_email: record.spec.user_email.as_deref(),
        workspace_id: record.spec.workspace_id.as_deref(),
        source: "workflow",
    };
    let begun = RunProof::resume(data_dir, &record.spec.workflow_id, actor).and_then(|proof| {
        proof.begin(data_dir, &claim(record, spec, step, context), actor)?;
        Ok(proof)
    });
    let failed = |detail: String| json!({"status": "failed", "detail": detail});
    let proof = match begun {
        Ok(proof) => proof,
        Err(error) => return failed(format!("the step did not run: {error}")),
    };
    let result = run();
    let end = StepEnd {
        outcome: if result["status"] == "ok" {
            Outcome::Done
        } else {
            Outcome::Failed
        },
        result_hash: Some(digest(&result)),
        after: Observed::default(),
        holds: None,
    };
    match proof.end(data_dir, &end, actor) {
        Ok(()) => result,
        Err(error) => failed(format!(
            "the step ran, but its end was not recorded: {error}"
        )),
    }
}

mod cancel;
mod dag;
mod executor;
mod handoff;
mod provenance;
mod recovery;
mod sqlite_store;
mod store;

use sha2::{Digest, Sha256};

pub use cancel::CancellationToken;
pub use dag::{
    ExecutionWave, ImpactPreview, StepErrorKind, WorkflowSpec, WorkflowStatus, WorkflowStepSpec,
    WorkflowStepStatus,
};
pub use executor::{
    event_payload, StepExecOutput, WorkflowAdvanceOutcome, WorkflowRunEvent, MAX_PARALLEL_STEPS,
};
pub use handoff::{
    build_handoff, handoff_value, verify_handoff, HandoffBody, HandoffCheckpoint, HandoffQuestion,
    HandoffRefusal, HandoffStep, HANDOFF_SCHEMA,
};
pub use provenance::compute_idempotency_key;
pub use recovery::{StepReceipt, WorkflowRunRecord, WorkflowStepState};
pub use sqlite_store::{
    status_label, WorkflowRunSummary, DATABASE_FILE_NAME, MIGRATED_SUFFIX, RUNS_TABLE_SQL,
};
pub use store::DurableWorkflowStore;

pub(crate) fn sha256_hex(input: &str) -> String {
    let digest = Sha256::digest(input.as_bytes());
    let mut hex = String::with_capacity(64);
    for b in digest {
        use std::fmt::Write as _;
        let _ = write!(hex, "{b:02x}");
    }
    hex
}

pub const WORKFLOWS_DIR_NAME: &str = "rust_agent_workflows";

#[cfg(test)]
mod tests;

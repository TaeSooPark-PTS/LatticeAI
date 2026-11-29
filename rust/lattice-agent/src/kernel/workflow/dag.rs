use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::recovery::WorkflowRunRecord;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkflowStatus {
    Pending,
    Running,
    WaitingApproval,
    Completed,
    PartialSuccess,
    NeedsReview,
    Failed,
    Cancelled,
    RolledBack,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StepErrorKind {
    TransientNetwork,
    RateLimited,
    Timeout,
    InvalidArgs,
    PermissionDenied,
    PolicyBlocked,
    PermanentToolFailure,
}

impl StepErrorKind {
    pub fn classify(error_msg: &str) -> Self {
        let lower = error_msg.to_ascii_lowercase();
        if lower.contains("timeout") || lower.contains("timed out") {
            Self::Timeout
        } else if lower.contains("429") || lower.contains("rate limit") {
            Self::RateLimited
        } else if lower.contains("503")
            || lower.contains("connection refused")
            || lower.contains("connection reset")
            || lower.contains("temporarily unavailable")
        {
            Self::TransientNetwork
        } else if lower.contains("permission")
            || lower.contains("unauthorized")
            || lower.contains("mismatch")
        {
            Self::PermissionDenied
        } else if lower.contains("blocked") || lower.contains("policy") || lower.contains("sandbox")
        {
            Self::PolicyBlocked
        } else if lower.contains("invalid") || lower.contains("missing required") {
            Self::InvalidArgs
        } else {
            Self::PermanentToolFailure
        }
    }

    pub fn is_retryable(self) -> bool {
        matches!(
            self,
            Self::TransientNetwork | Self::RateLimited | Self::Timeout
        )
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ImpactPreview {
    pub affected_paths: Vec<String>,
    pub op_types: Vec<String>,
    pub reversible: bool,
    pub rollback_mode: String,
    pub external_targets: Vec<String>,
    pub risk_tier: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkflowStepStatus {
    Pending,
    Running,
    WaitingApproval,
    Completed,
    Failed,
    Cancelled,
    RolledBack,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct WorkflowStepSpec {
    pub step_id: String,
    pub title: String,
    pub action: String,
    #[serde(default)]
    pub args: Value,
    #[serde(default)]
    pub depends_on: Vec<String>,
    #[serde(default)]
    pub mutating: bool,
    #[serde(default)]
    pub requires_approval: bool,
    #[serde(default)]
    pub max_retries: u32,
    #[serde(default)]
    pub rollback_path: Option<PathBuf>,
    #[serde(default)]
    pub consulted_node_ids: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct WorkflowSpec {
    pub workflow_id: String,
    pub goal: String,
    #[serde(default)]
    pub user_email: Option<String>,
    #[serde(default)]
    pub workspace_id: Option<String>,
    #[serde(default = "default_true")]
    pub rollback_on_failure: bool,
    pub steps: Vec<WorkflowStepSpec>,
}

fn default_true() -> bool {
    true
}

impl WorkflowSpec {
    pub fn validate_dag(&self) -> Result<Vec<String>, String> {
        if self.workflow_id.trim().is_empty() {
            return Err("workflow_id must not be empty".into());
        }
        if self.steps.is_empty() {
            return Err("workflow must contain at least one step".into());
        }

        let mut in_degree: BTreeMap<String, usize> = BTreeMap::new();
        let mut dependents: BTreeMap<String, Vec<String>> = BTreeMap::new();

        for step in &self.steps {
            let id = step.step_id.trim();
            if id.is_empty() {
                return Err("step_id must not be empty".into());
            }
            if in_degree.contains_key(id) {
                return Err(format!("duplicate step_id '{id}'"));
            }
            in_degree.insert(id.to_string(), 0);
            dependents.insert(id.to_string(), Vec::new());
        }

        for step in &self.steps {
            let mut seen_deps = BTreeSet::new();
            for dep in &step.depends_on {
                if dep == &step.step_id {
                    return Err(format!("step '{}' cannot depend on itself", step.step_id));
                }
                if !in_degree.contains_key(dep) {
                    return Err(format!(
                        "step '{}' depends on unknown step '{dep}'",
                        step.step_id
                    ));
                }
                if seen_deps.insert(dep.clone()) {
                    *in_degree.get_mut(&step.step_id).expect("registered") += 1;
                    dependents
                        .get_mut(dep)
                        .expect("registered")
                        .push(step.step_id.clone());
                }
            }
        }

        let mut queue: VecDeque<String> = in_degree
            .iter()
            .filter(|(_, &deg)| deg == 0)
            .map(|(id, _)| id.clone())
            .collect();
        let mut order = Vec::with_capacity(self.steps.len());

        while let Some(id) = queue.pop_front() {
            order.push(id.clone());
            if let Some(children) = dependents.get(&id) {
                for child in children {
                    let deg = in_degree.get_mut(child).expect("child");
                    *deg -= 1;
                    if *deg == 0 {
                        queue.push_back(child.clone());
                    }
                }
            }
        }

        if order.len() != self.steps.len() {
            return Err("workflow DAG contains a dependency cycle".into());
        }
        Ok(order)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ExecutionWave {
    ParallelReadOnly(Vec<String>),
    SerialStep(String),
}

impl WorkflowRunRecord {
    pub fn next_wave(&self) -> Option<ExecutionWave> {
        let mut ready_ro = Vec::new();
        let mut first_serial: Option<String> = None;

        for step_spec in &self.spec.steps {
            let Some(st) = self.steps.get(&step_spec.step_id) else {
                continue;
            };
            if st.status != WorkflowStepStatus::Pending {
                continue;
            }
            let deps_done = step_spec.depends_on.iter().all(|dep| {
                self.steps
                    .get(dep)
                    .is_some_and(|d| d.status == WorkflowStepStatus::Completed)
            });
            if !deps_done {
                continue;
            }
            if step_spec.mutating || (step_spec.requires_approval && !st.approved) {
                if first_serial.is_none() {
                    first_serial = Some(step_spec.step_id.clone());
                }
            } else {
                ready_ro.push(step_spec.step_id.clone());
            }
        }

        if !ready_ro.is_empty() {
            Some(ExecutionWave::ParallelReadOnly(ready_ro))
        } else {
            first_serial.map(ExecutionWave::SerialStep)
        }
    }
}

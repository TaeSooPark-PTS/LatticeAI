use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::dag::{WorkflowSpec, WorkflowStatus, WorkflowStepSpec, WorkflowStepStatus};
use super::handoff::IssuedHandoff;
use super::provenance::compute_idempotency_key;
use super::sha256_hex;
use crate::kernel::runs::{token_matches, token_urlsafe, APPROVAL_TTL_SECONDS};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct StepReceipt {
    pub idempotency_key: String,
    pub step_id: String,
    pub output: Value,
    #[serde(default)]
    pub generated_artifacts: Vec<String>,
    pub completed_at: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub(super) struct FileRollbackSnapshot {
    path: PathBuf,
    existed_before: bool,
    prior_bytes: Option<Vec<u8>>,
    /// The file was there but could not be read, so that nothing is known to go back to.
    #[serde(default)]
    unreadable: bool,
    #[cfg(unix)]
    #[serde(default)]
    mode: Option<u32>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub(super) struct PendingStepApproval {
    step_id: String,
    token_sha256: String,
    expires_at: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct WorkflowStepState {
    pub spec: WorkflowStepSpec,
    pub idempotency_key: String,
    pub status: WorkflowStepStatus,
    pub attempts: u32,
    pub approved: bool,
    pub replayed_from_ledger: bool,
    pub last_error: Option<String>,
    pub output: Option<Value>,
    pub updated_at: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct WorkflowRunRecord {
    pub spec: WorkflowSpec,
    pub status: WorkflowStatus,
    pub steps: BTreeMap<String, WorkflowStepState>,
    pub idempotency_ledger: BTreeMap<String, StepReceipt>,
    pub crash_recoveries: u32,
    pub cancel_reason: Option<String>,
    pub updated_at: f64,
    /// Counts the times this run was written. A writer that has not seen the last one is refused.
    #[serde(default)]
    pub(super) revision: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub designer_context: Option<Value>,
    /// Handoffs of this run to other agents: every accepted one and at most one open one.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub handoffs: Vec<IssuedHandoff>,
    pub(super) pending_approval: Option<PendingStepApproval>,
    pub(super) rollback_snapshots: Vec<FileRollbackSnapshot>,
}

impl WorkflowRunRecord {
    pub fn from_spec(spec: WorkflowSpec, now_secs: f64) -> Result<Self, String> {
        let _ = spec.validate_dag()?;
        let mut steps = BTreeMap::new();
        for s in &spec.steps {
            let key = compute_idempotency_key(&spec.workflow_id, &s.step_id, &s.action, &s.args);
            steps.insert(
                s.step_id.clone(),
                WorkflowStepState {
                    spec: s.clone(),
                    idempotency_key: key,
                    status: WorkflowStepStatus::Pending,
                    attempts: 0,
                    approved: !s.requires_approval,
                    replayed_from_ledger: false,
                    last_error: None,
                    output: None,
                    updated_at: now_secs,
                },
            );
        }
        Ok(Self {
            spec,
            status: WorkflowStatus::Pending,
            steps,
            idempotency_ledger: BTreeMap::new(),
            crash_recoveries: 0,
            cancel_reason: None,
            updated_at: now_secs,
            revision: 0,
            designer_context: None,
            handoffs: Vec::new(),
            pending_approval: None,
            rollback_snapshots: Vec::new(),
        })
    }

    /// Makes this record the successor of what is stored now, or of nothing.
    pub fn succeed_to(&mut self, stored: Option<&Self>) {
        self.revision = stored.map_or(0, |stored| stored.revision);
    }

    pub fn request_step_approval(
        &mut self,
        step_id: &str,
        now_secs: f64,
    ) -> Result<(String, f64), String> {
        if self.status == WorkflowStatus::WaitingApproval
            && self
                .pending_approval
                .as_ref()
                .is_none_or(|pending| pending.step_id != step_id)
        {
            return Err("workflow is awaiting a different step".into());
        }
        let step = self.steps.get_mut(step_id).ok_or("unknown approval step")?;
        if !step.spec.requires_approval
            || step.approved
            || !matches!(
                step.status,
                WorkflowStepStatus::Pending | WorkflowStepStatus::WaitingApproval
            )
        {
            return Err("step does not require approval".into());
        }
        let token = token_urlsafe(24).map_err(|error| error.to_string())?;
        let expires_at = now_secs + APPROVAL_TTL_SECONDS;
        self.status = WorkflowStatus::WaitingApproval;
        self.pending_approval = Some(PendingStepApproval {
            step_id: step_id.to_string(),
            token_sha256: sha256_hex(&token),
            expires_at,
        });
        step.status = WorkflowStepStatus::WaitingApproval;
        step.updated_at = now_secs;
        self.updated_at = now_secs;
        Ok((token, expires_at))
    }

    pub fn consume_step_approval(
        &mut self,
        step_id: &str,
        presented_token: &str,
        user_email: Option<&str>,
        now_secs: f64,
    ) -> Result<(), String> {
        if self.status != WorkflowStatus::WaitingApproval
            || self.spec.user_email.as_deref() != user_email
        {
            return Err("workflow is not awaiting this approval".into());
        }
        let pending = self
            .pending_approval
            .as_ref()
            .ok_or("missing pending approval")?;
        if pending.step_id != step_id
            || now_secs >= pending.expires_at
            || !token_matches(&pending.token_sha256, presented_token)
        {
            return Err("invalid or expired approval".into());
        }
        self.pending_approval = None;
        let step = self.steps.get_mut(step_id).ok_or("unknown approval step")?;
        step.approved = true;
        step.status = WorkflowStepStatus::Pending;
        step.updated_at = now_secs;
        self.status = WorkflowStatus::Pending;
        self.updated_at = now_secs;
        Ok(())
    }

    pub(super) fn retry(&mut self, step_id: &str, now_secs: f64) -> Result<(), String> {
        let step = self
            .steps
            .get_mut(step_id)
            .ok_or_else(|| format!("unknown step '{step_id}'"))?;
        if step.status != WorkflowStepStatus::Failed {
            return Err(format!("step '{step_id}' is not in failed state"));
        }
        if step.attempts > step.spec.max_retries {
            return Err(format!(
                "step '{step_id}' exhausted max_retries ({})",
                step.spec.max_retries
            ));
        }
        step.status = WorkflowStepStatus::Pending;
        step.last_error = None;
        step.updated_at = now_secs;
        self.status = WorkflowStatus::Pending;
        self.updated_at = now_secs;
        Ok(())
    }

    pub fn mark_cancelled(&mut self, reason: &str, now_secs: f64) {
        self.status = WorkflowStatus::Cancelled;
        self.cancel_reason = Some(reason.to_string());
        self.pending_approval = None;
        for step in self.steps.values_mut() {
            if matches!(
                step.status,
                WorkflowStepStatus::Pending | WorkflowStepStatus::WaitingApproval
            ) {
                step.status = WorkflowStepStatus::Cancelled;
                step.updated_at = now_secs;
            }
        }
        self.updated_at = now_secs;
    }

    pub fn recover_after_crash(&mut self, now_secs: f64) {
        let mut recovered = false;
        for state in self.steps.values_mut() {
            if state.status == WorkflowStepStatus::Running {
                recovered = true;
                if let Some(receipt) = self.idempotency_ledger.get(&state.idempotency_key) {
                    state.status = WorkflowStepStatus::Completed;
                    state.output = Some(receipt.output.clone());
                    state.replayed_from_ledger = true;
                } else {
                    state.status = WorkflowStepStatus::Pending;
                }
                state.updated_at = now_secs;
            }
        }
        if recovered {
            self.crash_recoveries += 1;
            if self.status == WorkflowStatus::Running {
                self.status = WorkflowStatus::Pending;
            }
            self.updated_at = now_secs;
        }
    }
}

pub(super) fn capture_rollback_snapshot(snapshots: &mut Vec<FileRollbackSnapshot>, path: &Path) {
    if snapshots.iter().any(|s| s.path == path) {
        return;
    }
    let read = std::fs::read(path);
    let missing = matches!(&read, Err(error) if error.kind() == std::io::ErrorKind::NotFound);
    snapshots.push(FileRollbackSnapshot {
        path: path.to_path_buf(),
        existed_before: !missing,
        unreadable: read.is_err() && !missing,
        prior_bytes: read.ok(),
        #[cfg(unix)]
        mode: {
            use std::os::unix::fs::PermissionsExt;
            std::fs::metadata(path)
                .ok()
                .map(|m| m.permissions().mode() & 0o777)
        },
    });
}

fn put_back(snapshot: &FileRollbackSnapshot) -> std::io::Result<()> {
    let Some(bytes) = &snapshot.prior_bytes else {
        return match std::fs::remove_file(&snapshot.path) {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(error),
            _ => Ok(()),
        };
    };
    use std::io::Write;
    let parent = snapshot
        .path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let mut temp = tempfile::NamedTempFile::new_in(parent)?;
    temp.write_all(bytes)?;
    #[cfg(unix)]
    if let Some(mode) = snapshot.mode {
        use std::os::unix::fs::PermissionsExt;
        temp.as_file()
            .set_permissions(std::fs::Permissions::from_mode(mode))?;
    }
    #[cfg(not(unix))]
    if let Ok(meta) = std::fs::metadata(&snapshot.path) {
        temp.as_file().set_permissions(meta.permissions())?;
    }
    temp.as_file().sync_all()?;
    temp.persist(&snapshot.path)
        .map(|_| ())
        .map_err(|err| err.error)
}

/// Puts every file back and answers whether all of them hold their earlier state again.
pub(super) fn restore_rollback_snapshots(snapshots: &[FileRollbackSnapshot]) -> bool {
    let mut whole = true;
    for snapshot in snapshots.iter().rev() {
        whole &= !snapshot.unreadable && put_back(snapshot).is_ok();
    }
    whole
}

#[cfg(kani)]
mod proofs;

#[cfg(test)]
#[test]
fn rollback_preserves_a_sibling_and_restores_a_removed_file() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("a.txt");
    let sibling = dir.path().join("a.txt.rollback");
    std::fs::write(&sibling, b"mine").unwrap();
    std::fs::write(&path, b"original").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o750)).unwrap();
    }
    let mut snapshots = Vec::new();
    capture_rollback_snapshot(&mut snapshots, &path);
    for removed in [false, true] {
        if removed {
            std::fs::remove_file(&path).unwrap();
        } else {
            std::fs::write(&path, b"edited").unwrap();
        }
        assert!(restore_rollback_snapshots(&snapshots));
        assert_eq!(std::fs::read(&path).unwrap(), b"original");
        assert_eq!(std::fs::read(&sibling).unwrap(), b"mine");
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 2);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
                0o750
            );
        }
    }
}

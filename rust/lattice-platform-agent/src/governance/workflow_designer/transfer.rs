//! Taking a run that waits out of this installation, so that another device goes on with it.
//!
//! A run is marked as moved before it leaves. From then on only the receiver can continue it, so
//! no step can happen twice. What was done already stays in its ledger and is never repeated.

use std::collections::BTreeSet;

use lattice_agent::kernel::workflow::{
    build_handoff, verify_handoff, HandoffCheckpoint, WorkflowRunRecord, WorkflowStatus,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use super::durable_runs::{activity, checkpoints, load, recover, save};
use super::time::now_epoch;
use super::WorkflowDesignerState;

const MOVED: &str = "moved to another device";
/// The status of a run in the history once another device goes on with it.
pub const MOVED_STATUS: &str = "moved";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TransferError {
    /// There is no such run in this workspace.
    Missing,
    /// The run is working right now, or is over.
    NotWaiting,
    /// The checkpoint was changed, or does not fit its run.
    NotGenuine,
    Storage,
}

/// A run on its way.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MovedRun {
    handoff: HandoffCheckpoint,
    record: WorkflowRunRecord,
    history: Value,
}

impl MovedRun {
    /// Reads a run and checks its handoff against the record that came along.
    pub fn from_bytes(bytes: &[u8]) -> Result<Self, TransferError> {
        let run: Self = serde_json::from_slice(bytes).map_err(|_| TransferError::NotGenuine)?;
        verify_handoff(&run.handoff, &run.record).map_err(|_| TransferError::NotGenuine)?;
        let id = run.id();
        let same = run.history["id"] == id && run.history["durable_id"] == id;
        (same && waits(&run.record))
            .then_some(run)
            .ok_or(TransferError::NotGenuine)
    }

    pub fn to_bytes(&self) -> Result<Vec<u8>, TransferError> {
        serde_json::to_vec(self).map_err(|_| TransferError::Storage)
    }

    pub fn id(&self) -> &str {
        &self.handoff.body.workflow_id
    }

    pub fn name(&self) -> &str {
        &self.record.spec.goal
    }

    /// The knowledge that the finished steps used or made.
    pub fn nodes(&self) -> BTreeSet<String> {
        let made = self.handoff.body.completed.iter();
        made.flat_map(|step| step.generated_artifacts.iter())
            .chain(&self.handoff.body.evidence_node_ids)
            .cloned()
            .collect()
    }
}

fn waits(record: &WorkflowRunRecord) -> bool {
    matches!(
        record.status,
        WorkflowStatus::Pending | WorkflowStatus::WaitingApproval
    ) && record.cancel_reason.is_none()
}

impl WorkflowDesignerState {
    /// The runs of a workspace that another device could continue now.
    pub fn waiting_runs(&self, workspace: &str) -> Vec<Value> {
        let runs = self.store.list_workflow_runs(None, 300, workspace);
        runs.into_iter()
            .filter(|run| {
                run["durable_id"].is_string()
                    && (run["status"] == "queued" || run["status"] == "awaiting_approval")
            })
            .map(|run| {
                json!({
                    "id": run["id"],
                    "name": run["name"],
                    "status": run["status"],
                    "created_at": run["created_at"],
                })
            })
            .collect()
    }

    /// Takes a waiting run out of this installation.
    pub fn take_run(&self, id: &str, workspace: &str) -> Result<MovedRun, TransferError> {
        let activity = activity(&self.store, id);
        let control = activity.lock().unwrap_or_else(|held| held.into_inner());
        let history = self
            .store
            .get_workflow_run(id, workspace)
            .map_err(|()| TransferError::Missing)?;
        let mut record = load(&self.store, id).map_err(|_| TransferError::Missing)?;
        if control.is_executing() {
            return Err(TransferError::NotWaiting);
        }
        recover(&self.store, &mut record).map_err(|_| TransferError::Storage)?;
        if !waits(&record) {
            return Err(TransferError::NotWaiting);
        }
        let moved = MovedRun {
            handoff: build_handoff(&record, "", now_epoch()),
            record: record.clone(),
            history,
        };
        record.mark_cancelled(MOVED, now_epoch());
        save(&self.store, &mut record).map_err(|_| TransferError::Storage)?;
        self.note_moved(id, workspace)?;
        Ok(moved)
    }

    fn note_moved(&self, id: &str, workspace: &str) -> Result<(), TransferError> {
        self.store
            .update_workflow_run(id, workspace, &[("status", json!(MOVED_STATUS))])
            .map(|_| ())
            .map_err(|()| TransferError::Storage)
    }

    /// Puts back a run that the other device refused. Only for a refusal: a device that did not
    /// answer may have taken the run.
    pub fn put_back(&self, run: &MovedRun) -> Result<(), TransferError> {
        let activity = activity(&self.store, run.id());
        let _control = activity.lock().unwrap_or_else(|held| held.into_inner());
        let here = load(&self.store, run.id()).map_err(|_| TransferError::Missing)?;
        if here.cancel_reason.as_deref() != Some(MOVED) {
            return Err(TransferError::NotWaiting);
        }
        let mut record = run.record.clone();
        record.succeed_to(Some(&here));
        save(&self.store, &mut record).map_err(|_| TransferError::Storage)
    }

    /// Takes over a run for `owner` in one workspace of this device. Taking over the same run
    /// again changes nothing. It waits here until a person approves or resumes it.
    pub fn place_run(
        &self,
        run: &MovedRun,
        workspace: &str,
        owner: Option<&str>,
    ) -> Result<(), TransferError> {
        let id = run.id();
        let activity = activity(&self.store, id);
        let _control = activity.lock().unwrap_or_else(|held| held.into_inner());
        let known = checkpoints(&self.store)
            .read_checkpoint(id)
            .map_err(|_| TransferError::Storage)?;
        let returning = match &known {
            Some(here) if here.cancel_reason.as_deref() == Some(MOVED) => true,
            Some(_) => return Ok(()),
            None => false,
        };
        let mut record = run.record.clone();
        record.spec.workspace_id = Some(workspace.to_owned());
        record.spec.user_email = owner.map(str::to_owned);
        record.succeed_to(known.as_ref());
        let mut history = run.history.clone();
        history["workspace_id"] = json!(workspace);
        history["user_email"] = json!(owner);
        if returning {
            let same_workspace = self.store.get_workflow_run(id, workspace);
            same_workspace.map_err(|()| TransferError::Missing)?;
        } else if !self.store.adopt_workflow_run(history) {
            return Err(TransferError::Storage);
        }
        save(&self.store, &mut record).map_err(|_| TransferError::Storage)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::governance::workflow_designer::durable_runs::{control, inspect, start_run, Action};
    use lattice_auth::{AuthConfig, AuthState};

    fn designer(dir: &std::path::Path) -> WorkflowDesignerState {
        WorkflowDesignerState::new(AuthState::new(AuthConfig::default()), dir)
    }

    fn started(designer: &WorkflowDesignerState) -> String {
        let workflow = json!({"id": "wf", "name": "Report", "nodes": [
            {"id": "start", "type": "trigger", "next": "first"},
            {"id": "first", "type": "notification", "next": "second"},
            {"id": "second", "type": "notification", "config": {"requires_approval": true}},
        ]});
        let run = start_run(
            &designer.store,
            &workflow,
            "personal",
            Some("a@x"),
            json!({"subject": "tea"}),
            None,
            None,
        );
        run["id"].as_str().unwrap().to_owned()
    }

    fn approve(designer: &WorkflowDesignerState, id: &str, by: &str) -> Result<Value, ()> {
        let store = &designer.store;
        let asked = control(store, id, Action::Challenge("second"), None).map_err(|_| ())?;
        let token = asked["approval_token"].as_str().unwrap();
        control(store, id, Action::Approve("second", token, by), None).map_err(|_| ())
    }

    #[test]
    fn a_run_goes_on_elsewhere_and_no_step_happens_twice() {
        let (here, there) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let (one, two) = (designer(here.path()), designer(there.path()));
        let id = started(&one);
        assert_eq!(one.waiting_runs("personal")[0]["id"], id);
        let before = inspect(&one.store, &id).unwrap();
        assert_eq!(before.idempotency_ledger.len(), 2);
        let moved = one.take_run(&id, "personal").unwrap().to_bytes().unwrap();
        assert!(one.waiting_runs("personal").is_empty());
        assert!(approve(&one, &id, "a@x").is_err());
        assert_eq!(
            one.take_run(&id, "personal").err(),
            Some(TransferError::NotWaiting)
        );
        let moved = MovedRun::from_bytes(&moved).unwrap();
        two.place_run(&moved, "work", Some("b@y")).unwrap();
        two.place_run(&moved, "work", Some("b@y")).unwrap();
        assert_eq!(two.store.list_workflow_runs(None, 300, "work").len(), 1);
        approve(&two, &id, "b@y").unwrap();
        two.place_run(&moved, "work", Some("b@y")).unwrap();
        let after = inspect(&two.store, &id).unwrap();
        assert_eq!(after.status, WorkflowStatus::Completed);
        assert_eq!(after.idempotency_ledger.len(), 3);
        assert_eq!(after.steps["first"].attempts, 1);
        for (key, receipt) in &before.idempotency_ledger {
            assert_eq!(after.idempotency_ledger[key], *receipt);
        }
    }

    #[test]
    fn a_refused_run_comes_back_and_a_changed_one_is_refused() {
        let here = tempfile::tempdir().unwrap();
        let one = designer(here.path());
        let id = started(&one);
        assert_eq!(
            one.take_run(&id, "other").err(),
            Some(TransferError::Missing)
        );
        let moved = one.take_run(&id, "personal").unwrap();
        one.put_back(&moved).unwrap();
        assert_eq!(one.put_back(&moved), Err(TransferError::NotWaiting));
        assert_eq!(one.waiting_runs("personal").len(), 1);
        let bytes = String::from_utf8(moved.to_bytes().unwrap()).unwrap();
        for (from, to) in [
            (
                "\"goal\":\"Report\",\"from_model\"",
                "\"goal\":\"Other\",\"from_model\"",
            ),
            (
                "\"idempotency_ledger\":{",
                "\"idempotency_ledger\":{},\"other\":{",
            ),
            ("lattice.workflow.handoff.v1", "lattice.workflow.handoff.v0"),
        ] {
            let changed = bytes.replacen(from, to, 1);
            assert_ne!(changed, bytes, "{from}");
            let refused = MovedRun::from_bytes(changed.as_bytes()).err();
            assert_eq!(refused, Some(TransferError::NotGenuine), "{from}");
        }
        approve(&one, &id, "a@x").unwrap();
        assert_eq!(
            one.take_run(&id, "personal").err(),
            Some(TransferError::NotWaiting)
        );
    }
}

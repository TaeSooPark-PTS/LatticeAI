//! Taking a workspace out of the saved state for good.

use std::collections::BTreeSet;

use lattice_base::store::erase::Marks;
use serde_json::{json, Value};

use super::constants::DEFAULT_WORKSPACE_ID;
use super::store::{StoreError, WorkspaceOsStore};

/// The ids that were erased. A new workspace never gets one of them.
const ERASED: &str = "erased_workspaces";

pub(super) fn erased_ids(state: &Value) -> Vec<String> {
    let ids = state[ERASED].as_array().into_iter().flatten();
    ids.filter_map(|id| id.as_str().map(str::to_owned))
        .collect()
}

fn own<'a>(state: &'a Value, list: &str, workspace: &'a str) -> impl Iterator<Item = &'a Value> {
    let items = state[list].as_array().into_iter().flatten();
    items.filter(move |item| item["workspace_id"] == workspace)
}

/// The runs of a workspace, by which their traces elsewhere are found.
fn runs_of(state: &Value, workspace: &str) -> BTreeSet<String> {
    ["agent_runs", "workflow_runs", "handoffs", "traces"]
        .into_iter()
        .flat_map(|list| own(state, list, workspace))
        .flat_map(|item| [&item["id"], &item["run_id"]])
        .filter_map(|id| id.as_str().map(str::to_owned))
        .collect()
}

impl WorkspaceOsStore {
    /// Whether there is a workspace with this id that can be erased.
    pub fn can_erase(&self, workspace: &str) -> Result<(), StoreError> {
        if workspace == DEFAULT_WORKSPACE_ID {
            return Err(StoreError::Value(
                "the personal workspace cannot be erased".into(),
            ));
        }
        if self.load_state()["workspaces"].get(workspace).is_none() {
            return Err(StoreError::NotFound(workspace.to_owned()));
        }
        Ok(())
    }

    /// Takes the workspace and all that names it out of the state, and says what named it.
    /// `marks` holds what is known of it already. It can be run again.
    pub fn erase_workspace(&self, mut marks: Marks) -> Result<Marks, StoreError> {
        self.mutate_access(|state| {
            marks.runs.extend(runs_of(state, &marks.workspace));
            marks.learn(state);
            let mut ids = erased_ids(state);
            if !ids.contains(&marks.workspace) {
                ids.push(marks.workspace.clone());
            }
            marks.prune(state);
            state[ERASED] = json!(ids);
            if state["active_workspace"] == marks.workspace.as_str() {
                state["active_workspace"] = json!(DEFAULT_WORKSPACE_ID);
            }
            Ok(marks)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::workspace::orgs::create_organization_workspace;

    #[test]
    fn an_erased_workspace_leaves_the_state_and_its_id_is_not_used_again() {
        let dir = tempfile::tempdir().unwrap();
        let store = WorkspaceOsStore::open(dir.path());
        let made = create_organization_workspace(&store, "Alkanet", None, None).unwrap();
        let id = made["workspace_id"].as_str().unwrap().to_owned();
        store
            .mutate(|state| {
                state["active_workspace"] = json!(id);
                state["agent_runs"] = json!([
                    {"id": "agent-run-1", "workspace_id": id, "input": "about alkanet"},
                    {"id": "agent-run-2", "workspace_id": "personal"},
                ]);
                Ok(())
            })
            .unwrap();
        store.can_erase(&id).unwrap();
        let marks = store.erase_workspace(Marks::of(&id)).unwrap();
        assert_eq!(marks.runs, BTreeSet::from(["agent-run-1".to_owned()]));

        let state = store.load_state();
        assert_eq!(state["active_workspace"], "personal");
        assert_eq!(state["agent_runs"].as_array().unwrap().len(), 1);
        assert!(!state.to_string().contains("about alkanet"));
        assert_eq!(store.can_erase(&id), Err(StoreError::NotFound(id.clone())));
        assert!(matches!(
            store.can_erase("personal"),
            Err(StoreError::Value(_))
        ));
        let again = create_organization_workspace(&store, "Alkanet", None, None).unwrap();
        assert_ne!(again["workspace_id"], id.as_str());
    }
}

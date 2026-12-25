//! Which workspaces were erased, and what is left to do.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};

use lattice_base::store::erase::Marks;
use lattice_base::store::tables::state_files;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Erasure {
    pub workspace_id: String,
    pub asked_at: String,
    /// Whether the backups and exports go too.
    pub remove_copies: bool,
    /// By what the workspace is known elsewhere, until everything is gone.
    pub marks: Known,
    /// What the last try could not do.
    pub problem: Option<String>,
    pub finished_at: Option<String>,
    /// Copies that were there when it finished, below the data folder. They still hold the
    /// workspace.
    pub copies: Vec<String>,
    pub snapshots: Vec<String>,
    /// Backups that could not be deleted or looked for, because their drive was not connected.
    pub out_of_reach: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Known {
    runs: Vec<String>,
    conversations: Vec<String>,
    items: BTreeMap<String, BTreeSet<String>>,
}

impl Erasure {
    pub fn marks(&self) -> Marks {
        Marks {
            workspace: self.workspace_id.clone(),
            runs: self.marks.runs.iter().cloned().collect(),
            conversations: self.marks.conversations.iter().cloned().collect(),
            items: self.marks.items.clone(),
        }
    }

    pub fn know(&mut self, marks: Marks) {
        self.marks = Known {
            runs: marks.runs.into_iter().collect(),
            conversations: marks.conversations.into_iter().collect(),
            items: marks.items,
        };
    }

    pub fn waits(&self) -> bool {
        self.finished_at.is_none()
    }
}

fn path(root: &Path) -> PathBuf {
    root.join(state_files::ERASURES)
}

/// Every erasure of this data folder, the oldest first.
pub fn read(root: &Path) -> Result<Vec<Erasure>, String> {
    match lattice_vault::files::read(path(root)) {
        Ok(bytes) => serde_json::from_slice(&bytes)
            .map_err(|error| format!("{}: {error}", state_files::ERASURES)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(error) => Err(format!("{}: {error}", state_files::ERASURES)),
    }
}

/// Changes the entry of a workspace, which is made when it is missing.
pub fn change(
    root: &Path,
    workspace: &str,
    change: impl FnOnce(&mut Erasure),
) -> Result<Erasure, String> {
    static TURN: Mutex<()> = Mutex::new(());
    let _turn = TURN.lock().unwrap_or_else(PoisonError::into_inner);
    let mut all = read(root)?;
    let place = match all.iter().position(|one| one.workspace_id == workspace) {
        Some(place) => place,
        None => {
            all.push(Erasure {
                workspace_id: workspace.to_owned(),
                ..Erasure::default()
            });
            all.len() - 1
        }
    };
    change(&mut all[place]);
    let changed = all[place].clone();
    let text = serde_json::to_string(&all).map_err(|error| error.to_string())?;
    lattice_auth::atomic::try_write_text(&path(root), &text).map_err(|error| error.to_string())?;
    Ok(changed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_entry_is_made_once_and_kept() {
        let folder = tempfile::tempdir().unwrap();
        let root = folder.path();
        assert_eq!(read(root).unwrap(), Vec::new());
        let mut marks = Marks::of("team");
        marks.runs.insert("run-1".into());
        marks
            .items
            .insert("snapshot_id".into(), ["shot-1".into()].into());
        change(root, "team", |entry| entry.know(marks.clone())).unwrap();
        let ended = change(root, "team", |entry| {
            entry.finished_at = Some("now".into());
        })
        .unwrap();
        assert!(!ended.waits());
        assert_eq!(ended.marks(), marks);
        assert_eq!(read(root).unwrap(), vec![ended]);

        std::fs::write(path(root), "{").unwrap();
        assert!(change(root, "team", |_| ()).is_err());
    }
}

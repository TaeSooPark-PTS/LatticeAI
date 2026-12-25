//! Erasing a workspace for good, from the running application and, at the next start, from every
//! file of the protected data folder.
//!
//! While the application runs, the rows and files of the workspace are deleted and its own keys
//! are destroyed. Stores that are open keep parts in memory and in unused pages, so the next start
//! looks through everything again before any store opens and rewrites every file with a new key.

pub mod journal;
mod sweep;

use std::path::Path;
use std::sync::Arc;

use axum::extract::State;
use axum::http::StatusCode;
use axum::Json;
use lattice_base::pytime::now_iso;
use lattice_base::runtime::epoch::workspace_tag;
use lattice_base::store::erase::Marks;
use lattice_base::store::tables::GRAPH_DB;
use lattice_base::store::Store;
use lattice_graph_store::graph_write::GraphWriter;
use lattice_harness::kv_store::key_scope;
use lattice_platform::review_queue::GovernanceState;
use lattice_platform::workspace::store::{StoreError, WorkspaceOsStore};
use lattice_platform_agent::governance::erasure::Gone;
use lattice_vault::{Intent, Vault};
use serde::Deserialize;
use serde_json::{json, Value};

use self::journal::Erasure;
use self::sweep::Sweep;
use super::{
    backups, blocking, no_restore_waits, opened, record, start, with_code, Admin, Answer, Api,
    Failure, VaultState,
};
use crate::gateway::kept_prompts::KeptPrompts;
use crate::gateway::onedoor::{erase_kept, BLOB_DIR};

/// A run that was cut off is taken back from these rows, also when its workspace is going.
const KEPT_WHILE_RUNNING: &[&str] = &["action_recovery_runs"];

/// The open stores that hold something of a workspace.
pub struct Stores {
    pub graph: GraphWriter,
    pub state: Arc<WorkspaceOsStore>,
    pub governance: GovernanceState,
    pub kept_prompts: KeptPrompts,
}

fn conflict(why: &str) -> Failure {
    Failure(StatusCode::CONFLICT, why.into())
}

/// A backup taken now would keep what the next start is going to delete.
pub(super) fn no_erasure_waits(root: &Path) -> Result<(), Failure> {
    let waits = journal::read(root)?.iter().any(Erasure::waits);
    if waits && opened(root)?.intent() != Intent::Protect {
        return Err(conflict("a workspace is being erased; restart first"));
    }
    Ok(())
}

fn describe(root: &Path, stores: &Stores) -> Result<Value, Failure> {
    let vault = start::opened(root);
    let present = vault
        .as_ref()
        .and_then(|vault| backups::snapshot_ids(root, vault).ok())
        .unwrap_or_default();
    let erasures: Vec<Value> = journal::read(root)?
        .iter()
        .map(|entry| {
            let files = entry.copies.iter().filter(|name| root.join(name).exists());
            let snapshots = entry.snapshots.iter().filter(|id| present.contains(id));
            let copies = files.count() + snapshots.count();
            let state = match (entry.waits(), &entry.problem) {
                (true, Some(_)) => "problem",
                (true, None) => "waits_for_restart",
                (false, _) if copies > 0 => "copies_remain",
                (false, _) => "complete",
            };
            json!({
                "workspace_id": entry.workspace_id, "asked_at": entry.asked_at,
                "finished_at": entry.finished_at, "state": state, "copies": copies,
                "problem": entry.problem, "out_of_reach": entry.out_of_reach,
            })
        })
        .collect();
    let state = stores.state.load_state();
    let workspaces: Vec<Value> = state["workspaces"]
        .as_object()
        .into_iter()
        .flatten()
        .filter(|(id, _)| stores.state.can_erase(id).is_ok())
        .map(|(id, workspace)| json!({"id": id, "name": workspace["name"]}))
        .collect();
    Ok(json!({
        "available": vault.is_some_and(|vault| vault.intent() == Intent::Protect)
            && !backups::restore_waits(root),
        "workspaces": workspaces,
        "erasures": erasures,
    }))
}

pub(super) async fn overview(State(state): State<VaultState>, _: Admin) -> Api {
    let stores = Arc::clone(&state.stores);
    blocking(state, move |root| describe(root, &stores).map(Answer)).await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Wanted {
    workspace_id: String,
    /// Deletes every backup and export of the application too, with what they hold of others.
    remove_copies: bool,
}

pub(super) async fn erase(
    State(state): State<VaultState>,
    admin: Admin,
    Json(wanted): Json<Wanted>,
) -> Api {
    let stores = Arc::clone(&state.stores);
    let backups = Arc::clone(&state.backups);
    blocking(state, move |root| {
        let vault = opened(root)?;
        if vault.intent() != Intent::Protect {
            return Err(conflict("an earlier change waits for the next start"));
        }
        no_restore_waits(root)?;
        let id = wanted.workspace_id.as_str();
        may_erase(root, &stores, &wanted)?;
        let claim = backups.claim()?;
        let _folder = claim.folder();
        let fields = [
            ("user_email", admin.0.as_str()),
            ("workspace_id", id),
            (
                "backups",
                if wanted.remove_copies {
                    "deleted"
                } else {
                    "kept"
                },
            ),
        ];
        record(root, "workspace_erased", &fields)?;

        let mut sweep = Sweep::new(root, Marks::of(id));
        sweep.gather();
        let marks = sweep.marks.clone();
        journal::change(root, id, |entry| {
            entry.asked_at = now_iso();
            entry.remove_copies = wanted.remove_copies;
            entry.know(marks);
            (entry.finished_at, entry.problem) = (None, None);
            entry.copies.clear();
            entry.snapshots.clear();
        })?;
        while_running(&mut sweep, &stores);
        let mut scopes = vec![key_scope(workspace_tag(id))];
        let mut out_of_reach = Vec::new();
        if wanted.remove_copies {
            let gone = sweep::delete_copies(root);
            sweep.attempt("copies", gone);
            let gone = claim.erase_all(root);
            out_of_reach = sweep.attempt("backups", gone).unwrap_or_default();
            scopes.push(lattice_sync::capsule::SCOPE.to_owned());
        }
        let scopes: Vec<&str> = scopes.iter().map(String::as_str).collect();
        let code = vault.destroy_scopes(&scopes, &now_iso())?;
        vault.begin_key_change()?;
        if wanted.remove_copies {
            let made = claim.start_over(root, &vault);
            sweep.attempt("backups", made);
        } else {
            backups::keys_changed(root);
        }
        start::look_again(root);
        let Sweep {
            marks, problems, ..
        } = sweep;
        for problem in &problems {
            tracing::warn!("a part of the workspace waits for the next start: {problem}");
        }
        // WHY: the code must reach the person even if this fails, because the old one is dead.
        if let Err(error) = journal::change(root, id, |entry| {
            entry.know(marks);
            entry.out_of_reach = out_of_reach;
        }) {
            tracing::error!("the erasure was not noted: {error}");
        }
        let mut answer = with_code(root, &code)?;
        answer.0["erase"] = describe(root, &stores)?;
        Ok(answer)
    })
    .await
}

fn may_erase(root: &Path, stores: &Stores, wanted: &Wanted) -> Result<(), Failure> {
    let id = wanted.workspace_id.as_str();
    let earlier = journal::read(root)?
        .into_iter()
        .find(|entry| entry.workspace_id == id);
    match (earlier, stores.state.can_erase(id)) {
        (_, Ok(())) => Ok(()),
        (Some(earlier), Err(_)) if earlier.waits() || wanted.remove_copies => Ok(()),
        (Some(_), Err(_)) => Err(conflict("this workspace is erased already")),
        (None, Err(StoreError::NotFound(_))) => Err(Failure(
            StatusCode::NOT_FOUND,
            "there is no such workspace".into(),
        )),
        (None, Err(error)) => Err(Failure(StatusCode::UNPROCESSABLE_ENTITY, error.to_string())),
    }
}

/// Deletes through the open stores. Their files are looked through again at the next start.
fn while_running(sweep: &mut Sweep<'_>, stores: &Stores) {
    let id = sweep.marks.workspace.clone();
    let root = sweep.root();
    let forgotten = lattice_ingest::local_files_api::forget_watches(root, &id);
    sweep.attempt("watched folders", forgotten);
    state(sweep, &stores.state);
    erase_kept(&stores.governance, Gone::Workspace(&id));
    stores.kept_prompts.forget_workspace(&id);
    graph(sweep, &stores.graph);
    sweep.databases(KEPT_WHILE_RUNNING);
    sweep.memories();
    sweep.records();
}

fn state(sweep: &mut Sweep<'_>, store: &WorkspaceOsStore) {
    let gone = store.erase_workspace(sweep.marks.clone());
    if let Some(marks) = sweep.attempt("workspaces", gone) {
        sweep.marks = marks;
    }
}

fn graph(sweep: &mut Sweep<'_>, graph: &GraphWriter) {
    let gone = graph.erase_workspace(&sweep.marks.workspace);
    if let Some(gone) = sweep.attempt("graph", gone) {
        sweep.marks.conversations.extend(gone.conversations);
    }
}

fn open_graph(root: &Path) -> Result<Option<GraphWriter>, String> {
    let path = root.join(GRAPH_DB);
    if !path.exists() {
        return Ok(None);
    }
    Store::open(&path)
        .and_then(|store| GraphWriter::open(Arc::new(store), root.join(BLOB_DIR)))
        .map(Some)
        .map_err(|error| error.to_string())
}

/// How much of the workspace is still found.
fn left(root: &Path, workspace: &str) -> Result<usize, String> {
    let rows = sweep::left(root, workspace).map_err(|error| error.to_string())?;
    let nodes = match open_graph(root)? {
        Some(graph) => graph
            .workspace_left(workspace)
            .map_err(|error| error.to_string())?,
        None => 0,
    };
    let known = WorkspaceOsStore::open(root).load_state()["workspaces"]
        .get(workspace)
        .is_some();
    Ok(rows + nodes + usize::from(known))
}

/// Deletes what is left of erased workspaces, before any store opens. After a restore, `restored`
/// has it look for every one of them, because the backup can be older than the erasure. Says
/// whether the files have to move to a new key now.
pub(super) fn carry_on(vault: &Vault, restored: bool) -> bool {
    let root = vault.root();
    let entries = match journal::read(root) {
        Ok(entries) => entries,
        Err(error) => {
            tracing::error!("the list of erased workspaces cannot be read: {error}");
            return false;
        }
    };
    let mut found = false;
    for entry in entries {
        let id = entry.workspace_id.as_str();
        if !entry.waits() && !restored && left(root, id) == Ok(0) {
            continue;
        }
        found = true;
        let mut sweep = Sweep::new(root, entry.marks());
        sweep.gather();
        state(&mut sweep, &WorkspaceOsStore::open(root));
        let opened = open_graph(root);
        if let Some(Some(open)) = sweep.attempt("graph", opened) {
            graph(&mut sweep, &open);
        }
        sweep.databases(&[]);
        sweep.documents();
        sweep.memories();
        sweep.records();
        sweep.spatial_exports();
        sweep.derived();
        if entry.remove_copies && entry.waits() {
            let gone = sweep::delete_copies(root);
            sweep.attempt("copies", gone);
        }
        let problem = (!sweep.problems.is_empty()).then(|| sweep.problems.join("; "));
        if let Some(problem) = &problem {
            tracing::error!("a workspace was not erased completely: {problem}");
        }
        let marks = sweep.marks;
        let noted = journal::change(root, id, |entry| {
            entry.know(marks);
            entry.finished_at = None;
            entry.problem = problem;
        });
        if let Err(error) = noted {
            tracing::error!("the erasure was not noted: {error}");
        }
    }
    if found && vault.intent() == Intent::Protect {
        if let Err(error) = vault.begin_key_change() {
            tracing::error!("the files keep their key: {error}");
        }
    }
    found
}

/// Ends the erasures of which nothing is found any more, once every file has its new key.
pub(super) fn conclude(vault: &Vault) {
    let root = vault.root();
    let waiting = match journal::read(root) {
        Ok(entries) => entries.into_iter().filter(Erasure::waits),
        Err(_) => return,
    };
    let moved = start::problem(root);
    for entry in waiting {
        let id = entry.workspace_id.as_str();
        let problem = entry.problem.or_else(|| moved.clone()).or_else(|| {
            if vault.intent() != Intent::Protect {
                return Some("the files still have the old key".into());
            }
            match left(root, id) {
                Ok(0) => None,
                Ok(parts) => Some(format!("{parts} parts of it are still there")),
                Err(error) => Some(error),
            }
        });
        let ended = match problem {
            Some(problem) => journal::change(root, id, |entry| entry.problem = Some(problem)),
            None => end(vault, id),
        };
        if let Err(error) = ended {
            tracing::error!("the end of an erasure was not noted: {error}");
        }
    }
}

fn end(vault: &Vault, id: &str) -> Result<Erasure, String> {
    let root = vault.root();
    let copies = sweep::copies(root).map_err(|error| error.to_string())?;
    let snapshots = backups::snapshot_ids(root, vault);
    let ended = journal::change(root, id, |entry| {
        entry.know(Marks::default());
        entry.finished_at = Some(now_iso());
        entry.copies = copies;
        match snapshots {
            Ok(snapshots) => entry.snapshots = snapshots,
            Err(error) => entry.out_of_reach.push(error.to_string()),
        }
    })?;
    tracing::info!("nothing of an erased workspace is left in use");
    Ok(ended)
}

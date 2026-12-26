//! Putting a staged restore in the place of the data folder's files, while nothing is open.
//!
//! The state file names the step that is running. Each step can be run again from its start, so a
//! crash at any moment is finished by the next start.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

use lattice_base::store::sealed::databases;
use lattice_base::store::tables::state_files;
use lattice_vault::{files, sealed};
use serde::{Deserialize, Serialize};

use super::restore::kept_beside;
use super::snapshot::covered;
use super::{
    failed, private_folder, remove_file, remove_folder, sync_folder, to_json, Capsule,
    CapsuleError, Kind, Result, Summary, Taken,
};

/// The folder of a restore that waits, inside the data folder.
pub const STAGE: &str = "capsule_restore";

pub(super) const NEW: &str = "data";
const OLD: &str = "old";
const STATE: &str = "state.json";

/// What was computed from the old content, or belongs to a session of it.
const DERIVED: &[&str] = &["ann", "kv_cache"];

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Step {
    Ready,
    /// The files in use are being moved away.
    Clearing,
    /// The restored files are being moved in.
    Filling,
}

/// A restore that the next start carries out.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Waiting {
    step: Step,
    pub snapshot: String,
    pub taken_at: String,
    pub bytes: u64,
    /// The snapshot of what the restore replaces.
    pub safety: Option<String>,
}

impl Waiting {
    pub(super) fn ready(summary: &Summary) -> Self {
        Self {
            step: Step::Ready,
            snapshot: summary.id.clone(),
            taken_at: summary.taken_at.clone(),
            bytes: summary.bytes,
            safety: None,
        }
    }
}

/// What a finished restore did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Placed {
    pub snapshot: String,
    pub taken_at: String,
    /// The snapshot that brings back what was there before, unless there was nothing.
    pub safety: Option<String>,
}

fn state_path(root: &Path) -> PathBuf {
    root.join(STAGE).join(STATE)
}

/// The restore that waits for the next start.
pub fn waiting(root: &Path) -> Result<Option<Waiting>> {
    let path = state_path(root);
    match std::fs::read(&path) {
        Ok(bytes) => serde_json::from_slice(&bytes)
            .map(Some)
            .map_err(|error| CapsuleError::Damaged(format!("{STATE}: {error}"))),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(failed("read", &path)(error)),
    }
}

pub(super) fn set_waiting(root: &Path, waiting: &Waiting) -> Result<()> {
    sealed::replace(&state_path(root), &to_json(waiting)?)?;
    sync_folder(&root.join(STAGE))
}

pub(super) fn is_placing(root: &Path) -> Result<bool> {
    Ok(waiting(root)?.is_some_and(|waiting| waiting.step != Step::Ready))
}

/// Calls off a restore that waits. Returns whether there was one.
pub fn withdraw(root: &Path) -> Result<bool> {
    let found = waiting(root)?;
    if found
        .as_ref()
        .is_some_and(|found| found.step != Step::Ready)
    {
        return Err(CapsuleError::Refused(
            "the restore has begun; restart the application to finish it".into(),
        ));
    }
    remove_file(&state_path(root))?;
    remove_folder(&root.join(STAGE))?;
    Ok(found.is_some())
}

#[cfg(test)]
thread_local! {
    static MOVES_LEFT: std::cell::Cell<i64> = const { std::cell::Cell::new(-1) };
}

/// Has a restore of this thread end after `moves` files, as a crash would.
#[cfg(test)]
pub(super) fn cut_after(moves: i64) {
    MOVES_LEFT.set(moves);
}

fn move_file(from: &Path, to: &Path) -> Result<()> {
    #[cfg(test)]
    match MOVES_LEFT.get() {
        0 => return Err(CapsuleError::Stopped),
        left => MOVES_LEFT.set(left - 1),
    }
    if let Some(folder) = to.parent() {
        private_folder(folder)?;
    }
    std::fs::rename(from, to).map_err(failed("move", from))
}

fn with_suffix(path: &Path, suffix: &str) -> PathBuf {
    let mut name = OsString::from(path);
    name.push(suffix);
    name.into()
}

/// Moves everything that a backup covers out of the way, with the logs of its databases.
fn clear(root: &Path, new: &Path, id: &str) -> Result<()> {
    let old = root.join(STAGE).join(OLD);
    let (stores, others) = covered(root)?;
    // WHY: a log goes before its database, or a crash in between leaves a log without one.
    let logs = stores.iter().flat_map(|store| {
        ["-shm", "-wal", "-journal"].map(|suffix| (store, with_suffix(store, suffix)))
    });
    let all = logs
        .chain(stores.iter().map(|store| (store, store.clone())))
        .chain(others.iter().map(|file| (file, file.clone())));
    for (owner, relative) in all {
        let live = root.join(&relative);
        let stays = kept_beside(owner, id).is_some() || is_earlier_record(owner);
        if stays || !live.exists() {
            continue;
        }
        move_file(&live, &old.join(&relative))?;
    }
    if new.exists() {
        Ok(())
    } else {
        Err(CapsuleError::Damaged("the restored files are gone".into()))
    }
}

/// A record that an earlier restore put beside the one in use.
fn is_earlier_record(relative: &Path) -> bool {
    relative.to_str().is_some_and(|name| {
        name.strip_prefix(state_files::AUDIT_LOG)
            .is_some_and(|rest| rest.starts_with(".restored-"))
    })
}

fn fill(root: &Path, new: &Path, id: &str) -> Result<()> {
    let mut staged = Vec::new();
    collect(new, &mut staged)?;
    for path in staged {
        let Ok(relative) = path.strip_prefix(new) else {
            continue;
        };
        let place = kept_beside(relative, id)
            .filter(|_| root.join(relative).exists())
            .unwrap_or_else(|| relative.to_path_buf());
        move_file(&path, &root.join(place))?;
    }
    for folder in [root.to_path_buf(), root.join("packs"), root.join("backups")] {
        if folder.exists() {
            sync_folder(&folder)?;
        }
    }
    Ok(())
}

fn collect(folder: &Path, found: &mut Vec<PathBuf>) -> Result<()> {
    if !folder.exists() {
        return Ok(());
    }
    for entry in std::fs::read_dir(folder).map_err(failed("read", folder))? {
        let entry = entry.map_err(failed("read", folder))?;
        if entry.file_type().map_err(failed("read", folder))?.is_dir() {
            collect(&entry.path(), found)?;
        } else {
            found.push(entry.path());
        }
    }
    Ok(())
}

/// Deletes what was computed from the content that is gone, and signs everybody out.
fn drop_derived(root: &Path) -> Result<()> {
    for folder in DERIVED {
        remove_folder(&root.join(folder))?;
    }
    for suffix in ["", "-wal", "-shm", "-journal"] {
        let cache = root.join(state_files::ANSWER_CACHE);
        remove_file(&with_suffix(&cache, suffix))?;
    }
    remove_file(&root.join(state_files::SESSIONS))
}

fn has_content(root: &Path) -> Result<bool> {
    let content = files::content_files(root).map_err(failed("read", root))?;
    Ok(!content.is_empty() || !databases(root)?.is_empty())
}

/// Carries out the restore that waits in `root`, before any store of it opens.
///
/// What it replaces is first backed up into `folder`. When that fails nothing is replaced.
/// `now` is the time as text and in seconds.
pub fn place(root: &Path, folder: &Path, now: (&str, i64)) -> Result<Option<Placed>> {
    let stage = root.join(STAGE);
    let Some(mut waiting) = waiting(root)? else {
        // WHY: without its state file this is what an interrupted read left behind.
        remove_folder(&stage)?;
        return Ok(None);
    };
    let new = stage.join(NEW);
    if waiting.step == Step::Ready {
        if has_content(root)? {
            let vault = super::vault_at(root)?;
            let taken = Taken {
                kind: Kind::BeforeRestore,
                note: "",
                at: now.0,
                unix: now.1,
            };
            let mut capsule = Capsule::open(folder, &vault, now.0)?;
            let safety = capsule.take(root, &taken, &mut |_| true)?;
            waiting.safety = Some(safety.id);
        }
        waiting.step = Step::Clearing;
        set_waiting(root, &waiting)?;
    }
    if waiting.step == Step::Clearing {
        clear(root, &new, &waiting.snapshot)?;
        waiting.step = Step::Filling;
        set_waiting(root, &waiting)?;
    }
    fill(root, &new, &waiting.snapshot)?;
    drop_derived(root)?;
    remove_folder(&stage.join(OLD))?;
    remove_folder(&new)?;
    remove_file(&state_path(root))?;
    remove_folder(&stage)?;
    Ok(Some(Placed {
        snapshot: waiting.snapshot,
        taken_at: waiting.taken_at,
        safety: waiting.safety,
    }))
}

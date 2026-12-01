use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use lattice_harness_api::code::{Patch, PatchApplier, PatchOutcome, PatchSet};
use lattice_harness_api::ids::{RunId, SnapshotId};
use lattice_harness_api::{BoxFuture, HarnessError, HarnessResult};

use crate::config::SandboxConfig;
use crate::fsutil::{
    atomic_write, blocking, canonical_dir, file_mode, is_binary, relative_to, resolve_in_root,
    storage,
};
use crate::snapshot::SnapshotStore;
use crate::unified_diff::{self, FilePatch};

#[derive(Debug, Clone)]
pub struct FsPatchApplier {
    store: Arc<SnapshotStore>,
}

impl FsPatchApplier {
    pub fn new(config: &SandboxConfig) -> Self {
        Self {
            store: Arc::new(SnapshotStore::new(config.snapshots_dir())),
        }
    }
}

enum Planned {
    SearchReplace {
        path: PathBuf,
        search: String,
        replace: String,
        expected: u32,
    },
    Diff {
        path: PathBuf,
        patch: FilePatch,
    },
    Create {
        path: PathBuf,
        content: String,
    },
    Delete {
        path: PathBuf,
    },
}

impl Planned {
    fn path(&self) -> &Path {
        match self {
            Self::SearchReplace { path, .. }
            | Self::Diff { path, .. }
            | Self::Create { path, .. }
            | Self::Delete { path } => path,
        }
    }
}

struct Staged {
    original: Option<String>,
    current: Option<String>,
    mode: u32,
}

fn plan(root: &Path, patches: &[Patch]) -> HarnessResult<Vec<Planned>> {
    let mut planned = Vec::new();
    for patch in patches {
        match patch {
            Patch::SearchReplace {
                path,
                search,
                replace,
                expected_occurrences,
            } => {
                if search.is_empty() {
                    return Err(HarnessError::invalid(format!("{path}: empty search text")));
                }
                if *expected_occurrences == 0 {
                    return Err(HarnessError::invalid(format!(
                        "{path}: expected_occurrences must be at least 1"
                    )));
                }
                planned.push(Planned::SearchReplace {
                    path: resolve_in_root(root, path)?,
                    search: search.clone(),
                    replace: replace.clone(),
                    expected: *expected_occurrences,
                });
            }
            Patch::UnifiedDiff { diff } => {
                for file in unified_diff::parse(diff)? {
                    let path = resolve_in_root(root, file.target()?)?;
                    planned.push(Planned::Diff { path, patch: file });
                }
            }
            Patch::CreateFile { path, content } => {
                if content.contains('\0') {
                    return Err(HarnessError::invalid(format!(
                        "{path}: binary content is refused"
                    )));
                }
                planned.push(Planned::Create {
                    path: resolve_in_root(root, path)?,
                    content: content.clone(),
                });
            }
            Patch::DeleteFile { path } => planned.push(Planned::Delete {
                path: resolve_in_root(root, path)?,
            }),
        }
    }
    Ok(planned)
}

fn load(root: &Path, path: &Path) -> HarnessResult<Staged> {
    let rel = relative_to(root, path);
    match fs::symlink_metadata(path) {
        Ok(meta) if meta.is_file() => {
            let bytes = fs::read(path).map_err(|e| storage(&format!("read {rel}"), e))?;
            if is_binary(&bytes) {
                return Err(HarnessError::invalid(format!(
                    "{rel}: binary file refused for patching"
                )));
            }
            let text = String::from_utf8(bytes).map_err(|e| storage(&rel, e))?;
            Ok(Staged {
                original: Some(text.clone()),
                current: Some(text),
                mode: file_mode(path).unwrap_or(0o644),
            })
        }
        Ok(_) => Err(HarnessError::invalid(format!(
            "{rel} is not a regular file"
        ))),
        Err(_) => Ok(Staged {
            original: None,
            current: None,
            mode: 0o644,
        }),
    }
}

fn search_replace(
    rel: &str,
    text: &str,
    search: &str,
    replace: &str,
    expected: u32,
) -> HarnessResult<String> {
    let crlf = text.contains("\r\n");
    let (search, replace) = if crlf && !search.contains('\r') {
        (search.replace('\n', "\r\n"), replace.replace('\n', "\r\n"))
    } else {
        (search.to_string(), replace.to_string())
    };
    let found = text.matches(search.as_str()).count();
    if found != expected as usize {
        return Err(HarnessError::invalid(format!(
            "{rel}: search text occurs {found} times, expected exactly {expected}"
        )));
    }
    Ok(text.replace(search.as_str(), &replace))
}

fn stage(root: &Path, planned: &[Planned]) -> HarnessResult<(BTreeMap<PathBuf, Staged>, u32)> {
    let mut staged: BTreeMap<PathBuf, Staged> = BTreeMap::new();
    let mut hunks = 0u32;
    for step in planned {
        let path = step.path().to_path_buf();
        if !staged.contains_key(&path) {
            staged.insert(path.clone(), load(root, &path)?);
        }
        let rel = relative_to(root, &path);
        let entry = staged
            .get_mut(&path)
            .ok_or_else(|| HarnessError::internal("staged entry vanished"))?;
        match step {
            Planned::SearchReplace {
                search,
                replace,
                expected,
                ..
            } => {
                let text = entry
                    .current
                    .as_deref()
                    .ok_or_else(|| HarnessError::not_found(rel.clone()))?;
                entry.current = Some(search_replace(&rel, text, search, replace, *expected)?);
                hunks += 1;
            }
            Planned::Diff { patch, .. } => {
                entry.current = unified_diff::apply(entry.current.as_deref(), patch)?;
                hunks += patch.hunks.len() as u32;
            }
            Planned::Create { content, .. } => {
                if entry.current.is_some() {
                    return Err(HarnessError::invalid(format!("{rel} already exists")));
                }
                entry.current = Some(content.clone());
                hunks += 1;
            }
            Planned::Delete { .. } => {
                if entry.current.is_none() {
                    return Err(HarnessError::not_found(rel));
                }
                entry.current = None;
                hunks += 1;
            }
        }
    }
    Ok((staged, hunks))
}

fn commit(staged: &BTreeMap<PathBuf, Staged>) -> HarnessResult<()> {
    for (path, entry) in staged {
        if entry.original == entry.current {
            continue;
        }
        match &entry.current {
            Some(text) => {
                if let Some(parent) = path.parent() {
                    fs::create_dir_all(parent).map_err(|e| storage("create parent", e))?;
                }
                atomic_write(path, text.as_bytes(), entry.mode)?;
            }
            None => fs::remove_file(path).map_err(|e| storage("delete file", e))?,
        }
    }
    Ok(())
}

fn apply_set(store: &SnapshotStore, set: &PatchSet) -> HarnessResult<PatchOutcome> {
    if set.patches.is_empty() {
        return Err(HarnessError::invalid("patch set is empty"));
    }
    let root = canonical_dir(&set.root)?;
    let planned = plan(&root, &set.patches)?;
    let touched: Vec<String> = planned
        .iter()
        .map(|p| relative_to(&root, p.path()))
        .collect();
    let snapshot = store.take(&set.run_id, &set.root, &touched)?;
    let (staged, hunks_applied) = stage(&root, &planned)?;
    if let Err(error) = commit(&staged) {
        return match store.restore(&snapshot) {
            Ok(()) => Err(error),
            Err(restore) => Err(HarnessError::internal(format!(
                "{error}; rollback also failed: {restore}"
            ))),
        };
    }
    let files_changed = staged
        .iter()
        .filter(|(_, entry)| entry.original != entry.current)
        .map(|(path, _)| relative_to(&root, path))
        .collect();
    Ok(PatchOutcome {
        snapshot,
        files_changed,
        hunks_applied,
    })
}

impl PatchApplier for FsPatchApplier {
    fn snapshot<'a>(
        &'a self,
        run_id: &'a RunId,
        root: &'a str,
        paths: Vec<String>,
    ) -> BoxFuture<'a, HarnessResult<SnapshotId>> {
        let store = Arc::clone(&self.store);
        let run_id = run_id.clone();
        let root = root.to_string();
        Box::pin(async move { blocking(move || store.take(&run_id, &root, &paths)).await })
    }

    fn apply<'a>(&'a self, set: PatchSet) -> BoxFuture<'a, HarnessResult<PatchOutcome>> {
        let store = Arc::clone(&self.store);
        Box::pin(async move { blocking(move || apply_set(&store, &set)).await })
    }

    fn rollback<'a>(&'a self, snapshot: &'a SnapshotId) -> BoxFuture<'a, HarnessResult<()>> {
        let store = Arc::clone(&self.store);
        let snapshot = snapshot.clone();
        Box::pin(async move { blocking(move || store.restore(&snapshot)).await })
    }
}

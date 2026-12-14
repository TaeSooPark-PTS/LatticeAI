use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use lattice_auth::governance::proposals::{JsonProposalStore, ProposalStore};
use lattice_harness_api::tool::{BranchHandle, BranchSpec, WorkspaceBrancher};
use lattice_harness_api::{BoxFuture, HarnessError, HarnessResult};
use serde::{Deserialize, Serialize};

use crate::adopt::{self, AdoptionReport};
use crate::config::SandboxConfig;
use crate::fsutil::{
    atomic_write, blocking, canonical_dir, ensure_private_dir, lexical_normalize, safe_component,
    sha256_hex, storage,
};

pub const MAX_CANDIDATES: u32 = 16;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct BranchMeta {
    pub id: String,
    pub run_id: String,
    pub index: u32,
    pub label: String,
    pub base_root: String,
    pub files: BTreeMap<String, String>,
}

#[derive(Clone)]
pub struct DirBrancher {
    pub(crate) config: Arc<SandboxConfig>,
    pub(crate) proposals: Arc<dyn ProposalStore>,
}

impl DirBrancher {
    pub fn new(config: SandboxConfig) -> Self {
        let proposals: Arc<dyn ProposalStore> =
            Arc::new(JsonProposalStore::new(config.data_dir.clone()));
        Self::with_proposals(config, proposals)
    }

    pub fn with_proposals(config: SandboxConfig, proposals: Arc<dyn ProposalStore>) -> Self {
        Self {
            config: Arc::new(config),
            proposals,
        }
    }

    pub async fn adopt_report(&self, winner: &BranchHandle) -> HarnessResult<AdoptionReport> {
        let this = self.clone();
        let winner = winner.clone();
        blocking(move || adopt::adopt(&this, &winner)).await
    }
}

pub(crate) fn excluded(config: &SandboxConfig, name: &str) -> bool {
    config.fork_excludes.iter().any(|e| e == name)
}

struct CopyState<'a> {
    config: &'a SandboxConfig,
    base: &'a Path,
    bytes: u64,
    files: BTreeMap<String, String>,
}

fn copy_tree(state: &mut CopyState<'_>, source: &Path, dest: &Path) -> HarnessResult<()> {
    fs::create_dir_all(dest).map_err(|e| storage("create worktree dir", e))?;
    let mut entries: Vec<_> = fs::read_dir(source)
        .map_err(|e| storage(&format!("read {}", source.display()), e))?
        .filter_map(Result::ok)
        .collect();
    entries.sort_by_key(|e| e.file_name());
    for entry in entries {
        let name = entry.file_name();
        if excluded(state.config, &name.to_string_lossy()) {
            continue;
        }
        let from = entry.path();
        let to = dest.join(&name);
        let meta = fs::symlink_metadata(&from).map_err(|e| storage("stat", e))?;
        if meta.is_dir() {
            copy_tree(state, &from, &to)?;
        } else if meta.is_file() {
            state.bytes += meta.len();
            if state.bytes > state.config.max_fork_bytes {
                return Err(HarnessError::BudgetExceeded {
                    budget: "fork_bytes".to_string(),
                    limit: state.config.max_fork_bytes,
                    requested: state.bytes,
                });
            }
            let bytes = fs::read(&from).map_err(|e| storage("read for fork", e))?;
            fs::write(&to, &bytes).map_err(|e| storage("write worktree file", e))?;
            fs::set_permissions(&to, meta.permissions()).map_err(|e| storage("chmod", e))?;
            let rel = crate::fsutil::relative_to(state.base, &from);
            state.files.insert(rel, sha256_hex(&bytes));
        } else if meta.file_type().is_symlink() {
            let target = fs::read_link(&from).map_err(|e| storage("readlink", e))?;
            let inside = target.is_relative()
                && from
                    .parent()
                    .and_then(|parent| lexical_normalize(&parent.join(&target)))
                    .is_some_and(|resolved| resolved.starts_with(state.base));
            if inside {
                #[cfg(unix)]
                std::os::unix::fs::symlink(&target, &to).map_err(|e| storage("symlink", e))?;
                #[cfg(windows)]
                {
                    use std::os::windows::fs::FileTypeExt;
                    if meta.file_type().is_symlink_dir() {
                        std::os::windows::fs::symlink_dir(&target, &to)
                    } else {
                        std::os::windows::fs::symlink_file(&target, &to)
                    }
                    .map_err(|e| storage("symlink", e))?;
                }
            }
        }
    }
    Ok(())
}

fn next_index(run_dir: &Path) -> u32 {
    fs::read_dir(run_dir)
        .map(|entries| {
            entries
                .filter_map(Result::ok)
                .filter_map(|e| e.file_name().to_string_lossy().parse::<u32>().ok())
                .map(|n| n + 1)
                .max()
                .unwrap_or(0)
        })
        .unwrap_or(0)
}

pub(crate) fn meta_path(config: &SandboxConfig, run: &str, index: u32) -> PathBuf {
    config
        .worktrees_dir()
        .join(run)
        .join(format!("{index}.json"))
}

fn fork(config: &SandboxConfig, spec: &BranchSpec) -> HarnessResult<Vec<BranchHandle>> {
    let run = safe_component("run id", spec.run_id.as_str())?;
    if spec.candidates == 0 || spec.candidates > MAX_CANDIDATES {
        return Err(HarnessError::invalid(format!(
            "candidates must be between 1 and {MAX_CANDIDATES}"
        )));
    }
    let base = canonical_dir(&spec.base_root)?;
    let worktrees = config.worktrees_dir();
    ensure_private_dir(&worktrees)?;
    let canonical_worktrees = worktrees
        .canonicalize()
        .map_err(|e| storage("canonicalize worktrees", e))?;
    if canonical_worktrees.starts_with(&base) || base.starts_with(&canonical_worktrees) {
        return Err(HarnessError::denied(
            "fork",
            "the base root and the worktree directory must not contain each other",
        ));
    }
    let run_dir = canonical_worktrees.join(run);
    ensure_private_dir(&run_dir)?;
    let first = next_index(&run_dir);
    let mut handles = Vec::new();
    for offset in 0..spec.candidates {
        let index = first + offset;
        let path = run_dir.join(index.to_string());
        let mut state = CopyState {
            config,
            base: &base,
            bytes: 0,
            files: BTreeMap::new(),
        };
        if let Err(error) = copy_tree(&mut state, &base, &path) {
            let _ = fs::remove_dir_all(&path);
            return Err(error);
        }
        let id = format!("{run}/{index}");
        let meta = BranchMeta {
            id: id.clone(),
            run_id: run.to_string(),
            index,
            label: spec.label.clone(),
            base_root: base.to_string_lossy().into_owned(),
            files: state.files,
        };
        let body = serde_json::to_vec_pretty(&meta)
            .map_err(|e| HarnessError::internal(format!("encode branch meta: {e}")))?;
        atomic_write(&meta_path(config, run, index), &body, 0o600)?;
        handles.push(BranchHandle {
            id,
            path: path.to_string_lossy().into_owned(),
            base_root: meta.base_root,
        });
    }
    Ok(handles)
}

pub(crate) fn locate(
    config: &SandboxConfig,
    handle: &BranchHandle,
) -> HarnessResult<(String, u32, PathBuf)> {
    let (run, index) = handle
        .id
        .split_once('/')
        .ok_or_else(|| HarnessError::invalid(format!("branch id {:?}", handle.id)))?;
    let run = safe_component("run id", run)?.to_string();
    let index: u32 = index
        .parse()
        .map_err(|_| HarnessError::invalid(format!("branch id {:?}", handle.id)))?;
    let worktrees = config
        .worktrees_dir()
        .canonicalize()
        .map_err(|_| HarnessError::not_found("worktree directory"))?;
    let expected = worktrees.join(&run).join(index.to_string());
    let given = lexical_normalize(Path::new(&handle.path))
        .ok_or_else(|| HarnessError::denied("branch path", "path is not normal"))?;
    let given = given.canonicalize().unwrap_or(given);
    if given != expected || !expected.starts_with(&worktrees) {
        return Err(HarnessError::denied(
            format!("branch {}", handle.path),
            "path is not the worktree registered for this branch id",
        ));
    }
    Ok((run, index, expected))
}

pub(crate) fn load_meta(
    config: &SandboxConfig,
    run: &str,
    index: u32,
) -> HarnessResult<BranchMeta> {
    let body = fs::read(meta_path(config, run, index))
        .map_err(|_| HarnessError::not_found(format!("branch {run}/{index}")))?;
    serde_json::from_slice(&body).map_err(|e| storage("decode branch meta", e))
}

fn discard(config: &SandboxConfig, branches: &[BranchHandle]) -> HarnessResult<()> {
    for handle in branches {
        let (run, index, path) = locate(config, handle)?;
        let meta = fs::symlink_metadata(&path);
        if let Ok(meta) = meta {
            if !meta.is_dir() || meta.file_type().is_symlink() {
                return Err(HarnessError::denied(
                    format!("discard {}", handle.path),
                    "worktree is not a plain directory",
                ));
            }
            fs::remove_dir_all(&path).map_err(|e| storage("remove worktree", e))?;
        }
        let _ = fs::remove_file(meta_path(config, &run, index));
        let _ = fs::remove_file(adopt::report_path(config, &run, index));
    }
    Ok(())
}

impl WorkspaceBrancher for DirBrancher {
    fn fork<'a>(&'a self, spec: BranchSpec) -> BoxFuture<'a, HarnessResult<Vec<BranchHandle>>> {
        let config = Arc::clone(&self.config);
        Box::pin(async move { blocking(move || fork(&config, &spec)).await })
    }

    fn adopt<'a>(&'a self, winner: &'a BranchHandle) -> BoxFuture<'a, HarnessResult<()>> {
        Box::pin(async move { self.adopt_report(winner).await.map(|_| ()) })
    }

    fn discard<'a>(&'a self, branches: Vec<BranchHandle>) -> BoxFuture<'a, HarnessResult<()>> {
        let config = Arc::clone(&self.config);
        Box::pin(async move { blocking(move || discard(&config, &branches)).await })
    }
}

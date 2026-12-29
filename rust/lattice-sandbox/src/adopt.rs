use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

use lattice_auth::governance::proposals::{NewReviewItem, MAX_DIFF_LINES, MAX_STAGED_BYTES};
use lattice_harness_api::tool::BranchHandle;
use lattice_harness_api::{HarnessError, HarnessResult};
use lattice_text::pydiff::{splitlines, unified_diff};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::config::SandboxConfig;
use crate::fsutil::{
    atomic_write, canonical_dir, is_binary, relative_to, resolve_in_root, sha256_hex, storage,
};
use crate::worktree::{excluded, load_meta, locate, BranchMeta, DirBrancher};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AdoptionReport {
    pub branch_id: String,
    pub created: Vec<String>,
    pub proposals: Vec<Value>,
    pub unchanged: usize,
}

pub(crate) fn report_path(config: &SandboxConfig, run: &str, index: u32) -> std::path::PathBuf {
    config
        .worktrees_dir()
        .join(run)
        .join(format!("{index}.adoption.json"))
}

fn walk(
    config: &SandboxConfig,
    root: &Path,
    dir: &Path,
    out: &mut BTreeMap<String, Vec<u8>>,
) -> HarnessResult<()> {
    let entries = fs::read_dir(dir).map_err(|e| storage("read worktree", e))?;
    for entry in entries.filter_map(Result::ok) {
        if excluded(config, &entry.file_name().to_string_lossy()) {
            continue;
        }
        let path = entry.path();
        let meta = fs::symlink_metadata(&path).map_err(|e| storage("stat", e))?;
        if meta.is_dir() {
            walk(config, root, &path, out)?;
        } else if meta.is_file() {
            let bytes = fs::read(&path).map_err(|e| storage("read worktree file", e))?;
            out.insert(relative_to(root, &path), bytes);
        }
    }
    Ok(())
}

enum Action {
    Create {
        rel: String,
        bytes: Vec<u8>,
    },
    Update {
        rel: String,
        after: String,
        base_sha: String,
    },
    Delete {
        rel: String,
        base_sha: String,
    },
}

fn plan(
    meta: &BranchMeta,
    base: &Path,
    branch: &BTreeMap<String, Vec<u8>>,
) -> HarnessResult<(Vec<Action>, usize)> {
    let mut actions = Vec::new();
    let mut unchanged = 0;
    for (rel, bytes) in branch {
        let sha = sha256_hex(bytes);
        let at_fork = meta.files.get(rel);
        if at_fork == Some(&sha) {
            unchanged += 1;
            continue;
        }
        let base_abs = resolve_in_root(base, rel)?;
        let base_sha = match (at_fork, base_abs.is_file()) {
            (Some(fork_sha), _) => Some(fork_sha.clone()),
            (None, true) => Some(sha256_hex(
                &fs::read(&base_abs).map_err(|e| storage("read base", e))?,
            )),
            (None, false) => None,
        };
        match base_sha {
            None => actions.push(Action::Create {
                rel: rel.clone(),
                bytes: bytes.clone(),
            }),
            Some(base_sha) => {
                if is_binary(bytes) {
                    return Err(HarnessError::invalid(format!(
                        "{rel}: binary changes to existing files cannot be proposed"
                    )));
                }
                if bytes.len() > MAX_STAGED_BYTES {
                    return Err(HarnessError::invalid(format!(
                        "{rel}: {} bytes exceeds the {MAX_STAGED_BYTES}-byte proposal limit",
                        bytes.len()
                    )));
                }
                actions.push(Action::Update {
                    rel: rel.clone(),
                    after: String::from_utf8_lossy(bytes).into_owned(),
                    base_sha,
                });
            }
        }
    }
    for (rel, sha) in &meta.files {
        if !branch.contains_key(rel) {
            actions.push(Action::Delete {
                rel: rel.clone(),
                base_sha: sha.clone(),
            });
        }
    }
    Ok((actions, unchanged))
}

fn provenance(meta: &BranchMeta, change_class: &str) -> Value {
    json!({
        "proposed_by": "agent",
        "tool": "workspace_brancher.adopt",
        "change_class": change_class,
        "branch_id": meta.id,
        "run_id": meta.run_id,
        "label": meta.label,
        "source_detail": "best-of-N branch adoption",
    })
}

fn update_item(
    meta: &BranchMeta,
    base: &Path,
    rel: &str,
    after: &str,
    base_sha: &str,
) -> HarnessResult<NewReviewItem> {
    let before = fs::read(resolve_in_root(base, rel)?)
        .map(|b| String::from_utf8_lossy(&b).into_owned())
        .unwrap_or_default();
    let mut diff = unified_diff(
        &splitlines(&before),
        &splitlines(after),
        &format!("a/{rel}"),
        &format!("b/{rel}"),
        3,
    );
    diff.truncate(MAX_DIFF_LINES);
    let tier = if diff.len() <= 40 { "small" } else { "large" };
    Ok(NewReviewItem {
        title: format!("Branch adoption: update {rel}"),
        summary: format!(
            "Branch {} changes an existing file; review before applying.",
            meta.id
        ),
        source: "change_proposal".to_string(),
        kind: "file_update".to_string(),
        payload: json!({
            "path": rel,
            "root": meta.base_root,
            "diff": diff,
            "new_content": after,
            "tier": tier,
            "before_bytes": before.len(),
            "after_bytes": after.len(),
            "base_exists": true,
            "base_sha256": base_sha,
        }),
        provenance: provenance(meta, "mutation"),
        user_email: None,
        workspace_id: None,
    })
}

fn delete_item(meta: &BranchMeta, rel: &str, base_sha: &str) -> NewReviewItem {
    NewReviewItem {
        title: format!("Branch adoption: delete {rel}"),
        summary: format!(
            "Branch {} removes an existing file; review before applying.",
            meta.id
        ),
        source: "change_proposal".to_string(),
        kind: "file_delete".to_string(),
        payload: json!({
            "path": rel,
            "root": meta.base_root,
            "base_exists": true,
            "base_sha256": base_sha,
        }),
        provenance: provenance(meta, "destructive"),
        user_email: None,
        workspace_id: None,
    }
}

pub(crate) fn adopt(
    brancher: &DirBrancher,
    winner: &BranchHandle,
) -> HarnessResult<AdoptionReport> {
    let config = &brancher.config;
    let (run, index, path) = locate(config, winner)?;
    let meta = load_meta(config, &run, index)?;
    let base = canonical_dir(&meta.base_root)?;
    let mut branch = BTreeMap::new();
    walk(config, &path, &path, &mut branch)?;
    let (actions, unchanged) = plan(&meta, &base, &branch)?;
    let mut report = AdoptionReport {
        branch_id: meta.id.clone(),
        created: Vec::new(),
        proposals: Vec::new(),
        unchanged,
    };
    for action in actions {
        let item = match action {
            Action::Create { rel, bytes } => {
                let target = resolve_in_root(&base, &rel)?;
                if target.exists() {
                    return Err(HarnessError::invalid(format!(
                        "{rel} appeared during adoption"
                    )));
                }
                if let Some(parent) = target.parent() {
                    fs::create_dir_all(parent).map_err(|e| storage("create parent", e))?;
                }
                let mode = crate::fsutil::file_mode(&path.join(&rel)).unwrap_or(0o644) & 0o777;
                create_new(&target, &bytes, mode).map_err(|e| storage("create adopted file", e))?;
                report.created.push(rel);
                continue;
            }
            Action::Update {
                rel,
                after,
                base_sha,
            } => update_item(&meta, &base, &rel, &after, &base_sha)?,
            Action::Delete { rel, base_sha } => delete_item(&meta, &rel, &base_sha),
        };
        let stored = brancher
            .proposals
            .create(&item)
            .map_err(|e| HarnessError::Storage {
                detail: format!("proposal store: {e}"),
            })?;
        report.proposals.push(stored);
    }
    let body = serde_json::to_vec_pretty(&report)
        .map_err(|e| HarnessError::internal(format!("encode adoption report: {e}")))?;
    atomic_write(&report_path(config, &run, index), &body, 0o600)?;
    Ok(report)
}

fn create_new(target: &Path, bytes: &[u8], mode: u32) -> std::io::Result<()> {
    use std::io::Write;
    let mut staged =
        tempfile::NamedTempFile::new_in(target.parent().ok_or(std::io::ErrorKind::InvalidInput)?)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        staged
            .as_file()
            .set_permissions(fs::Permissions::from_mode(mode))?;
    }
    #[cfg(not(unix))]
    let _ = mode;
    staged.write_all(bytes)?;
    staged.as_file().sync_all()?;
    staged.persist_noclobber(target).map_err(|e| e.error)?;
    Ok(())
}

#[test]
fn adoption_cannot_replace_a_concurrent_create() {
    let root = tempfile::tempdir().unwrap();
    let file = root.path().join("race");
    fs::write(&file, "mine").unwrap();
    assert!(create_new(&file, b"other", 0o600).is_err());
    assert_eq!(fs::read(file).unwrap(), b"mine");
}

use std::fs;
use std::path::{Path, PathBuf};

use lattice_harness_api::ids::{RunId, SnapshotId};
use lattice_harness_api::{HarnessError, HarnessResult};
use lattice_vault::files;
use serde::{Deserialize, Serialize};

use crate::fsutil::{
    atomic_write, canonical_dir, ensure_private_dir, file_mode, resolve_in_root, safe_component,
    storage, unique_suffix,
};

const MANIFEST: &str = "manifest.json";

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Entry {
    rel: String,
    existed: bool,
    blob: Option<String>,
    mode: Option<u32>,
    created_below: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Manifest {
    id: String,
    run_id: String,
    root: String,
    entries: Vec<Entry>,
}

#[derive(Debug, Clone)]
pub struct SnapshotStore {
    dir: PathBuf,
}

impl SnapshotStore {
    pub fn new(dir: impl Into<PathBuf>) -> Self {
        Self { dir: dir.into() }
    }

    pub fn take(&self, run_id: &RunId, root: &str, paths: &[String]) -> HarnessResult<SnapshotId> {
        let run = safe_component("run id", run_id.as_str())?;
        let root = canonical_dir(root)?;
        let id = format!("snap-{run}-{}", unique_suffix());
        let target = self.dir.join(&id);
        ensure_private_dir(&self.dir)?;
        ensure_private_dir(&target)?;
        let mut entries = Vec::new();
        let mut seen = Vec::new();
        for rel in paths {
            let abs = resolve_in_root(&root, rel)?;
            if seen.contains(&abs) {
                continue;
            }
            seen.push(abs.clone());
            let rel_canonical = crate::fsutil::relative_to(&root, &abs);
            let entry = match fs::symlink_metadata(&abs) {
                Ok(meta) if meta.is_file() => {
                    let blob = format!("{:04}.blob", entries.len());
                    let bytes = fs::read(&abs).map_err(|e| storage("read for snapshot", e))?;
                    files::write(target.join(&blob), bytes)
                        .map_err(|e| storage("write snapshot blob", e))?;
                    Entry {
                        rel: rel_canonical,
                        existed: true,
                        blob: Some(blob),
                        mode: file_mode(&abs),
                        created_below: None,
                    }
                }
                Ok(_) => {
                    return Err(HarnessError::invalid(format!(
                        "{rel} is not a regular file"
                    )))
                }
                Err(_) => Entry {
                    rel: rel_canonical,
                    existed: false,
                    blob: None,
                    mode: None,
                    created_below: Some(crate::fsutil::relative_to(
                        &root,
                        &existing_ancestor(&abs),
                    )),
                },
            };
            entries.push(entry);
        }
        let manifest = Manifest {
            id: id.clone(),
            run_id: run.to_string(),
            root: root.to_string_lossy().into_owned(),
            entries,
        };
        let body = serde_json::to_vec_pretty(&manifest)
            .map_err(|e| HarnessError::internal(format!("encode snapshot manifest: {e}")))?;
        let manifest = target.join(MANIFEST);
        let body =
            files::to_store(&manifest, &body).map_err(|e| storage("seal snapshot manifest", e))?;
        atomic_write(&manifest, &body, 0o600)?;
        Ok(SnapshotId::new(id))
    }

    pub fn restore(&self, snapshot: &SnapshotId) -> HarnessResult<()> {
        let id = safe_component("snapshot id", snapshot.as_str())?;
        let target = self.dir.join(id);
        let body = files::read(target.join(MANIFEST))
            .map_err(|_| HarnessError::not_found(format!("snapshot {id}")))?;
        let manifest: Manifest =
            serde_json::from_slice(&body).map_err(|e| storage("decode snapshot manifest", e))?;
        let root = canonical_dir(&manifest.root)?;
        for entry in &manifest.entries {
            let abs = resolve_in_root(&root, &entry.rel)?;
            if entry.existed {
                let blob = entry
                    .blob
                    .as_ref()
                    .ok_or_else(|| storage("snapshot", "entry without blob"))?;
                let bytes = files::read(target.join(blob)).map_err(|e| storage("read blob", e))?;
                if let Some(parent) = abs.parent() {
                    fs::create_dir_all(parent).map_err(|e| storage("recreate parent", e))?;
                }
                atomic_write(&abs, &bytes, entry.mode.unwrap_or(0o644))?;
            } else {
                match fs::symlink_metadata(&abs) {
                    Ok(meta) if meta.is_dir() => {
                        return Err(HarnessError::invalid(format!(
                            "{} became a directory; refusing to remove it",
                            entry.rel
                        )))
                    }
                    Ok(_) => {
                        fs::remove_file(&abs).map_err(|e| storage("remove created file", e))?
                    }
                    Err(_) => {}
                }
                let stop = match &entry.created_below {
                    Some(rel) if !rel.is_empty() && Path::new(rel) != root => root.join(rel),
                    _ => root.clone(),
                };
                remove_empty_dirs(&abs, &stop);
            }
        }
        Ok(())
    }
}

fn existing_ancestor(path: &Path) -> PathBuf {
    let mut current = path.to_path_buf();
    while fs::symlink_metadata(&current).is_err() {
        if !current.pop() {
            break;
        }
    }
    current
}

fn remove_empty_dirs(file: &Path, stop: &Path) {
    let mut current = file.parent().map(Path::to_path_buf);
    while let Some(dir) = current {
        if dir == stop || !dir.starts_with(stop) {
            break;
        }
        if fs::remove_dir(&dir).is_err() {
            break;
        }
        current = dir.parent().map(Path::to_path_buf);
    }
}

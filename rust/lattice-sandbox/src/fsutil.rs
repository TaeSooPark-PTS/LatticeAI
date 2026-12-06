use std::fs;
use std::io::Write;
#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use lattice_harness_api::{HarnessError, HarnessResult};
use sha2::{Digest, Sha256};

static TEMP_SEQ: AtomicU64 = AtomicU64::new(0);

pub(crate) fn storage(context: &str, error: impl std::fmt::Display) -> HarnessError {
    HarnessError::Storage {
        detail: format!("{context}: {error}"),
    }
}

pub(crate) fn safe_component<'a>(kind: &str, value: &'a str) -> HarnessResult<&'a str> {
    let valid = !value.is_empty()
        && value.len() <= 200
        && value != "."
        && value != ".."
        && value
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'));
    if valid {
        Ok(value)
    } else {
        Err(HarnessError::invalid(format!(
            "{kind} {value:?} must be 1-200 characters of [A-Za-z0-9._-]"
        )))
    }
}

pub(crate) fn unique_suffix() -> String {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
    format!("{nanos:x}-{}-{seq}", std::process::id())
}

pub(crate) fn sha256_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

#[cfg(unix)]
pub(crate) fn ensure_private_dir(path: &Path) -> HarnessResult<()> {
    fs::create_dir_all(path).map_err(|e| storage(&format!("create {}", path.display()), e))?;
    fs::set_permissions(path, fs::Permissions::from_mode(0o700))
        .map_err(|e| storage(&format!("chmod {}", path.display()), e))
}

#[cfg(unix)]
pub(crate) fn atomic_write(path: &Path, bytes: &[u8], mode: u32) -> HarnessResult<()> {
    let parent = path
        .parent()
        .ok_or_else(|| HarnessError::invalid(format!("{} has no parent", path.display())))?;
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let temp = parent.join(format!(".{name}.lattice-tmp-{}", unique_suffix()));
    let result = (|| -> std::io::Result<()> {
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temp)?;
        file.set_permissions(fs::Permissions::from_mode(mode))?;
        file.write_all(bytes)?;
        file.sync_all()?;
        fs::rename(&temp, path)
    })();
    if let Err(error) = result {
        let _ = fs::remove_file(&temp);
        return Err(storage(&format!("write {}", path.display()), error));
    }
    Ok(())
}

pub(crate) fn canonical_dir(root: &str) -> HarnessResult<PathBuf> {
    let path = Path::new(root);
    if !path.is_absolute() {
        return Err(HarnessError::invalid(format!(
            "root {root:?} must be absolute"
        )));
    }
    let canonical = path
        .canonicalize()
        .map_err(|e| HarnessError::not_found(format!("root {root}: {e}")))?;
    if !canonical.is_dir() {
        return Err(HarnessError::invalid(format!(
            "root {root} is not a directory"
        )));
    }
    Ok(canonical)
}

pub(crate) fn lexical_normalize(path: &Path) -> Option<PathBuf> {
    let mut out = PathBuf::new();
    for component in path.components() {
        match component {
            Component::Prefix(prefix) => out.push(prefix.as_os_str()),
            Component::RootDir => out.push(std::path::MAIN_SEPARATOR_STR),
            Component::CurDir => {}
            Component::ParentDir => {
                if !out.pop() || out.as_os_str().is_empty() {
                    return None;
                }
            }
            Component::Normal(part) => out.push(part),
        }
    }
    Some(out)
}

pub(crate) fn resolve_in_root(root: &Path, rel: &str) -> HarnessResult<PathBuf> {
    let deny = |reason: &str| HarnessError::denied(format!("path {rel}"), reason.to_string());
    if rel.is_empty() || rel.contains('\0') {
        return Err(HarnessError::invalid(format!("invalid path {rel:?}")));
    }
    let joined = if Path::new(rel).is_absolute() {
        PathBuf::from(rel)
    } else {
        root.join(rel)
    };
    let normal = lexical_normalize(&joined).ok_or_else(|| deny("path escapes the workspace"))?;
    if !normal.starts_with(root) || normal == root {
        return Err(deny("path escapes the workspace"));
    }
    if fs::symlink_metadata(&normal).is_ok() {
        let canonical = normal
            .canonicalize()
            .map_err(|_| deny("path is a dangling or unreadable link"))?;
        if !canonical.starts_with(root) {
            return Err(deny("path escapes the workspace after canonicalisation"));
        }
        return Ok(canonical);
    }
    let mut ancestor = normal.clone();
    let mut tail = Vec::new();
    while fs::symlink_metadata(&ancestor).is_err() {
        let Some(name) = ancestor.file_name().map(|n| n.to_os_string()) else {
            return Err(deny("path has no existing ancestor"));
        };
        tail.push(name);
        if !ancestor.pop() {
            return Err(deny("path has no existing ancestor"));
        }
    }
    let mut canonical = ancestor
        .canonicalize()
        .map_err(|_| deny("ancestor is unreadable"))?;
    if !canonical.starts_with(root) {
        return Err(deny("path escapes the workspace after canonicalisation"));
    }
    for name in tail.into_iter().rev() {
        canonical.push(name);
    }
    Ok(canonical)
}

pub(crate) fn relative_to(root: &Path, path: &Path) -> String {
    path.strip_prefix(root)
        .map(|p| {
            p.components()
                .map(|c| c.as_os_str().to_string_lossy())
                .collect::<Vec<_>>()
                .join("/")
        })
        .unwrap_or_else(|_| path.to_string_lossy().into_owned())
}

#[cfg(unix)]
pub(crate) fn file_mode(path: &Path) -> Option<u32> {
    fs::metadata(path)
        .ok()
        .map(|m| m.permissions().mode() & 0o7777)
}

pub(crate) fn is_binary(bytes: &[u8]) -> bool {
    bytes.contains(&0) || std::str::from_utf8(bytes).is_err()
}

pub(crate) async fn blocking<T, F>(work: F) -> HarnessResult<T>
where
    T: Send + 'static,
    F: FnOnce() -> HarnessResult<T> + Send + 'static,
{
    tokio::task::spawn_blocking(work)
        .await
        .map_err(|e| HarnessError::internal(format!("blocking task failed: {e}")))?
}

#[cfg(windows)]
pub(crate) fn ensure_private_dir(path: &Path) -> HarnessResult<()> {
    lattice_ipc_proto::fsutil::ensure_private_dir(path, 0o700, lattice_ipc_proto::current_uid())
}

#[cfg(windows)]
pub(crate) fn atomic_write(path: &Path, bytes: &[u8], mode: u32) -> HarnessResult<()> {
    if mode == 0o600 {
        return lattice_ipc_proto::fsutil::atomic_write(path, bytes);
    }
    let result = (|| -> std::io::Result<()> {
        let parent = path.parent().ok_or_else(|| {
            std::io::Error::new(std::io::ErrorKind::InvalidInput, "path has no parent")
        })?;
        let mut temp = tempfile::NamedTempFile::new_in(parent)?;
        temp.write_all(bytes)?;
        temp.as_file().sync_all()?;
        temp.persist(path).map_err(|error| error.error)?;
        Ok(())
    })();
    result.map_err(|error| storage(&format!("write {}", path.display()), error))
}

#[cfg(windows)]
pub(crate) fn file_mode(path: &Path) -> Option<u32> {
    fs::metadata(path).ok().map(|metadata| {
        if metadata.permissions().readonly() {
            0o444
        } else {
            0o644
        }
    })
}

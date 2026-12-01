use std::fs::{self, DirBuilder, OpenOptions};
use std::io::Write;
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::Path;

use lattice_harness_api::{HarnessError, HarnessResult};

pub const PRIVATE_FILE_MODE: u32 = 0o600;
pub const PRIVATE_DIR_MODE: u32 = 0o700;

pub fn storage(context: &str, error: impl std::fmt::Display) -> HarnessError {
    HarnessError::Storage {
        detail: format!("{context}: {error}"),
    }
}

pub fn ensure_private_dir(path: &Path, mode: u32, owner: u32) -> HarnessResult<()> {
    if !path.exists() {
        DirBuilder::new()
            .recursive(true)
            .mode(mode)
            .create(path)
            .map_err(|error| storage(&format!("create {}", path.display()), error))?;
    }
    let metadata = fs::symlink_metadata(path)
        .map_err(|error| storage(&format!("inspect {}", path.display()), error))?;
    if !metadata.is_dir() {
        return Err(HarnessError::invalid(format!(
            "{} exists and is not a directory",
            path.display()
        )));
    }
    if metadata.uid() != owner {
        return Err(HarnessError::denied(
            "ipc",
            format!("{} is owned by another user", path.display()),
        ));
    }
    if metadata.permissions().mode() & 0o777 != mode {
        fs::set_permissions(path, fs::Permissions::from_mode(mode))
            .map_err(|error| storage(&format!("chmod {}", path.display()), error))?;
    }
    Ok(())
}

pub fn atomic_write(path: &Path, bytes: &[u8]) -> HarnessResult<()> {
    let parent = path
        .parent()
        .ok_or_else(|| HarnessError::invalid(format!("{} has no parent", path.display())))?;
    let mode = fs::metadata(path)
        .map(|metadata| metadata.permissions().mode() & 0o777)
        .unwrap_or(PRIVATE_FILE_MODE);
    let name = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    let temp = parent.join(format!(".{name}.{}.tmp", std::process::id()));
    let result = (|| -> std::io::Result<()> {
        let mut file = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(mode)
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

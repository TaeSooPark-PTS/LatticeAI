use std::io::Write;
use std::path::Path;

/// Reads an existing object before replacing it. Only a missing file starts empty.
pub fn read_object_for_update(
    path: &Path,
) -> std::io::Result<serde_json::Map<String, serde_json::Value>> {
    match lattice_vault::files::read_to_string(path) {
        Ok(text) => match serde_json::from_str(&text)? {
            serde_json::Value::Object(object) => Ok(object),
            _ => Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "Expected a JSON object",
            )),
        },
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Default::default()),
        Err(error) => Err(error),
    }
}

/// Reads saved state before replacing it. Starts from `empty` only when nothing was saved, and
/// refuses a file or a stored copy that is unreadable or is not of the same kind as `empty`.
pub fn read_state_for_update(
    path: &Path,
    empty: serde_json::Value,
) -> std::io::Result<serde_json::Value> {
    let parsed = |read: std::io::Result<String>| match read {
        Ok(text) => {
            let value: serde_json::Value = serde_json::from_str(&text)?;
            if std::mem::discriminant(&value) == std::mem::discriminant(&empty) {
                Ok(Some(value))
            } else {
                Err(std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    format!("unexpected content in {}", path.display()),
                ))
            }
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    };
    parsed(lattice_vault::files::read_to_string(path))?;
    Ok(parsed(lattice_base::store::local_state::read(path))?.unwrap_or(empty))
}

/// Saves local state together with its readable copy, or changes neither.
pub fn save_state(path: &Path, text: &str) -> std::io::Result<()> {
    lattice_base::store::local_state::write(path, text, try_write_text)
}

/// Preserve an edited file's permissions and the data directory's sealing policy.
pub fn try_edit_text(path: &Path, text: &str) -> std::io::Result<()> {
    if path.try_exists()? {
        let stored = lattice_vault::files::to_store(path, text.as_bytes())?;
        replace_bytes(path, &stored)
    } else {
        try_write_text(path, text)
    }
}

/// Writes a text file in one step, sealed where its data folder is protected.
pub fn try_write_text(path: &Path, text: &str) -> std::io::Result<()> {
    write_text(path, text, true)
}

pub fn create_text(path: &Path, text: &str) -> std::io::Result<()> {
    write_text(path, text, false)
}

fn write_text(path: &Path, text: &str, replace: bool) -> std::io::Result<()> {
    let parent = path
        .parent()
        .filter(|path| !path.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    std::fs::create_dir_all(parent)?;
    let stored = lattice_vault::files::to_store(path, text.as_bytes())?;
    let mut temp = tempfile::NamedTempFile::new_in(parent)?;
    temp.write_all(&stored)?;
    temp.as_file().sync_all()?;
    if replace {
        temp.persist(path)
    } else {
        temp.persist_noclobber(path)
    }
    .map_err(|err| err.error)?;
    #[cfg(unix)]
    std::fs::File::open(parent)?.sync_all()?;
    Ok(())
}

/// Replaces an existing file in one step and keeps its permissions.
pub fn replace_bytes(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let permissions = std::fs::metadata(path)?.permissions();
    let parent = path
        .parent()
        .filter(|path| !path.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let mut temp = tempfile::NamedTempFile::new_in(parent)?;
    temp.write_all(bytes)?;
    temp.as_file().set_permissions(permissions)?;
    temp.as_file().sync_all()?;
    temp.persist(path).map_err(|err| err.error)?;
    #[cfg(unix)]
    std::fs::File::open(parent)?.sync_all()?;
    Ok(())
}

pub fn ensure_private_dir(path: &Path) {
    let _ = std::fs::create_dir_all(path);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_replacement_is_atomic_and_private() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("nested").join("file.json");
        try_write_text(&target, "{\"a\":1}").unwrap();
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "{\"a\":1}");
        assert!(!target.with_extension("json.tmp").exists());
        try_write_text(&target, "{\"a\":2}").unwrap();
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "{\"a\":2}");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&target).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
    }

    #[test]
    fn a_replaced_file_keeps_its_permissions() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("report.hwpx");
        assert!(
            replace_bytes(&target, b"new").is_err(),
            "nothing to replace"
        );
        std::fs::write(&target, b"old").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o640)).unwrap();
        }
        replace_bytes(&target, b"new").unwrap();
        assert_eq!(std::fs::read(&target).unwrap(), b"new");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&target).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o640);
        }
    }

    #[test]
    fn an_unwritable_target_is_reported() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("as-a-dir");
        std::fs::create_dir(&target).unwrap();
        std::fs::create_dir(target.with_extension("tmp")).unwrap();
        assert!(try_write_text(&target, "{}").is_err());
        assert!(target.is_dir());
    }

    #[test]
    fn the_data_directory_is_created_private() {
        let dir = tempfile::tempdir().unwrap();
        let nested = dir.path().join("a").join("b");
        ensure_private_dir(&nested);
        assert!(nested.is_dir());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&nested).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o700);
        }
    }
}

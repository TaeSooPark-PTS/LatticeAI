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

pub fn write_text(path: &Path, text: &str) {
    let _ = try_write_text(path, text);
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
    let parent = path
        .parent()
        .filter(|path| !path.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    std::fs::create_dir_all(parent)?;
    let stored = lattice_vault::files::to_store(path, text.as_bytes())?;
    let mut temp = tempfile::NamedTempFile::new_in(parent)?;
    temp.write_all(&stored)?;
    temp.as_file().sync_all()?;
    temp.persist(path).map_err(|err| err.error)?;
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

pub fn write_state(path: &Path, text: &str) {
    if let Err(error) = lattice_base::store::local_state::write(path, text, try_write_text) {
        tracing::error!(%error, "local state transaction failed");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_replacement_is_atomic_and_private() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("nested").join("file.json");
        write_text(&target, "{\"a\":1}");
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "{\"a\":1}");
        assert!(!target.with_extension("json.tmp").exists());
        write_text(&target, "{\"a\":2}");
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
    fn an_unwritable_target_is_swallowed() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("as-a-dir");
        std::fs::create_dir(&target).unwrap();
        std::fs::create_dir(target.with_extension("tmp")).unwrap();
        write_text(&target, "{}");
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

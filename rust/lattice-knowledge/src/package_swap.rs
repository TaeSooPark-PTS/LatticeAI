use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::path::{Component, Path, PathBuf};
use std::sync::Mutex;

use lattice_base::runtime::{lock, sha256_bytes};
use lattice_base::store::CoreError;

static SWAP_LOCK: Mutex<()> = Mutex::new(());

/// Where a package was installed and the digest of its verified contents.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PackageReceipt {
    pub path: PathBuf,
    pub sha256: String,
}

fn io(path: &Path, error: &std::io::Error) -> CoreError {
    CoreError::Io(format!("{}: {error}", path.display()))
}

fn single_component(name: &str) -> bool {
    let mut parts = Path::new(name).components();
    matches!(parts.next(), Some(Component::Normal(_)))
        && parts.next().is_none()
        && !name.contains(['/', '\\'])
}

fn package_digest<'a>(files: impl Iterator<Item = (&'a str, String)>) -> String {
    let mut listing = String::new();
    for (name, digest) in files {
        listing.push_str(&format!("{digest}  {name}\n"));
    }
    sha256_bytes(listing.as_bytes())
}

fn sync_dir(path: &Path) -> Result<(), CoreError> {
    #[cfg(unix)]
    File::open(path)
        .and_then(|dir| dir.sync_all())
        .map_err(|error| io(path, &error))?;
    #[cfg(not(unix))]
    let _ = path;
    Ok(())
}

fn remove_if_present(path: &Path) -> Result<(), CoreError> {
    match fs::remove_dir_all(path) {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(io(path, &error)),
        _ => Ok(()),
    }
}

fn stage(staging: &Path, files: &[(&str, String)]) -> Result<String, CoreError> {
    fs::create_dir_all(staging).map_err(|error| io(staging, &error))?;
    for (name, body) in files {
        if !single_component(name) {
            return Err(CoreError::InvalidRequest(format!(
                "invalid package file name {name:?}"
            )));
        }
        let path = staging.join(name);
        let written = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
            .and_then(|mut file: File| {
                file.write_all(body.as_bytes())?;
                file.sync_all()
            });
        written.map_err(|error| io(&path, &error))?;
    }
    let mut stored = Vec::with_capacity(files.len());
    for (name, _) in files {
        let path = staging.join(name);
        let bytes = fs::read(&path).map_err(|error| io(&path, &error))?;
        stored.push((*name, sha256_bytes(&bytes)));
    }
    let expected = package_digest(
        files
            .iter()
            .map(|(name, body)| (*name, sha256_bytes(body.as_bytes()))),
    );
    let actual = package_digest(stored.into_iter());
    if actual != expected {
        return Err(CoreError::Io(format!(
            "{}: staged package digest {actual} does not match {expected}",
            staging.display()
        )));
    }
    sync_dir(staging)?;
    Ok(actual)
}

fn recover(target: &Path, previous: &Path) -> Result<(), CoreError> {
    if !previous.exists() {
        return Ok(());
    }
    if target.exists() {
        return remove_if_present(previous);
    }
    fs::rename(previous, target).map_err(|error| io(previous, &error))
}

/// Installs `files` as `root/name`: staged, digest-verified, synced, then renamed into place.
///
/// The installed package is never partially written. A failed swap puts the previous version
/// back, and one interrupted by a crash is recovered by the next call or [`recover_package`].
pub fn swap_package(
    root: &Path,
    name: &str,
    files: &[(&str, String)],
) -> Result<PackageReceipt, CoreError> {
    if !single_component(name) {
        return Err(CoreError::InvalidRequest(format!(
            "invalid package name {name:?}"
        )));
    }
    let _guard = lock(&SWAP_LOCK);
    fs::create_dir_all(root).map_err(|error| io(root, &error))?;
    let target = root.join(name);
    let staging = root.join(format!(".{name}.staging"));
    let previous = root.join(format!(".{name}.previous"));
    recover(&target, &previous)?;
    remove_if_present(&staging)?;
    let sha256 = match stage(&staging, files) {
        Ok(digest) => digest,
        Err(error) => {
            remove_if_present(&staging)?;
            return Err(error);
        }
    };
    if target.exists() {
        fs::rename(&target, &previous).map_err(|error| io(&target, &error))?;
    }
    if let Err(error) = fs::rename(&staging, &target) {
        recover(&target, &previous)?;
        return Err(io(&target, &error));
    }
    sync_dir(root)?;
    remove_if_present(&previous)?;
    Ok(PackageReceipt {
        path: target,
        sha256,
    })
}

/// Restores the previous version of a package whose swap was interrupted before it completed.
pub fn recover_package(root: &Path, name: &str) -> Result<(), CoreError> {
    if !single_component(name) {
        return Err(CoreError::InvalidRequest(format!(
            "invalid package name {name:?}"
        )));
    }
    let _guard = lock(&SWAP_LOCK);
    recover(&root.join(name), &root.join(format!(".{name}.previous")))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn files(body: &str) -> Vec<(&'static str, String)> {
        vec![("a.md", body.to_string()), ("b.json", "{}".to_string())]
    }

    #[test]
    fn a_swap_replaces_the_whole_package_and_leaves_no_residue() {
        let root = tempfile::tempdir().unwrap();
        let first = swap_package(root.path(), "skill", &files("one")).unwrap();
        let second = swap_package(root.path(), "skill", &[("a.md", "two".into())]).unwrap();
        assert_ne!(first.sha256, second.sha256);
        assert_eq!(fs::read_to_string(second.path.join("a.md")).unwrap(), "two");
        assert!(!second.path.join("b.json").exists());
        assert_eq!(fs::read_dir(root.path()).unwrap().count(), 1);
    }

    #[test]
    fn a_failed_stage_keeps_the_installed_package() {
        let root = tempfile::tempdir().unwrap();
        let installed = swap_package(root.path(), "skill", &files("one")).unwrap();
        let duplicate = [("a.md", "x".to_string()), ("a.md", "y".to_string())];
        assert!(swap_package(root.path(), "skill", &duplicate).is_err());
        assert!(swap_package(root.path(), "skill", &[("../x", String::new())]).is_err());
        assert_eq!(
            fs::read_to_string(installed.path.join("a.md")).unwrap(),
            "one"
        );
        assert_eq!(fs::read_dir(root.path()).unwrap().count(), 1);
    }

    #[test]
    fn an_interrupted_swap_is_recovered() {
        let root = tempfile::tempdir().unwrap();
        let installed = swap_package(root.path(), "skill", &files("one")).unwrap();
        fs::rename(&installed.path, root.path().join(".skill.previous")).unwrap();
        recover_package(root.path(), "skill").unwrap();
        assert_eq!(
            fs::read_to_string(installed.path.join("a.md")).unwrap(),
            "one"
        );
    }

    #[test]
    fn names_cannot_leave_the_root() {
        let root = tempfile::tempdir().unwrap();
        for name in ["", ".", "..", "a/b", "../a", "/a", "a\\b"] {
            assert!(
                swap_package(root.path(), name, &files("x")).is_err(),
                "{name}"
            );
        }
    }
}

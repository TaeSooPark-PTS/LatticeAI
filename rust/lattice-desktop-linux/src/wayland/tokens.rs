//! The permission to share the same window again without a question. The portal
//! gives a new one each time and takes each one once.

use std::fs::{self, File, OpenOptions};
use std::io::{ErrorKind, Read, Write};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};

use lattice_harness_api::{HarnessError, HarnessResult};

const OWN_ONLY: u32 = 0o600;
const LONGEST: u64 = 4_096;

/// Where the token waits between two sessions.
pub trait TokenStore: Send + Sync {
    /// Takes the token out. It is gone from the store before it is used.
    fn take(&self) -> Option<String>;
    fn keep(&self, token: &str) -> HarnessResult<()>;
}

/// Forgets the token when the program ends.
#[derive(Default)]
pub struct InMemory(Mutex<Option<String>>);

impl TokenStore for InMemory {
    fn take(&self) -> Option<String> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner).take()
    }

    fn keep(&self, token: &str) -> HarnessResult<()> {
        *self.0.lock().unwrap_or_else(PoisonError::into_inner) = Some(token.to_string());
        Ok(())
    }
}

/// Keeps the token in a file that only this user can read.
pub struct InFile {
    path: PathBuf,
}

impl InFile {
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self { path: path.into() }
    }

    fn beside(&self, ending: &str) -> PathBuf {
        let mut name = self.path.file_name().unwrap_or_default().to_os_string();
        name.push(ending);
        self.path.with_file_name(name)
    }
}

fn read(path: &Path) -> Option<String> {
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW)
        .open(path)
        .ok()?;
    let about = file.metadata().ok()?;
    // SAFETY: geteuid only reads the identity of this process.
    let own = unsafe { libc::geteuid() };
    if !about.is_file() || about.uid() != own || about.mode() & 0o077 != 0 {
        return None;
    }
    let mut token = String::new();
    file.take(LONGEST).read_to_string(&mut token).ok()?;
    Some(token).filter(|token| !token.is_empty())
}

fn write(path: &Path, token: &str) -> std::io::Result<()> {
    match fs::remove_file(path) {
        Err(error) if error.kind() != ErrorKind::NotFound => return Err(error),
        _ => {}
    }
    let mut file: File = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(OWN_ONLY)
        .open(path)?;
    file.write_all(token.as_bytes())?;
    file.sync_all()
}

impl TokenStore for InFile {
    fn take(&self) -> Option<String> {
        let taken = self.beside(".used");
        fs::rename(&self.path, &taken).ok()?;
        let token = read(&taken);
        let _ = fs::remove_file(&taken);
        token
    }

    fn keep(&self, token: &str) -> HarnessResult<()> {
        let fresh = self.beside(".new");
        write(&fresh, token)
            .and_then(|()| fs::rename(&fresh, &self.path))
            .map_err(|error| HarnessError::internal(format!("keep the sharing choice: {error}")))
    }
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::{symlink, PermissionsExt};

    use super::*;

    struct Folder(PathBuf);

    impl Folder {
        fn new(name: &str) -> Self {
            let path = std::env::temp_dir().join(format!("lattice-{name}-{}", std::process::id()));
            fs::create_dir_all(&path).expect("folder");
            Self(path)
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn a_token_is_taken_once_and_replaced_by_the_next() {
        let folder = Folder::new("once");
        let file = InFile::new(folder.0.join("token"));
        let memory = InMemory::default();
        let stores: [&dyn TokenStore; 2] = [&file, &memory];
        for store in stores {
            assert_eq!(store.take(), None);
            store.keep("first").expect("keep");
            store.keep("second").expect("keep");
            assert_eq!(store.take().as_deref(), Some("second"));
            assert_eq!(store.take(), None);
        }
        assert_eq!(fs::read_dir(&folder.0).expect("list").count(), 0);
    }

    #[test]
    fn a_token_that_others_could_have_written_is_not_used() {
        let folder = Folder::new("others");
        let path = folder.0.join("token");
        let store = InFile::new(&path);
        store.keep("open").expect("keep");
        let mode = fs::metadata(&path).expect("file").mode();
        assert_eq!(mode & 0o777, OWN_ONLY);
        fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).expect("open up");
        assert_eq!(store.take(), None);
        let elsewhere = folder.0.join("elsewhere");
        write(&elsewhere, "linked").expect("write");
        symlink(&elsewhere, &path).expect("link");
        assert_eq!(store.take(), None);
        assert!(elsewhere.exists());
    }
}

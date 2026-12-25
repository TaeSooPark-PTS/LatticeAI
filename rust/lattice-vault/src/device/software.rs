use std::path::{Path, PathBuf};

use zeroize::Zeroizing;

use super::{DeviceKey, Keystore};
use crate::error::io as io_error;
use crate::sealed::replace;
use crate::VaultError;

/// Keeps the secret in a file that only this user may read.
pub struct Software {
    folder: PathBuf,
}

impl Software {
    pub fn new(folder: &Path) -> Self {
        Self {
            folder: folder.to_path_buf(),
        }
    }

    fn file(&self, label: &str) -> PathBuf {
        self.folder.join(format!("{label}.device-key"))
    }
}

impl DeviceKey for Software {
    fn keystore(&self) -> Keystore {
        Keystore::Software
    }

    fn wrap(&self, label: &str, secret: &[u8]) -> Result<Vec<u8>, VaultError> {
        replace(&self.file(label), secret)?;
        Ok(Vec::new())
    }

    fn unwrap(&self, label: &str, _wrapped: &[u8]) -> Result<Zeroizing<Vec<u8>>, VaultError> {
        let file = self.file(label);
        std::fs::read(&file)
            .map(Zeroizing::new)
            .map_err(|error| VaultError::Keystore(io_error("read", &file, &error).to_string()))
    }

    fn forget(&self, label: &str) -> Result<(), VaultError> {
        let file = self.file(label);
        let length = match std::fs::metadata(&file) {
            Ok(found) => usize::try_from(found.len()).unwrap_or(0),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(error) => return Err(io_error("read", &file, &error)),
        };
        std::fs::OpenOptions::new()
            .write(true)
            .open(&file)
            .and_then(|mut open| {
                std::io::Write::write_all(&mut open, &vec![0; length])?;
                open.sync_all()
            })
            .and_then(|()| std::fs::remove_file(&file))
            .map_err(|error| io_error("remove", &file, &error))
    }
}

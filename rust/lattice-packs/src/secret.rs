//! Secrets of one installation, all derived from 32 random bytes.

use std::io::{ErrorKind, Read, Write};
use std::path::Path;

use hmac::{Hmac, KeyInit, Mac};
use sha2::Sha256;

/// Never printed, and different on every computer.
#[derive(Clone)]
pub struct InstallSecret([u8; 32]);

impl std::fmt::Debug for InstallSecret {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("InstallSecret")
    }
}

impl InstallSecret {
    pub fn new(bytes: [u8; 32]) -> Self {
        Self(bytes)
    }

    /// Reads the secret from a file that only this user can read, and makes it the first time.
    ///
    /// A file that is there but unreadable is an error. A new secret would make every encrypted
    /// record unreadable.
    pub fn load_or_create(path: &Path) -> std::io::Result<Self> {
        match std::fs::File::open(path) {
            Ok(file) => {
                let mut bytes = Vec::with_capacity(33);
                file.take(33).read_to_end(&mut bytes)?;
                let bytes = <[u8; 32]>::try_from(bytes).map_err(|_| {
                    std::io::Error::new(ErrorKind::InvalidData, "the pack secret is damaged")
                })?;
                Ok(Self(bytes))
            }
            Err(error) if error.kind() == ErrorKind::NotFound => Self::create(path),
            Err(error) => Err(error),
        }
    }

    fn create(path: &Path) -> std::io::Result<Self> {
        let mut bytes = [0; 32];
        getrandom::fill(&mut bytes).map_err(std::io::Error::other)?;
        if let Some(folder) = path.parent() {
            std::fs::create_dir_all(folder)?;
        }
        let partial = path.with_extension(format!("{}.new", std::process::id()));
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create(true).truncate(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
        let mut file = options.open(&partial)?;
        file.write_all(&bytes)?;
        file.sync_all()?;
        // WHY: a link fails when another process was first, where a rename would replace its secret.
        let linked = std::fs::hard_link(&partial, path);
        std::fs::remove_file(&partial)?;
        match linked {
            Err(error) if error.kind() == ErrorKind::AlreadyExists => Self::load_or_create(path),
            Err(error) => Err(error),
            Ok(()) => Ok(Self(bytes)),
        }
    }

    /// A key for one purpose. Keys of different purposes say nothing about each other.
    pub fn derive(&self, purpose: &str) -> [u8; 32] {
        // WHY: HMAC fills a short key with zeros, and its type wants the whole block.
        let mut block = [0; 64];
        block[..32].copy_from_slice(&self.0);
        <Hmac<Sha256> as KeyInit>::new(&block.into())
            .chain_update(b"lattice.packs.v1\0")
            .chain_update(purpose.as_bytes())
            .finalize()
            .into_bytes()
            .into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_secret_stays_the_same_and_private() -> std::io::Result<()> {
        let folder = tempfile::tempdir()?;
        let path = folder.path().join("packs/install.key");
        let first = InstallSecret::load_or_create(&path)?;
        let second = InstallSecret::load_or_create(&path)?;
        assert_eq!(first.derive("a"), second.derive("a"));
        assert_ne!(first.derive("a"), first.derive("b"));
        assert_eq!(format!("{first:?}"), "InstallSecret");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                std::fs::metadata(&path)?.permissions().mode() & 0o777,
                0o600
            );
        }
        std::fs::write(&path, b"short")?;
        assert!(InstallSecret::load_or_create(&path).is_err());
        Ok(())
    }
}

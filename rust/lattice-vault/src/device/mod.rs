//! Keystores of the operating system that can hold the key of this device.

mod software;

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "macos")]
mod macos;
#[cfg(windows)]
mod windows;

use std::path::Path;

use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

use crate::VaultError;

pub use software::Software;

/// Names one keystore, for tests and for computers without a login session.
pub const KEYSTORE_ENV: &str = "LATTICEAI_VAULT_KEYSTORE";

/// Where the key of this device lives, best first.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Keystore {
    /// The Secure Enclave of a Mac: the key cannot leave the chip.
    SecureEnclave,
    /// The TPM of a Windows computer: the key cannot leave the chip.
    Tpm,
    /// Keychain, DPAPI or Secret Service: released to the signed-in user.
    SystemKeystore,
    /// A private file beside the data. It stops nobody who can read the whole folder.
    Software,
}

impl Keystore {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::SecureEnclave => "secure_enclave",
            Self::Tpm => "tpm",
            Self::SystemKeystore => "system_keystore",
            Self::Software => "software",
        }
    }

    pub fn in_hardware(self) -> bool {
        matches!(self, Self::SecureEnclave | Self::Tpm)
    }

    fn parse(text: &str) -> Option<Self> {
        [
            Self::SecureEnclave,
            Self::Tpm,
            Self::SystemKeystore,
            Self::Software,
        ]
        .into_iter()
        .find(|keystore| keystore.as_str() == text)
    }
}

/// Wraps a 32-byte secret so that only this device can open it.
pub trait DeviceKey: Send + Sync {
    fn keystore(&self) -> Keystore;

    /// Returns what the key file must keep. A store that holds the secret itself returns nothing.
    fn wrap(&self, label: &str, secret: &[u8]) -> Result<Vec<u8>, VaultError>;

    fn unwrap(&self, label: &str, wrapped: &[u8]) -> Result<Zeroizing<Vec<u8>>, VaultError>;

    /// Destroys the device's part. Without it `wrap`'s result opens nothing.
    fn forget(&self, label: &str) -> Result<(), VaultError>;
}

fn all(folder: &Path) -> Vec<Box<dyn DeviceKey>> {
    vec![
        #[cfg(target_os = "macos")]
        Box::new(macos::SecureEnclave),
        #[cfg(target_os = "macos")]
        Box::new(macos::Keychain),
        #[cfg(windows)]
        Box::new(windows::Tpm),
        #[cfg(windows)]
        Box::new(windows::DataProtection),
        #[cfg(target_os = "linux")]
        Box::new(linux::SecretService),
        Box::new(Software::new(folder)),
    ]
}

fn chosen() -> Result<Option<Keystore>, VaultError> {
    match std::env::var(KEYSTORE_ENV) {
        Ok(name) if !name.trim().is_empty() => Keystore::parse(name.trim())
            .map(Some)
            .ok_or_else(|| VaultError::Unsupported(format!("no keystore is called {name}"))),
        _ => Ok(None),
    }
}

/// Wraps `secret` with the best keystore that gives it back on this device.
pub fn wrap_with_best(
    folder: &Path,
    label: &str,
    secret: &[u8],
) -> Result<(Keystore, Vec<u8>), VaultError> {
    let chosen = chosen()?;
    let mut last = VaultError::Unsupported("no keystore".into());
    for store in all(folder) {
        if chosen.is_some_and(|only| only != store.keystore()) {
            continue;
        }
        let tried = store.wrap(label, secret).and_then(|wrapped| {
            let back = store.unwrap(label, &wrapped)?;
            if back.as_slice() == secret {
                Ok(wrapped)
            } else {
                Err(VaultError::Keystore(
                    "a stored key came back changed".into(),
                ))
            }
        });
        match tried {
            Ok(wrapped) => return Ok((store.keystore(), wrapped)),
            Err(error) => {
                let _ = store.forget(label);
                last = error;
            }
        }
    }
    Err(last)
}

/// The keystore that a key file names.
pub fn named(folder: &Path, keystore: Keystore) -> Result<Box<dyn DeviceKey>, VaultError> {
    all(folder)
        .into_iter()
        .find(|store| store.keystore() == keystore)
        .ok_or_else(|| {
            VaultError::Unsupported(format!(
                "the key was kept in {}, which this computer does not have",
                keystore.as_str()
            ))
        })
}

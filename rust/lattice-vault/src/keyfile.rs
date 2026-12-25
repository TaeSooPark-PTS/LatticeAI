use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::device::Keystore;
use crate::error::io as io_error;
use crate::recovery::Cost;
use crate::sealed::replace;
use crate::VaultError;

pub const KEY_FOLDER: &str = "vault";
pub const KEY_FILE: &str = "keys.json";
pub(crate) const SCHEMA: &str = "lattice.vault.v1";

/// What the next start still has to do to the databases.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Intent {
    /// Every database is, or becomes, encrypted under the newest key.
    #[default]
    Protect,
    /// Encrypted databases move to the newest key and the older keys are then destroyed.
    ChangeKey,
    /// Databases go back to plain files and the key file is then removed.
    Remove,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub(crate) enum Lock {
    Device {
        keystore: Keystore,
        label: String,
        #[serde(with = "text")]
        wrapped: Vec<u8>,
    },
    Recovery {
        #[serde(with = "text")]
        salt: Vec<u8>,
        cost: Cost,
    },
    Passkey {
        id: String,
        rp_id: String,
        #[serde(with = "text")]
        salt: Vec<u8>,
    },
}

/// One way in: a lock and the master key wrapped under what opens it.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct Entry {
    pub added_at: String,
    pub lock: Lock,
    #[serde(with = "text")]
    pub master: Vec<u8>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct KeyFile {
    pub schema: String,
    #[serde(with = "text")]
    pub vault: Vec<u8>,
    pub revision: u64,
    pub created_at: String,
    #[serde(default)]
    pub intent: Intent,
    pub entries: Vec<Entry>,
    #[serde(with = "text")]
    pub ring: Vec<u8>,
}

pub(crate) mod text {
    use base64::engine::general_purpose::STANDARD;
    use base64::Engine as _;
    use serde::{Deserialize, Deserializer, Serializer};

    pub fn serialize<S: Serializer>(bytes: &[u8], serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&STANDARD.encode(bytes))
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Vec<u8>, D::Error> {
        let text = String::deserialize(deserializer)?;
        STANDARD.decode(text).map_err(serde::de::Error::custom)
    }
}

pub(crate) fn folder(root: &Path) -> PathBuf {
    root.join(KEY_FOLDER)
}

pub(crate) fn path(root: &Path) -> PathBuf {
    folder(root).join(KEY_FILE)
}

impl KeyFile {
    pub fn read(root: &Path) -> Result<Option<Self>, VaultError> {
        let path = path(root);
        let bytes = match std::fs::read(&path) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(io_error("read", &path, &error)),
        };
        let file: Self = serde_json::from_slice(&bytes)
            .map_err(|error| VaultError::Damaged(format!("{}: {error}", path.display())))?;
        if file.schema != SCHEMA {
            return Err(VaultError::Unsupported(format!(
                "the key file has the format {}",
                file.schema
            )));
        }
        Ok(Some(file))
    }

    pub fn write(&self, root: &Path) -> Result<(), VaultError> {
        let folder = folder(root);
        std::fs::create_dir_all(&folder).map_err(|error| io_error("create", &folder, &error))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(0o700))
                .map_err(|error| io_error("protect", &folder, &error))?;
        }
        let bytes = serde_json::to_vec_pretty(self)
            .map_err(|error| VaultError::Damaged(error.to_string()))?;
        replace(&path(root), &bytes)
    }
}

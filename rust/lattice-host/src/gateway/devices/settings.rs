//! What the owner decided about other devices, and the secret key of this one.

use std::collections::BTreeMap;
use std::io::Write;
use std::net::Ipv4Addr;
use std::path::{Path, PathBuf};

use lattice_harness_api::security::{ProcessRole, SecretRef, SecretValue};
use lattice_ipc::KeychainSecretStore;
use lattice_sync::identity::DeviceKey;
use lattice_sync::{hex_id, parse_id, random, Id};
use serde::{Deserialize, Serialize};

pub const SETTINGS_FILE: &str = lattice_base::store::tables::state_files::DEVICE_SETTINGS;
pub const KEY_FILE: &str = lattice_base::store::tables::state_files::DEVICE_SYNC_KEY;
const KEY_STORE_ENV: &str = "LATTICEAI_DEVICE_KEY_STORE";
const SERVICE: &str = "ai.lattice.device";
const MOST_NAME: usize = 60;

/// The room of a relay that this device and one other share.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RelayRoom {
    pub url: String,
    pub session: String,
    pub token: String,
}

/// Everything is off until an administrator turns it on.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub enabled: bool,
    pub name: String,
    /// Where this device listens for paired devices.
    pub address: Ipv4Addr,
    /// The port, or 0 before one was chosen for good.
    pub port: u16,
    /// Lets this device work for paired devices.
    pub work_for_others: bool,
    /// Lets paired devices work for this one.
    pub ask_others: bool,
    /// How much space the large files of other devices may take here.
    pub files_mb: u64,
    pub relays: BTreeMap<String, RelayRoom>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            enabled: false,
            name: "Lattice AI".into(),
            address: Ipv4Addr::UNSPECIFIED,
            port: 0,
            work_for_others: false,
            ask_others: false,
            files_mb: 1024,
            relays: BTreeMap::new(),
        }
    }
}

/// Whether other devices can reach this one by an address like that.
fn is_near(address: Ipv4Addr) -> bool {
    address.is_unspecified()
        || address.is_loopback()
        || address.is_private()
        || address.is_link_local()
}

impl Settings {
    pub fn load(data_dir: &Path) -> Self {
        let path = data_dir.join(SETTINGS_FILE);
        match std::fs::read(&path) {
            Ok(bytes) => serde_json::from_slice(&bytes).unwrap_or_else(|error| {
                tracing::error!("the device settings are not readable: {error}");
                Self::default()
            }),
            Err(_) => Self::default(),
        }
    }

    pub fn save(&self, data_dir: &Path) -> std::io::Result<()> {
        let bytes = serde_json::to_vec_pretty(self)?;
        write_private(&data_dir.join(SETTINGS_FILE), &bytes)
    }

    /// Whether the way this device listens differs.
    pub fn listens_unlike(&self, other: &Self) -> bool {
        let way = |of: &Self| (of.enabled, of.address, of.port);
        way(self) != way(other)
    }

    /// Tidies the name, or tells why these settings cannot be used.
    pub fn checked(mut self) -> Result<Self, &'static str> {
        self.name = self.name.trim().chars().take(MOST_NAME).collect();
        if self.name.is_empty() {
            return Err("the device needs a name");
        }
        if !is_near(self.address) {
            return Err("the address must be one of the local network");
        }
        Ok(self)
    }
}

/// Replaces a file that only this user may read.
fn write_private(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let folder = path.parent().unwrap_or(Path::new("."));
    std::fs::create_dir_all(folder)?;
    // WHY: tempfile creates files that only their owner can read, and persist keeps that.
    let mut file = tempfile::NamedTempFile::new_in(folder)?;
    file.write_all(bytes)?;
    file.as_file().sync_all()?;
    file.persist(path)?;
    Ok(())
}

/// Where the secret key of this device is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum KeyStore {
    Keychain { data_dir: PathBuf },
    File(PathBuf),
}

impl KeyStore {
    /// The keychain of the system when there is one, and a file for this user otherwise.
    pub fn of(data_dir: &Path) -> Self {
        let file = data_dir.join(KEY_FILE);
        // WHY: the keychain asks again for every rebuilt program, so debug builds use a file.
        let wanted = !cfg!(debug_assertions)
            && std::env::var(KEY_STORE_ENV).map_or(true, |store| store != "file");
        if wanted && KeychainSecretStore::available() && !file.exists() {
            Self::Keychain {
                data_dir: data_dir.to_path_buf(),
            }
        } else {
            Self::File(file)
        }
    }

    pub fn label(&self) -> &'static str {
        match self {
            Self::Keychain { .. } => "keychain",
            Self::File(_) => "file",
        }
    }
}

fn keychain_entry(data_dir: &Path) -> SecretRef {
    let place = lattice_base::runtime::sha256_bytes(data_dir.to_string_lossy().as_bytes());
    SecretRef {
        service: SERVICE.into(),
        account: place[..16].into(),
    }
}

/// The key of this device, made on the first call.
pub fn device_key(store: &KeyStore) -> Result<DeviceKey, String> {
    let told = |error: &dyn std::fmt::Display| error.to_string();
    let fresh = || random().map_err(|error| told(&error));
    let secret: Id = match store {
        KeyStore::File(path) => match std::fs::read_to_string(path) {
            Ok(text) => parse_id(text.trim()).map_err(|error| told(&error))?,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                let secret = fresh()?;
                write_private(path, hex_id(secret).as_bytes()).map_err(|error| told(&error))?;
                secret
            }
            Err(error) => return Err(told(&error)),
        },
        KeyStore::Keychain { data_dir } => {
            let keychain = KeychainSecretStore::for_data_dir(data_dir);
            let entry = keychain_entry(data_dir);
            let role = ProcessRole::ModelBackend;
            match keychain.get_blocking(role, &entry) {
                Ok(found) => parse_id(found.expose()).map_err(|error| told(&error))?,
                Err(lattice_harness_api::HarnessError::NotFound { .. }) => {
                    let secret = fresh()?;
                    keychain
                        .put_blocking(role, &entry, &SecretValue::new(hex_id(secret)))
                        .map_err(|error| told(&error))?;
                    secret
                }
                Err(error) => return Err(told(&error)),
            }
        }
    };
    Ok(DeviceKey::from_secret(&secret))
}

/// The key of a device as people can compare it.
pub fn fingerprint(device: Id) -> String {
    let hex = lattice_base::runtime::sha256_bytes(&device);
    let groups: Vec<&str> = (0..4).map(|at| &hex[at * 4..at * 4 + 4]).collect();
    groups.join(":")
}

#[cfg(test)]
mod tests {
    use super::*;
    use lattice_sync::HardwareKey as _;

    #[test]
    fn nothing_is_on_before_it_is_turned_on_and_settings_survive() {
        let dir = tempfile::tempdir().unwrap();
        let mut settings = Settings::load(dir.path());
        assert!(!settings.enabled && !settings.work_for_others && !settings.ask_others);
        settings.enabled = true;
        settings.name = "  Desk  ".into();
        let settings = settings.checked().unwrap();
        settings.save(dir.path()).unwrap();
        assert_eq!(Settings::load(dir.path()), settings);
        assert_eq!(settings.name, "Desk");
        std::fs::write(dir.path().join(SETTINGS_FILE), "{").unwrap();
        assert!(!Settings::load(dir.path()).enabled);
    }

    #[test]
    fn a_device_listens_only_on_the_local_network() {
        let on = |address: [u8; 4]| Settings {
            address: address.into(),
            ..Settings::default()
        };
        for near in [
            [0, 0, 0, 0],
            [127, 0, 0, 1],
            [192, 168, 1, 4],
            [10, 0, 0, 1],
        ] {
            assert!(on(near).checked().is_ok());
        }
        assert!(on([8, 8, 8, 8]).checked().is_err());
        let nameless = Settings {
            name: " ".into(),
            ..Settings::default()
        };
        assert!(nameless.checked().is_err());
    }

    #[test]
    fn the_key_file_is_private_and_gives_the_same_device_again() {
        let dir = tempfile::tempdir().unwrap();
        let store = KeyStore::of(dir.path());
        assert_eq!(store.label(), "file");
        let key = device_key(&store).unwrap();
        assert_eq!(device_key(&store).unwrap().public(), key.public());
        assert_eq!(fingerprint(key.public()).len(), 19);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let kept = std::fs::metadata(dir.path().join(KEY_FILE)).unwrap();
            assert_eq!(kept.permissions().mode() & 0o077, 0);
        }
        std::fs::write(dir.path().join(KEY_FILE), "nonsense").unwrap();
        assert!(device_key(&store).is_err());
    }
}

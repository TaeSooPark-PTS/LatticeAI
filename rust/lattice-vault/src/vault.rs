use std::path::{Path, PathBuf};
use std::sync::RwLock;

use zeroize::Zeroizing;

use crate::device::{self, Keystore};
use crate::keyfile::{Entry, Intent, KeyFile, Lock, SCHEMA};
use crate::keyring::{Held, Keyring, Passkey, RevokedScope};
use crate::recovery::{self, Cost};
use crate::secret::{random, KeyId};
use crate::{keyfile, sealed, Key, VaultError};

/// How a data folder can be opened, without any secret in it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WayIn {
    Device(Keystore),
    Recovery,
    Passkey {
        id: String,
        rp_id: String,
        salt: Vec<u8>,
    },
}

struct State {
    file: KeyFile,
    master: Key,
    ring: Keyring,
}

/// An opened data folder.
pub struct Vault {
    root: PathBuf,
    state: RwLock<State>,
}

/// An opened data folder together with the recovery code that was just made for it.
pub struct Opened {
    pub vault: Vault,
    /// Shown once. It is not stored anywhere.
    pub recovery_code: Zeroizing<String>,
}

impl std::fmt::Debug for Vault {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Vault({})", self.root.display())
    }
}

fn context(vault: &[u8], part: &str) -> Vec<u8> {
    let mut context = part.as_bytes().to_vec();
    context.extend_from_slice(vault);
    context
}

fn wrap(kek: &Key, vault: &[u8], master: &Key) -> Result<Vec<u8>, VaultError> {
    sealed::seal(kek, &context(vault, "master"), master.bytes())
}

fn unwrap(kek: &Key, vault: &[u8], entry: &Entry) -> Result<Key, VaultError> {
    let bytes = Zeroizing::new(sealed::open(kek, &context(vault, "master"), &entry.master)?);
    Key::from_slice(&bytes)
}

fn device_entry(root: &Path, vault: &[u8], master: &Key, now: &str) -> Result<Entry, VaultError> {
    let label = format!("{:016x}", u64::from_be_bytes(random::<8>()?));
    let kek = Key::random()?;
    let (keystore, wrapped) = device::wrap_with_best(&keyfile::folder(root), &label, kek.bytes())?;
    Ok(Entry {
        added_at: now.into(),
        master: wrap(&kek, vault, master)?,
        lock: Lock::Device {
            keystore,
            label,
            wrapped,
        },
    })
}

fn recovery_entry(
    vault: &[u8],
    master: &Key,
    now: &str,
) -> Result<(Entry, Zeroizing<String>), VaultError> {
    let code = recovery::new_code()?;
    let salt = random::<16>()?.to_vec();
    let cost = Cost::default();
    let kek = recovery::key(&code, &salt, cost)?;
    let entry = Entry {
        added_at: now.into(),
        master: wrap(&kek, vault, master)?,
        lock: Lock::Recovery { salt, cost },
    };
    Ok((entry, code))
}

fn passkey_kek(prf: &[u8], salt: &[u8]) -> Result<Key, VaultError> {
    Ok(Key::from_slice(prf)?.derive(salt, "lattice.passkey.v1"))
}

fn forget_device(root: &Path, lock: &Lock) {
    if let Lock::Device {
        keystore, label, ..
    } = lock
    {
        if let Ok(store) = device::named(&keyfile::folder(root), *keystore) {
            let _ = store.forget(label);
        }
    }
}

impl State {
    fn store(&mut self, root: &Path) -> Result<(), VaultError> {
        let mut file = self.file.clone();
        file.revision += 1;
        file.ring = sealed::seal(
            &self.master,
            &context(&file.vault, "ring"),
            &self.ring.encode()?,
        )?;
        file.write(root)?;
        self.file = file;
        Ok(())
    }
}

impl Vault {
    /// Whether `root` has a key file.
    pub fn exists(root: &Path) -> bool {
        keyfile::path(root).is_file()
    }

    /// The ways to open `root`, read without opening it.
    pub fn ways_in(root: &Path) -> Result<Vec<WayIn>, VaultError> {
        Ok(KeyFile::read(root)?
            .map(|file| ways(&file))
            .unwrap_or_default())
    }

    /// Makes new keys for `root`. Nothing is encrypted yet.
    pub fn create(root: &Path, now: &str) -> Result<Opened, VaultError> {
        if Self::exists(root) {
            return Err(VaultError::Invalid(
                "this data folder is already protected".into(),
            ));
        }
        let vault = random::<16>()?.to_vec();
        let master = Key::random()?;
        let device = device_entry(root, &vault, &master, now)?;
        let (recovery, recovery_code) = recovery_entry(&vault, &master, now)?;
        let mut state = State {
            file: KeyFile {
                schema: SCHEMA.into(),
                vault,
                revision: 0,
                created_at: now.into(),
                intent: Intent::Protect,
                entries: vec![device, recovery],
                ring: Vec::new(),
            },
            master,
            ring: Keyring::new()?,
        };
        state.store(root)?;
        Ok(Opened {
            vault: Self {
                root: root.to_path_buf(),
                state: RwLock::new(state),
            },
            recovery_code,
        })
    }

    fn open_with(
        root: &Path,
        mut key_for: impl FnMut(&KeyFile, &Entry) -> Option<Result<Key, VaultError>>,
    ) -> Result<Self, VaultError> {
        let file = KeyFile::read(root)?
            .ok_or_else(|| VaultError::Invalid("this data folder is not protected".into()))?;
        let mut last = VaultError::WrongKey;
        for entry in &file.entries {
            let Some(kek) = key_for(&file, entry) else {
                continue;
            };
            match kek.and_then(|kek| unwrap(&kek, &file.vault, entry)) {
                Ok(master) => {
                    let ring = Zeroizing::new(sealed::open(
                        &master,
                        &context(&file.vault, "ring"),
                        &file.ring,
                    )?);
                    return Ok(Self {
                        root: root.to_path_buf(),
                        state: RwLock::new(State {
                            ring: Keyring::decode(&ring)?,
                            master,
                            file,
                        }),
                    });
                }
                Err(error) => last = error,
            }
        }
        Err(last)
    }

    /// Opens `root` with the key that this device keeps.
    pub fn open_on_device(root: &Path) -> Result<Self, VaultError> {
        let folder = keyfile::folder(root);
        Self::open_with(root, |_, entry| match &entry.lock {
            Lock::Device {
                keystore,
                label,
                wrapped,
            } => Some(
                device::named(&folder, *keystore)
                    .and_then(|store| store.unwrap(label, wrapped))
                    .and_then(|bytes| Key::from_slice(&bytes)),
            ),
            _ => None,
        })
    }

    pub fn open_with_code(root: &Path, code: &str) -> Result<Self, VaultError> {
        Self::open_with(root, |_, entry| match &entry.lock {
            Lock::Recovery { salt, cost } => Some(recovery::key(code, salt, *cost)),
            _ => None,
        })
    }

    /// Opens `root` with the secret that the passkey `id` returned for its salt.
    pub fn open_with_passkey(root: &Path, id: &str, prf: &[u8]) -> Result<Self, VaultError> {
        Self::open_with(root, |_, entry| match &entry.lock {
            Lock::Passkey {
                id: entry_id, salt, ..
            } if entry_id == id => Some(passkey_kek(prf, salt)),
            _ => None,
        })
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    fn read(&self) -> std::sync::RwLockReadGuard<'_, State> {
        self.state
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Changes the key file and keeps the earlier state when it cannot be stored.
    fn change<T>(
        &self,
        work: impl FnOnce(&mut State) -> Result<T, VaultError>,
    ) -> Result<T, VaultError> {
        let mut state = self
            .state
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let mut next = State {
            file: state.file.clone(),
            master: state.master.clone(),
            ring: state.ring.clone(),
        };
        let result = work(&mut next)?;
        next.store(&self.root)?;
        *state = next;
        Ok(result)
    }

    pub fn intent(&self) -> Intent {
        self.read().file.intent
    }

    pub fn set_intent(&self, intent: Intent) -> Result<(), VaultError> {
        self.change(|state| {
            state.file.intent = intent;
            Ok(())
        })
    }

    pub fn ways(&self) -> Vec<WayIn> {
        ways(&self.read().file)
    }

    pub fn created_at(&self) -> String {
        self.read().file.created_at.clone()
    }

    /// Puts the key of this computer into the key file, in place of any other device key.
    pub fn trust_this_device(&self, now: &str) -> Result<Keystore, VaultError> {
        let (old, keystore) = self.change(|state| {
            let entry = device_entry(&self.root, &state.file.vault, &state.master, now)?;
            let Lock::Device { keystore, .. } = entry.lock else {
                return Err(VaultError::Keystore("no device key was made".into()));
            };
            let (old, kept): (Vec<_>, Vec<_>) = std::mem::take(&mut state.file.entries)
                .into_iter()
                .partition(|entry| matches!(entry.lock, Lock::Device { .. }));
            state.file.entries = kept;
            state.file.entries.insert(0, entry);
            Ok((old, keystore))
        })?;
        old.iter()
            .for_each(|entry| forget_device(&self.root, &entry.lock));
        Ok(keystore)
    }

    /// Replaces the recovery code. The old one stops working.
    pub fn new_recovery_code(&self, now: &str) -> Result<Zeroizing<String>, VaultError> {
        self.change(|state| {
            let (entry, code) = recovery_entry(&state.file.vault, &state.master, now)?;
            state
                .file
                .entries
                .retain(|entry| !matches!(entry.lock, Lock::Recovery { .. }));
            state.file.entries.push(entry);
            Ok(code)
        })
    }

    pub fn passkeys(&self) -> Vec<Passkey> {
        self.read().ring.passkeys.clone()
    }

    /// Registers a passkey. With `secret` (its salt and the PRF result) it can also open the folder.
    pub fn add_passkey(
        &self,
        passkey: Passkey,
        secret: Option<(&[u8], &[u8])>,
        now: &str,
    ) -> Result<(), VaultError> {
        self.change(|state| {
            if state
                .ring
                .passkeys
                .iter()
                .any(|known| known.id == passkey.id)
            {
                return Err(VaultError::Invalid(
                    "this security key is already registered".into(),
                ));
            }
            if let Some((salt, prf)) = secret {
                let kek = passkey_kek(prf, salt)?;
                state.file.entries.push(Entry {
                    added_at: now.into(),
                    master: wrap(&kek, &state.file.vault, &state.master)?,
                    lock: Lock::Passkey {
                        id: passkey.id.clone(),
                        rp_id: passkey.rp_id.clone(),
                        salt: salt.to_vec(),
                    },
                });
            }
            state.ring.passkeys.push(passkey);
            Ok(())
        })
    }

    pub fn remove_passkey(&self, id: &str) -> Result<bool, VaultError> {
        self.change(|state| {
            let before = state.ring.passkeys.len();
            state.ring.passkeys.retain(|passkey| passkey.id != id);
            state.file.entries.retain(
                |entry| !matches!(&entry.lock, Lock::Passkey { id: held, .. } if held == id),
            );
            state.ring.signs_risky &= !state.ring.passkeys.is_empty();
            Ok(state.ring.passkeys.len() < before)
        })
    }

    /// Whether a risky action needs the signature of one of the registered passkeys.
    pub fn signs_risky(&self) -> bool {
        self.read().ring.signs_risky
    }

    pub fn set_signs_risky(&self, required: bool) -> Result<(), VaultError> {
        self.change(|state| {
            if required && state.ring.passkeys.is_empty() {
                return Err(VaultError::Invalid("no security key is registered".into()));
            }
            state.ring.signs_risky = required;
            Ok(())
        })
    }

    /// Stores the signature counter that the passkey `id` just reported.
    pub fn note_passkey_use(&self, id: &str, counter: u32) -> Result<(), VaultError> {
        self.change(|state| {
            if let Some(passkey) = state
                .ring
                .passkeys
                .iter_mut()
                .find(|passkey| passkey.id == id)
            {
                passkey.counter = counter;
            }
            Ok(())
        })
    }

    /// Sixteen bytes for the start of a new database file. The first four name the key.
    pub fn new_database_salt(&self) -> Result<[u8; 16], VaultError> {
        let mut salt = random::<16>()?;
        salt[..4].copy_from_slice(&self.read().ring.data[0].id.0);
        Ok(salt)
    }

    /// The raw key of the database whose file starts with `salt`.
    pub fn database_key(&self, salt: &[u8; 16]) -> Result<Key, VaultError> {
        let id = KeyId([salt[0], salt[1], salt[2], salt[3]]);
        self.read()
            .ring
            .data
            .iter()
            .find(|held| held.id == id)
            .map(|held| held.key.derive(salt, "lattice.database.v1"))
            .ok_or_else(|| VaultError::Destroyed(format!("a database (key {id})")))
    }

    /// Whether a database file that starts with `salt` uses the newest key.
    pub fn is_current(&self, salt: &[u8; 16]) -> bool {
        salt[..4] == self.read().ring.data[0].id.0
    }

    /// Adds a new database key and asks the next start to move every database to it.
    pub fn begin_key_change(&self) -> Result<(), VaultError> {
        self.change(|state| {
            state.ring.data.insert(0, Held::new(Key::random()?));
            state.file.intent = Intent::ChangeKey;
            Ok(())
        })
    }

    /// Destroys every database key but the newest, once no file needs them.
    pub fn finish_key_change(&self) -> Result<usize, VaultError> {
        self.change(|state| {
            let dropped = state.ring.data.len() - 1;
            state.ring.data.truncate(1);
            state.file.intent = Intent::Protect;
            Ok(dropped)
        })
    }

    /// The key for files that belong to no scope. It changes together with the database key.
    pub fn file_key(&self) -> Key {
        file_key(&self.read().ring.data[0].key)
    }

    /// The key of `scope`, made on first use.
    pub fn scope_key(&self, scope: &str) -> Result<Key, VaultError> {
        if let Some(held) = self.read().ring.scopes.get(scope) {
            return Ok(held.key.clone());
        }
        self.change(|state| {
            if let Some(held) = state.ring.scopes.get(scope) {
                return Ok(held.key.clone());
            }
            let held = Held::new(Key::random()?);
            let key = held.key.clone();
            state.ring.scopes.insert(scope.into(), held);
            Ok(key)
        })
    }

    /// The key of `scope` when it was made and not destroyed.
    pub fn scope_key_if_any(&self, scope: &str) -> Option<Key> {
        let state = self.read();
        state.ring.scopes.get(scope).map(|held| held.key.clone())
    }

    /// The key that a sealed file names, whichever scope it belongs to.
    pub fn key_named(&self, id: KeyId) -> Result<Key, VaultError> {
        let state = self.read();
        if let Some(held) = state.ring.scopes.values().find(|held| held.id == id) {
            return Ok(held.key.clone());
        }
        let files = state.ring.data.iter().map(|held| file_key(&held.key));
        if let Some(key) = files.into_iter().find(|key| key.id() == id) {
            return Ok(key);
        }
        let name = id.to_string();
        Err(state
            .ring
            .revoked
            .iter()
            .find(|gone| gone.key == name)
            .map_or(VaultError::WrongKey, |gone| {
                VaultError::Destroyed(gone.scope.clone())
            }))
    }

    pub fn revoked(&self) -> Vec<RevokedScope> {
        self.read().ring.revoked.clone()
    }

    /// Destroys the keys of these scopes at once, and moves the key ring to a new master key.
    ///
    /// The old key file opens nothing on this device any more, because the device key that opened
    /// it is destroyed too. A copy of the old key file still opens with the old recovery code, so
    /// a new code is made and the old one has to be thrown away. Passkeys keep signing, but have to
    /// be added again before they can open the folder.
    pub fn destroy_scopes(
        &self,
        scopes: &[&str],
        now: &str,
    ) -> Result<Zeroizing<String>, VaultError> {
        let (old, code) = self.change(|state| {
            for scope in scopes {
                if let Some(held) = state.ring.scopes.remove(*scope) {
                    state.ring.revoked.push(RevokedScope {
                        scope: (*scope).into(),
                        key: held.id.to_string(),
                        at: now.into(),
                    });
                }
            }
            state.master = Key::random()?;
            let device = device_entry(&self.root, &state.file.vault, &state.master, now)?;
            let (recovery, code) = recovery_entry(&state.file.vault, &state.master, now)?;
            let old = std::mem::replace(&mut state.file.entries, vec![device, recovery]);
            Ok((old, code))
        })?;
        old.iter()
            .for_each(|entry| forget_device(&self.root, &entry.lock));
        Ok(code)
    }

    /// Removes the key file and the device key. Call it only when nothing is encrypted any more.
    pub fn remove(&self) -> Result<(), VaultError> {
        let entries = self.read().file.entries.clone();
        let path = keyfile::path(&self.root);
        std::fs::remove_file(&path).map_err(|error| crate::error::io("remove", &path, &error))?;
        entries
            .iter()
            .for_each(|entry| forget_device(&self.root, &entry.lock));
        Ok(())
    }
}

fn file_key(data: &Key) -> Key {
    data.derive(&[], "lattice.files.v1")
}

fn ways(file: &KeyFile) -> Vec<WayIn> {
    file.entries
        .iter()
        .map(|entry| match &entry.lock {
            Lock::Device { keystore, .. } => WayIn::Device(*keystore),
            Lock::Recovery { .. } => WayIn::Recovery,
            Lock::Passkey { id, rp_id, salt } => WayIn::Passkey {
                id: id.clone(),
                rp_id: rp_id.clone(),
                salt: salt.clone(),
            },
        })
        .collect()
}

#[cfg(test)]
mod tests;

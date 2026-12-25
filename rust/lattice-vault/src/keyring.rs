use std::collections::BTreeMap;

use base64::engine::general_purpose::STANDARD;
use base64::Engine as _;
use serde::{Deserialize, Serialize};
use zeroize::{Zeroize, Zeroizing};

use crate::secret::KeyId;
use crate::{Key, VaultError};

/// A security key or passkey that was registered while the data folder was open.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Passkey {
    /// The credential id, in URL-safe base64 without padding.
    pub id: String,
    pub label: String,
    /// The public key as the authenticator gave it, in COSE form.
    pub public_key: Vec<u8>,
    pub counter: u32,
    pub rp_id: String,
    pub added_at: String,
}

/// A scope whose key was destroyed. Only the name of the key stays.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RevokedScope {
    pub scope: String,
    pub key: String,
    pub at: String,
}

#[derive(Clone, Debug)]
pub(crate) struct Held {
    pub id: KeyId,
    pub key: Key,
}

impl Held {
    pub fn new(key: Key) -> Self {
        Self { id: key.id(), key }
    }
}

/// What the master key protects.
#[derive(Clone, Debug)]
pub(crate) struct Keyring {
    /// Database keys, newest first. More than one is held only while files move to a new key.
    pub data: Vec<Held>,
    pub scopes: BTreeMap<String, Held>,
    pub revoked: Vec<RevokedScope>,
    pub passkeys: Vec<Passkey>,
    /// Whether a risky action needs the signature of one of the passkeys.
    pub signs_risky: bool,
}

#[derive(Serialize, Deserialize)]
struct Stored {
    data: Vec<String>,
    scopes: BTreeMap<String, String>,
    revoked: Vec<RevokedScope>,
    passkeys: Vec<Passkey>,
    #[serde(default)]
    signs_risky: bool,
}

impl Drop for Stored {
    fn drop(&mut self) {
        self.data.iter_mut().for_each(Zeroize::zeroize);
        self.scopes.values_mut().for_each(Zeroize::zeroize);
    }
}

fn held(text: &str) -> Result<Held, VaultError> {
    let bytes = Zeroizing::new(
        STANDARD
            .decode(text)
            .map_err(|_| VaultError::Damaged("a key in the key ring".into()))?,
    );
    Ok(Held::new(Key::from_slice(&bytes)?))
}

impl Keyring {
    pub fn new() -> Result<Self, VaultError> {
        Ok(Self {
            data: vec![Held::new(Key::random()?)],
            scopes: BTreeMap::new(),
            revoked: Vec::new(),
            passkeys: Vec::new(),
            signs_risky: false,
        })
    }

    pub fn encode(&self) -> Result<Zeroizing<Vec<u8>>, VaultError> {
        let stored = Stored {
            data: self
                .data
                .iter()
                .map(|held| STANDARD.encode(held.key.bytes()))
                .collect(),
            scopes: self
                .scopes
                .iter()
                .map(|(scope, held)| (scope.clone(), STANDARD.encode(held.key.bytes())))
                .collect(),
            revoked: self.revoked.clone(),
            passkeys: self.passkeys.clone(),
            signs_risky: self.signs_risky,
        };
        serde_json::to_vec(&stored)
            .map(Zeroizing::new)
            .map_err(|error| VaultError::Damaged(error.to_string()))
    }

    pub fn decode(bytes: &[u8]) -> Result<Self, VaultError> {
        let stored: Stored = serde_json::from_slice(bytes)
            .map_err(|_| VaultError::Damaged("the key ring cannot be read".into()))?;
        let data = stored
            .data
            .iter()
            .map(|text| held(text))
            .collect::<Result<Vec<_>, _>>()?;
        if data.is_empty() {
            return Err(VaultError::Damaged("the key ring holds no key".into()));
        }
        Ok(Self {
            data,
            scopes: stored
                .scopes
                .iter()
                .map(|(scope, text)| Ok((scope.clone(), held(text)?)))
                .collect::<Result<_, VaultError>>()?,
            revoked: stored.revoked.clone(),
            passkeys: stored.passkeys.clone(),
            signs_risky: stored.signs_risky,
        })
    }
}

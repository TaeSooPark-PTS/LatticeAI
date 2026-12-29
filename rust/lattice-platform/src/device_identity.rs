use std::path::Path;

use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use ed25519_dalek::{Signer, SigningKey};
use lattice_base::pyjson::OrderedMap;
use serde_json::json;

use crate::portability::kdf::hmac_sha256;

pub struct DeviceIdentity {
    signing: SigningKey,
    storage: &'static str,
}

impl DeviceIdentity {
    /// The saved key of this device, or a new one. A saved key that cannot be read stays as it is,
    /// and a key that is not saved serves only until this process ends.
    pub fn load_or_create(key_file: &Path) -> Self {
        let read = match lattice_vault::files::read_to_string(key_file) {
            Ok(text) => decode_b64(text.trim())
                .and_then(|bytes| <[u8; 32]>::try_from(bytes).ok())
                .ok_or_else(|| std::io::Error::other("the saved key is damaged")),
            Err(error) => Err(error),
        };
        let (bytes, storage) = match read {
            Ok(bytes) => (bytes, "file"),
            Err(error) => {
                let mut bytes = [0u8; 32];
                let _ = getrandom::fill(&mut bytes);
                let saved = if error.kind() == std::io::ErrorKind::NotFound {
                    save_key(key_file, &bytes)
                } else {
                    Err(error)
                };
                match saved {
                    Ok(()) => (bytes, "file"),
                    Err(error) => {
                        tracing::error!(%error, "the key of this device could not be read or saved");
                        (bytes, "memory")
                    }
                }
            }
        };
        Self {
            signing: SigningKey::from_bytes(&bytes),
            storage,
        }
    }

    pub fn public_key_b64(&self) -> String {
        encode_b64(self.signing.verifying_key().as_bytes())
    }

    pub fn fingerprint(&self) -> String {
        fingerprint_of_raw(self.signing.verifying_key().as_bytes())
    }

    pub fn describe(&self) -> OrderedMap {
        let mut map = OrderedMap::new();
        map.insert("fingerprint", json!(self.fingerprint()));
        map.insert("public_key", json!(self.public_key_b64()));
        map.insert("algorithm", json!("ed25519"));
        map.insert("storage", json!(self.storage));
        map
    }

    pub fn share_device(&self) -> OrderedMap {
        let mut map = OrderedMap::new();
        map.insert("fingerprint", json!(self.fingerprint()));
        map.insert("public_key", json!(self.public_key_b64()));
        map.insert("algorithm", json!("ed25519"));
        map
    }

    pub fn sign(&self, payload: &[u8]) -> String {
        encode_b64(&self.signing.sign(payload).to_bytes())
    }

    /// A secret that only this device can derive, the same one each time for the same `about`.
    pub fn secret_for(&self, purpose: &str, about: &[&str]) -> [u8; 32] {
        let mut message = Vec::new();
        for part in [purpose].iter().chain(about) {
            message.extend((part.len() as u64).to_be_bytes());
            message.extend(part.as_bytes());
        }
        hmac_sha256(self.signing.as_bytes(), &message)
    }

    pub fn x25519_secret_scalar(&self) -> [u8; 32] {
        self.signing.to_scalar_bytes()
    }

    pub fn x25519_public_bytes(&self) -> [u8; 32] {
        self.signing.verifying_key().to_montgomery().to_bytes()
    }

    pub fn x25519_public_key_b64(&self) -> String {
        encode_b64(&self.x25519_public_bytes())
    }
}

fn save_key(key_file: &Path, bytes: &[u8; 32]) -> std::io::Result<()> {
    if let Some(parent) = key_file.parent() {
        std::fs::create_dir_all(parent)?;
    }
    lattice_vault::files::write(key_file, encode_b64(bytes))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(key_file, std::fs::Permissions::from_mode(0o600))?;
    }
    Ok(())
}

pub fn hex_sha256(bytes: &[u8]) -> String {
    lattice_base::runtime::sha256_bytes(bytes)
}

pub fn encode_b64(bytes: &[u8]) -> String {
    URL_SAFE_NO_PAD.encode(bytes)
}

pub fn decode_b64(text: &str) -> Option<Vec<u8>> {
    let text = text.trim();
    if let Ok(raw) = URL_SAFE_NO_PAD.decode(text) {
        return Some(raw);
    }
    let pad = (4 - text.len() % 4) % 4;
    let mut padded = text.to_string();
    padded.extend(std::iter::repeat_n('=', pad));
    base64::engine::general_purpose::URL_SAFE
        .decode(&padded)
        .ok()
        .or_else(|| {
            base64::engine::general_purpose::STANDARD
                .decode(padded)
                .ok()
        })
}

pub fn fingerprint_of_raw(raw: &[u8]) -> String {
    let digest = hex_sha256(raw);
    digest
        .as_bytes()
        .chunks(4)
        .take(4)
        .map(|c| std::str::from_utf8(c).unwrap_or("0000"))
        .collect::<Vec<_>>()
        .join(":")
}

//! Ed25519 signatures, and the interface to whoever keeps the trusted keys.
//!
//! This crate never decides which keys are trusted and never stores a private key. The
//! application implements [`KeyRing`] over its own storage.

use std::collections::HashMap;

use ed25519_dalek::{Signature, Signer as _, SigningKey, VerifyingKey};

use crate::bundle::BundleKind;
use crate::checksum::Checksum;

/// A key that may sign bundles.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrustedKey {
    pub public_key: [u8; 32],
    /// Shown to the owner when they install.
    pub publisher: String,
    /// What it may sign.
    pub kinds: Vec<BundleKind>,
    pub revoked: bool,
    /// Bundles of this key count only with a proof from a transparency log.
    pub needs_log: bool,
}

/// The keys that the owner trusts.
pub trait KeyRing {
    /// Finds a key by [`key_id`], also a revoked one.
    fn find(&self, key_id: &Checksum) -> Option<TrustedKey>;

    /// Public key of the transparency log with this name.
    fn log(&self, origin: &str) -> Option<[u8; 32]>;

    /// True for a single bundle that was taken back while its key stays good.
    fn is_revoked_bundle(&self, _digest: &Checksum) -> bool {
        false
    }
}

/// Name of a public key: its checksum.
pub fn key_id(public_key: &[u8; 32]) -> Checksum {
    Checksum::of(public_key)
}

/// Makes signatures. Release tooling may keep the key in hardware.
pub trait Signer {
    fn public_key(&self) -> [u8; 32];
    fn sign(&self, message: &[u8]) -> std::io::Result<[u8; 64]>;
}

/// [`Signer`] over a key in memory. The key is wiped when this is dropped.
pub struct Ed25519Signer(SigningKey);

impl Ed25519Signer {
    pub fn from_seed(seed: &[u8; 32]) -> Self {
        Self(SigningKey::from_bytes(seed))
    }
}

impl Signer for Ed25519Signer {
    fn public_key(&self) -> [u8; 32] {
        self.0.verifying_key().to_bytes()
    }

    fn sign(&self, message: &[u8]) -> std::io::Result<[u8; 64]> {
        Ok(self.0.sign(message).to_bytes())
    }
}

/// Checks a signature, and refuses weak keys and every second form of the same signature.
pub fn is_valid(public_key: &[u8; 32], message: &[u8], signature: &[u8]) -> bool {
    let Ok(signature) = <[u8; 64]>::try_from(signature) else {
        return false;
    };
    VerifyingKey::from_bytes(public_key).is_ok_and(|key| {
        key.verify_strict(message, &Signature::from_bytes(&signature))
            .is_ok()
    })
}

/// [`KeyRing`] over a fixed list, for the keys that ship with the application and for tests.
#[derive(Debug, Clone, Default)]
pub struct StaticKeys {
    pub keys: Vec<TrustedKey>,
    pub logs: HashMap<String, [u8; 32]>,
    pub revoked_bundles: Vec<Checksum>,
}

impl KeyRing for StaticKeys {
    fn find(&self, id: &Checksum) -> Option<TrustedKey> {
        self.keys
            .iter()
            .find(|key| key_id(&key.public_key) == *id)
            .cloned()
    }

    fn log(&self, origin: &str) -> Option<[u8; 32]> {
        self.logs.get(origin).copied()
    }

    fn is_revoked_bundle(&self, digest: &Checksum) -> bool {
        self.revoked_bundles.contains(digest)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn signatures_bind_key_and_message() -> std::io::Result<()> {
        let signer = Ed25519Signer::from_seed(&[3; 32]);
        let signature = signer.sign(b"text")?;
        assert!(is_valid(&signer.public_key(), b"text", &signature));
        assert!(!is_valid(&signer.public_key(), b"texT", &signature));
        assert!(!is_valid(&signer.public_key(), b"text", &signature[..63]));
        let other = Ed25519Signer::from_seed(&[4; 32]);
        assert!(!is_valid(&other.public_key(), b"text", &signature));
        let mut identity = [0; 32];
        identity[0] = 1;
        let mut forged = [0; 64];
        forged[0] = 1;
        assert!(!is_valid(&identity, b"text", &forged));
        Ok(())
    }
}

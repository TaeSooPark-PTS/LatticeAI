use security_framework::base::Error;
use security_framework::item::{ItemClass, ItemSearchOptions, Location, Reference, SearchResult};
use security_framework::key::{Algorithm, GenerateKeyOptions, KeyType, SecKey, Token};
use security_framework::passwords::{
    delete_generic_password, get_generic_password, set_generic_password,
};
use zeroize::Zeroizing;

use super::{DeviceKey, Keystore};
use crate::VaultError;

const SERVICE: &str = "ai.lattice.ltcai.vault";
const NOT_FOUND: i32 = -25300;

fn failed(what: &str, error: impl std::fmt::Display) -> VaultError {
    VaultError::Keystore(format!("{what}: {error}"))
}

/// A P-256 key made in the Secure Enclave. macOS keeps such a key only for an app that is signed
/// with a developer team, so other builds fall through to the Keychain.
pub(super) struct SecureEnclave;

impl SecureEnclave {
    fn name(label: &str) -> String {
        format!("{SERVICE}.{label}")
    }

    fn find(label: &str) -> Result<SecKey, VaultError> {
        let found = ItemSearchOptions::new()
            .class(ItemClass::key())
            .ignore_legacy_keychains()
            .label(&Self::name(label))
            .load_refs(true)
            .limit(1)
            .search()
            .map_err(|error| failed("Secure Enclave", error))?;
        found
            .into_iter()
            .find_map(|item| match item {
                SearchResult::Ref(Reference::Key(key)) => Some(key),
                _ => None,
            })
            .ok_or_else(|| VaultError::Keystore("the Secure Enclave key is gone".into()))
    }
}

impl DeviceKey for SecureEnclave {
    fn keystore(&self) -> Keystore {
        Keystore::SecureEnclave
    }

    fn wrap(&self, label: &str, secret: &[u8]) -> Result<Vec<u8>, VaultError> {
        let mut options = GenerateKeyOptions::default();
        options
            .set_key_type(KeyType::ec())
            .set_size_in_bits(256)
            .set_label(Self::name(label))
            .set_token(Token::SecureEnclave)
            .set_location(Location::DataProtectionKeychain);
        let key = SecKey::new(&options).map_err(|error| failed("Secure Enclave", error))?;
        let public = key
            .public_key()
            .ok_or_else(|| VaultError::Keystore("the Secure Enclave gave no public key".into()))?;
        public
            .encrypt_data(Algorithm::ECIESEncryptionCofactorX963SHA256AESGCM, secret)
            .map_err(|error| failed("Secure Enclave", error))
    }

    fn unwrap(&self, label: &str, wrapped: &[u8]) -> Result<Zeroizing<Vec<u8>>, VaultError> {
        Self::find(label)?
            .decrypt_data(Algorithm::ECIESEncryptionCofactorX963SHA256AESGCM, wrapped)
            .map(Zeroizing::new)
            .map_err(|error| failed("Secure Enclave", error))
    }

    fn forget(&self, label: &str) -> Result<(), VaultError> {
        match Self::find(label) {
            Ok(key) => key
                .delete()
                .map_err(|error| failed("Secure Enclave", error)),
            Err(_) => Ok(()),
        }
    }
}

pub(super) struct Keychain;

impl DeviceKey for Keychain {
    fn keystore(&self) -> Keystore {
        Keystore::SystemKeystore
    }

    fn wrap(&self, label: &str, secret: &[u8]) -> Result<Vec<u8>, VaultError> {
        set_generic_password(SERVICE, label, secret)
            .map(|()| Vec::new())
            .map_err(|error| failed("Keychain", error))
    }

    fn unwrap(&self, label: &str, _wrapped: &[u8]) -> Result<Zeroizing<Vec<u8>>, VaultError> {
        get_generic_password(SERVICE, label)
            .map(Zeroizing::new)
            .map_err(|error| failed("Keychain", error))
    }

    fn forget(&self, label: &str) -> Result<(), VaultError> {
        match delete_generic_password(SERVICE, label) {
            Ok(()) => Ok(()),
            Err(error) if Error::code(error) == NOT_FOUND => Ok(()),
            Err(error) => Err(failed("Keychain", error)),
        }
    }
}

use core_foundation::base::{CFType, TCFType, ToVoid};
use core_foundation::data::CFData;
use core_foundation::dictionary::CFDictionary;
use core_foundation::string::CFString;
use security_framework::base::Error;
use security_framework::item::{ItemClass, ItemSearchOptions, Location, Reference, SearchResult};
use security_framework::key::{Algorithm, GenerateKeyOptions, KeyType, SecKey, Token};
use security_framework::passwords::{
    delete_generic_password, get_generic_password, set_generic_password,
};
use security_framework_sys::item::{
    kSecAttrKeyClass, kSecAttrKeyClassPrivate, kSecAttrKeyType, kSecAttrKeyTypeECSECPrimeRandom,
    kSecAttrTokenID, kSecAttrTokenIDSecureEnclave,
};
use security_framework_sys::key::SecKeyCreateWithData;
use zeroize::Zeroizing;

use super::{DeviceKey, Keystore};
use crate::VaultError;

const SERVICE: &str = "ai.lattice.ltcai.vault";
/// Holds the sealed keys that only the Secure Enclave which made them can use.
const SEALED: &str = "ai.lattice.ltcai.vault.enclave";
/// The attribute that carries such a sealed key.
const SEALED_KEY: &str = "toid";
const NOT_FOUND: i32 = -25300;

fn failed(what: &str, error: impl std::fmt::Display) -> VaultError {
    VaultError::Keystore(format!("{what}: {error}"))
}

/// A P-256 key made in the Secure Enclave. macOS keeps such a key only for an app that is signed
/// with a developer team. Other builds keep the key as the chip sealed it in the Keychain: it is
/// of no use on another computer, and nothing opens what it wrapped once it is deleted there.
pub(super) struct SecureEnclave;

impl SecureEnclave {
    fn name(label: &str) -> String {
        format!("{SERVICE}.{label}")
    }

    fn options(label: &str) -> GenerateKeyOptions {
        let mut options = GenerateKeyOptions::default();
        options
            .set_key_type(KeyType::ec())
            .set_size_in_bits(256)
            .set_label(Self::name(label))
            .set_token(Token::SecureEnclave);
        options
    }

    fn make(label: &str) -> Result<SecKey, VaultError> {
        let mut kept = Self::options(label);
        kept.set_location(Location::DataProtectionKeychain);
        if let Ok(key) = SecKey::new(&kept) {
            return Ok(key);
        }
        let key =
            SecKey::new(&Self::options(label)).map_err(|error| failed("Secure Enclave", error))?;
        let name = CFString::from_static_string(SEALED_KEY);
        let sealed = key
            .attributes()
            .find(name.to_void())
            // SAFETY: the value is a live object of the dictionary, and its type is checked before use.
            .map(|value| unsafe { CFType::wrap_under_get_rule(*value) })
            .and_then(|value| value.downcast_into::<CFData>())
            .ok_or_else(|| VaultError::Keystore("the Secure Enclave gave no sealed key".into()))?;
        set_generic_password(SEALED, label, sealed.bytes())
            .map_err(|error| failed("Keychain", error))?;
        Ok(key)
    }

    fn sealed(label: &str) -> Result<SecKey, VaultError> {
        let sealed =
            get_generic_password(SEALED, label).map_err(|error| failed("Keychain", error))?;
        let sealed = CFData::from_buffer(&sealed);
        // SAFETY: the constants are live strings for the whole program, and wrapping retains them.
        let [kind, elliptic, class, private, token, enclave] = unsafe {
            [
                kSecAttrKeyType,
                kSecAttrKeyTypeECSECPrimeRandom,
                kSecAttrKeyClass,
                kSecAttrKeyClassPrivate,
                kSecAttrTokenID,
                kSecAttrTokenIDSecureEnclave,
            ]
            .map(|text| CFString::wrap_under_get_rule(text))
        };
        let attributes = CFDictionary::from_CFType_pairs(&[
            (kind, elliptic.as_CFType()),
            (class, private.as_CFType()),
            (token, enclave.as_CFType()),
            (CFString::from_static_string(SEALED_KEY), sealed.as_CFType()),
        ]);
        // SAFETY: both arguments outlive the call, and no error object is asked for.
        let key = unsafe {
            SecKeyCreateWithData(
                sealed.as_concrete_TypeRef(),
                attributes.as_concrete_TypeRef(),
                std::ptr::null_mut(),
            )
        };
        if key.is_null() {
            return Err(VaultError::Keystore(
                "the Secure Enclave refused its key".into(),
            ));
        }
        // SAFETY: the call gave a key that belongs to this program.
        Ok(unsafe { SecKey::wrap_under_create_rule(key) })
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
        let public = Self::make(label)?
            .public_key()
            .ok_or_else(|| VaultError::Keystore("the Secure Enclave gave no public key".into()))?;
        public
            .encrypt_data(Algorithm::ECIESEncryptionCofactorX963SHA256AESGCM, secret)
            .map_err(|error| failed("Secure Enclave", error))
    }

    fn unwrap(&self, label: &str, wrapped: &[u8]) -> Result<Zeroizing<Vec<u8>>, VaultError> {
        Self::sealed(label)
            .or_else(|_| Self::find(label))?
            .decrypt_data(Algorithm::ECIESEncryptionCofactorX963SHA256AESGCM, wrapped)
            .map(Zeroizing::new)
            .map_err(|error| failed("Secure Enclave", error))
    }

    fn forget(&self, label: &str) -> Result<(), VaultError> {
        delete(SEALED, label)?;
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
        delete(SERVICE, label)
    }
}

fn delete(service: &str, label: &str) -> Result<(), VaultError> {
    match delete_generic_password(service, label) {
        Ok(()) => Ok(()),
        Err(error) if Error::code(error) == NOT_FOUND => Ok(()),
        Err(error) => Err(failed("Keychain", error)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "writes to the login Keychain of a Mac with a Secure Enclave"]
    fn the_chip_opens_its_own_secret_until_the_key_is_forgotten() -> Result<(), VaultError> {
        let label = format!("test-{}", std::process::id());
        let secret = [7; 32];
        let wrapped = SecureEnclave.wrap(&label, &secret)?;
        let opened = SecureEnclave.unwrap(&label, &wrapped);
        SecureEnclave.forget(&label)?;
        assert_eq!(opened?.as_slice(), secret);
        assert!(SecureEnclave.unwrap(&label, &wrapped).is_err());
        Ok(())
    }
}

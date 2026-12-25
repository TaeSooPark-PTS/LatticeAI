use std::ptr::{null, null_mut};

use windows_sys::Win32::Foundation::{LocalFree, NTE_BAD_KEYSET};
use windows_sys::Win32::Security::Cryptography::{
    CryptProtectData, CryptUnprotectData, NCryptCreatePersistedKey, NCryptDecrypt, NCryptDeleteKey,
    NCryptEncrypt, NCryptFinalizeKey, NCryptFreeObject, NCryptOpenKey, NCryptOpenStorageProvider,
    NCryptSetProperty, BCRYPT_OAEP_PADDING_INFO, BCRYPT_RSA_ALGORITHM, BCRYPT_SHA256_ALGORITHM,
    CRYPTPROTECT_UI_FORBIDDEN, CRYPT_INTEGER_BLOB, MS_PLATFORM_CRYPTO_PROVIDER,
    NCRYPT_LENGTH_PROPERTY, NCRYPT_PAD_OAEP_FLAG, NCRYPT_SILENT_FLAG,
};
use zeroize::{Zeroize, Zeroizing};

use super::{DeviceKey, Keystore};
use crate::VaultError;

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

fn blob(bytes: &[u8]) -> Result<CRYPT_INTEGER_BLOB, VaultError> {
    Ok(CRYPT_INTEGER_BLOB {
        cbData: u32::try_from(bytes.len())
            .map_err(|_| VaultError::Keystore("the key is too long".into()))?,
        pbData: bytes.as_ptr().cast_mut(),
    })
}

/// DPAPI: the signed-in Windows user can open it on this computer.
pub(super) struct DataProtection;

fn protect(label: &str, bytes: &[u8], open: bool) -> Result<Zeroizing<Vec<u8>>, VaultError> {
    let entropy = label.as_bytes();
    let (input, entropy) = (blob(bytes)?, blob(entropy)?);
    let mut output = CRYPT_INTEGER_BLOB {
        cbData: 0,
        pbData: null_mut(),
    };
    let done = if open {
        // SAFETY: both inputs outlive the call and the output is freed below with LocalFree.
        unsafe {
            CryptUnprotectData(
                &input,
                null_mut(),
                &entropy,
                null(),
                null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut output,
            )
        }
    } else {
        // SAFETY: both inputs outlive the call and the output is freed below with LocalFree.
        unsafe {
            CryptProtectData(
                &input,
                null(),
                &entropy,
                null(),
                null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut output,
            )
        }
    };
    if done == 0 || output.pbData.is_null() {
        return Err(VaultError::Keystore(format!(
            "Windows data protection: {}",
            std::io::Error::last_os_error()
        )));
    }
    // SAFETY: Windows returned a buffer of `cbData` bytes that this function owns.
    let returned = unsafe { std::slice::from_raw_parts_mut(output.pbData, output.cbData as usize) };
    let copy = Zeroizing::new(returned.to_vec());
    returned.zeroize();
    // SAFETY: the buffer came from the call above and is not used after this.
    unsafe { LocalFree(output.pbData.cast()) };
    Ok(copy)
}

impl DeviceKey for DataProtection {
    fn keystore(&self) -> Keystore {
        Keystore::SystemKeystore
    }

    fn wrap(&self, label: &str, secret: &[u8]) -> Result<Vec<u8>, VaultError> {
        protect(label, secret, false).map(|sealed| sealed.to_vec())
    }

    fn unwrap(&self, label: &str, wrapped: &[u8]) -> Result<Zeroizing<Vec<u8>>, VaultError> {
        protect(label, wrapped, true)
    }

    fn forget(&self, _label: &str) -> Result<(), VaultError> {
        Ok(())
    }
}

/// An RSA key made in the TPM by the Platform Crypto Provider.
pub(super) struct Tpm;

struct Handle(usize);

impl Drop for Handle {
    fn drop(&mut self) {
        // SAFETY: the handle was returned by NCrypt and is freed once.
        unsafe { NCryptFreeObject(self.0) };
    }
}

fn check(what: &str, status: i32) -> Result<(), VaultError> {
    if status >= 0 {
        return Ok(());
    }
    Err(VaultError::Keystore(format!("TPM {what}: {status:#010x}")))
}

impl Tpm {
    fn provider() -> Result<Handle, VaultError> {
        let mut provider = 0;
        // SAFETY: the provider name is a constant string and the handle is written on success.
        let status =
            unsafe { NCryptOpenStorageProvider(&mut provider, MS_PLATFORM_CRYPTO_PROVIDER, 0) };
        check("provider", status)?;
        Ok(Handle(provider))
    }

    fn name(label: &str) -> Vec<u16> {
        wide(&format!("ai.lattice.ltcai.vault.{label}"))
    }

    fn open(provider: &Handle, label: &str) -> Result<Option<Handle>, VaultError> {
        let name = Self::name(label);
        let mut key = 0;
        // SAFETY: the name ends with a zero and outlives the call.
        let status =
            unsafe { NCryptOpenKey(provider.0, &mut key, name.as_ptr(), 0, NCRYPT_SILENT_FLAG) };
        if status == NTE_BAD_KEYSET {
            return Ok(None);
        }
        check("key", status)?;
        Ok(Some(Handle(key)))
    }

    fn crypt(key: &Handle, input: &[u8], open: bool) -> Result<Zeroizing<Vec<u8>>, VaultError> {
        let padding = BCRYPT_OAEP_PADDING_INFO {
            pszAlgId: BCRYPT_SHA256_ALGORITHM,
            pbLabel: null_mut(),
            cbLabel: 0,
        };
        let length = u32::try_from(input.len())
            .map_err(|_| VaultError::Keystore("the key is too long".into()))?;
        let mut output = Zeroizing::new(vec![0u8; 512]);
        let mut written = 0;
        let flags = NCRYPT_PAD_OAEP_FLAG | NCRYPT_SILENT_FLAG;
        let padding = std::ptr::from_ref(&padding).cast();
        let status = if open {
            // SAFETY: every buffer outlives the call and is passed with its own length.
            unsafe {
                NCryptDecrypt(
                    key.0,
                    input.as_ptr(),
                    length,
                    padding,
                    output.as_mut_ptr(),
                    512,
                    &mut written,
                    flags,
                )
            }
        } else {
            // SAFETY: every buffer outlives the call and is passed with its own length.
            unsafe {
                NCryptEncrypt(
                    key.0,
                    input.as_ptr(),
                    length,
                    padding,
                    output.as_mut_ptr(),
                    512,
                    &mut written,
                    flags,
                )
            }
        };
        check(if open { "decrypt" } else { "encrypt" }, status)?;
        output.truncate(written as usize);
        Ok(output)
    }
}

impl DeviceKey for Tpm {
    fn keystore(&self) -> Keystore {
        Keystore::Tpm
    }

    fn wrap(&self, label: &str, secret: &[u8]) -> Result<Vec<u8>, VaultError> {
        let provider = Self::provider()?;
        let name = Self::name(label);
        let mut key = 0;
        // SAFETY: the strings end with a zero and outlive the call.
        let status = unsafe {
            NCryptCreatePersistedKey(
                provider.0,
                &mut key,
                BCRYPT_RSA_ALGORITHM,
                name.as_ptr(),
                0,
                0,
            )
        };
        check("new key", status)?;
        let key = Handle(key);
        let bits = 2048u32.to_le_bytes();
        // SAFETY: the property is a four-byte number.
        let status =
            unsafe { NCryptSetProperty(key.0, NCRYPT_LENGTH_PROPERTY, bits.as_ptr(), 4, 0) };
        check("key size", status)?;
        // SAFETY: the key handle is valid and not yet finalised.
        check("new key", unsafe {
            NCryptFinalizeKey(key.0, NCRYPT_SILENT_FLAG)
        })?;
        Self::crypt(&key, secret, false).map(|sealed| sealed.to_vec())
    }

    fn unwrap(&self, label: &str, wrapped: &[u8]) -> Result<Zeroizing<Vec<u8>>, VaultError> {
        let provider = Self::provider()?;
        let key = Self::open(&provider, label)?
            .ok_or_else(|| VaultError::Keystore("the TPM key is gone".into()))?;
        Self::crypt(&key, wrapped, true)
    }

    fn forget(&self, label: &str) -> Result<(), VaultError> {
        let provider = Self::provider()?;
        let Some(key) = Self::open(&provider, label)? else {
            return Ok(());
        };
        // SAFETY: a deleted key's handle is freed by NCrypt itself, so it is not dropped here.
        let status = unsafe { NCryptDeleteKey(key.0, NCRYPT_SILENT_FLAG) };
        if status >= 0 {
            std::mem::forget(key);
        }
        check("delete", status)
    }
}

use std::sync::Arc;

use hkdf::Hkdf;
use lattice_sys::SecretPage;
use sha2::Sha256;
use zeroize::Zeroize;

use crate::VaultError;

/// A 256-bit key in locked memory. Clones share the same page.
#[derive(Clone, Debug)]
pub struct Key(Arc<SecretPage>);

impl Key {
    /// Takes the key out of `bytes` and clears them.
    pub fn take(bytes: &mut [u8; 32]) -> Self {
        let key = Self(Arc::new(SecretPage::new(bytes)));
        bytes.zeroize();
        key
    }

    pub fn from_slice(bytes: &[u8]) -> Result<Self, VaultError> {
        if bytes.len() != 32 {
            return Err(VaultError::Damaged(format!(
                "a key has {} bytes instead of 32",
                bytes.len()
            )));
        }
        Ok(Self(Arc::new(
            SecretPage::try_new(bytes).map_err(|e| VaultError::Damaged(e.to_string()))?,
        )))
    }

    pub fn random() -> Result<Self, VaultError> {
        let mut bytes = random::<32>()?;
        Ok(Self::take(&mut bytes))
    }

    pub fn bytes(&self) -> &[u8] {
        self.0.bytes()
    }

    /// The key for one use, from HKDF-SHA256 over this key.
    pub fn derive(&self, salt: &[u8], purpose: &str) -> Self {
        let mut bytes = [0u8; 32];
        self.expand(salt, purpose, &mut bytes);
        Self::take(&mut bytes)
    }

    /// Four bytes that name this key without giving anything away about it.
    pub fn id(&self) -> KeyId {
        let mut id = [0u8; 4];
        self.expand(&[], "lattice.key.id.v1", &mut id);
        KeyId(id)
    }

    fn expand(&self, salt: &[u8], purpose: &str, out: &mut [u8]) {
        let extracted = Hkdf::<Sha256>::new(Some(salt), self.bytes());
        // WHY: HKDF only refuses outputs above 8,160 bytes, and no caller asks for more than 32.
        let expanded = extracted.expand(purpose.as_bytes(), out);
        debug_assert!(expanded.is_ok());
    }
}

/// Names a key inside a sealed file or a database header.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct KeyId(pub [u8; 4]);

impl std::fmt::Display for KeyId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.iter().try_for_each(|byte| write!(f, "{byte:02x}"))
    }
}

pub(crate) fn random<const N: usize>() -> Result<[u8; N], VaultError> {
    let mut bytes = [0u8; N];
    getrandom::fill(&mut bytes)
        .map_err(|error| VaultError::Io(format!("no random numbers: {error}")))?;
    Ok(bytes)
}

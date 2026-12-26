//! The long-lived key of this device and the certificate that proves it.

use ed25519_dalek::{Signer, SigningKey};
use quinn::rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
use sha2::{Digest, Sha256};

use crate::{Error, HardwareKey, Id, Result, Signature};

/// The name in every certificate. Devices are told apart by their key, never by this.
pub(crate) const CERTIFICATE_NAME: &str = "lattice-device";
const PKCS8_PREFIX: [u8; 16] = [48, 46, 2, 1, 0, 48, 5, 6, 3, 43, 101, 112, 4, 34, 4, 32];

/// An Ed25519 key made from a 32-byte secret that the caller keeps, best in the keychain.
#[derive(Clone)]
pub struct DeviceKey {
    signing: SigningKey,
}

impl std::fmt::Debug for DeviceKey {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("DeviceKey")
            .field("id", &crate::hex_id(self.public()))
            .finish_non_exhaustive()
    }
}

impl DeviceKey {
    pub fn from_secret(secret: &Id) -> Self {
        Self {
            signing: SigningKey::from_bytes(secret),
        }
    }

    /// A key for secrets that never leave this device, such as the keys of its workspaces.
    pub(crate) fn wrapping_key(&self) -> Id {
        Sha256::new()
            .chain_update(b"lattice.device.wrap.v1")
            .chain_update(self.signing.to_bytes())
            .finalize()
            .into()
    }

    /// A self-signed certificate over the device key, for mutual TLS.
    pub(crate) fn certificate(&self) -> Result<(CertificateDer<'static>, PrivateKeyDer<'static>)> {
        let mut der = PKCS8_PREFIX.to_vec();
        der.extend(self.signing.to_bytes());
        let private = PrivatePkcs8KeyDer::from(der);
        let pair = rcgen::KeyPair::from_pkcs8_der_and_sign_algo(&private, &rcgen::PKCS_ED25519)
            .map_err(|_| Error::Invalid)?;
        let certificate = rcgen::CertificateParams::new(vec![CERTIFICATE_NAME.to_owned()])
            .and_then(|params| params.self_signed(&pair))
            .map_err(|_| Error::Invalid)?;
        Ok((certificate.der().clone(), private.into()))
    }
}

impl HardwareKey for DeviceKey {
    fn public(&self) -> Id {
        self.signing.verifying_key().to_bytes()
    }

    fn sign(&self, message: &[u8]) -> Result<Signature> {
        Ok(self.signing.sign(message))
    }
}

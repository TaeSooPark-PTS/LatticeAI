//! Sealing towards one key: a phone can close a memo with it but nobody except the computer that
//! holds the other half can open it, the phone included.
//!
//! A sealed thing is `LPM1`, the public key that was made for it alone (65 bytes), and the text
//! under AES-256-GCM. The key comes from ECDH on P-256 through HKDF-SHA256.

use aes_gcm::aead::{Aead, KeyInit, Payload};
use aes_gcm::{Aes256Gcm, Nonce};
use hkdf::Hkdf;
use lattice_pack_sdk::{PackError, PackResult};
use p256::elliptic_curve::sec1::ToSec1Point;
use p256::{PublicKey, SecretKey};
use sha2::Sha256;

pub const MARK: &[u8] = b"LPM1";
const POINT: usize = 65;

pub fn random<const N: usize>() -> PackResult<[u8; N]> {
    let mut bytes = [0; N];
    getrandom::fill(&mut bytes).map_err(|error| PackError::internal(error.to_string()))?;
    Ok(bytes)
}

pub fn new_key() -> PackResult<SecretKey> {
    loop {
        // WHY: nearly every 32 bytes are a key, so a second turn is almost never needed.
        if let Ok(key) = SecretKey::from_slice(&random::<32>()?) {
            return Ok(key);
        }
    }
}

pub fn point(key: &PublicKey) -> Vec<u8> {
    key.to_sec1_point(false).as_bytes().to_vec()
}

fn cipher(own: &SecretKey, other: &PublicKey, salt: &[u8], purpose: &str) -> PackResult<Aes256Gcm> {
    let shared = p256::ecdh::diffie_hellman(own.to_nonzero_scalar(), other.as_affine());
    let mut key = [0; 32];
    Hkdf::<Sha256>::new(Some(salt), shared.raw_secret_bytes())
        .expand(purpose.as_bytes(), &mut key)
        .map_err(|error| PackError::internal(error.to_string()))?;
    Aes256Gcm::new_from_slice(&key).map_err(|error| PackError::internal(error.to_string()))
}

/// The nonce is fixed because every key closes one text only.
fn nonce() -> Nonce<aes_gcm::aead::consts::U12> {
    [0; 12].into()
}

/// Opens what was sealed towards `own` for one purpose. `about` must be what it was sealed with.
pub fn open(own: &SecretKey, sealed: &[u8], purpose: &str, about: &str) -> PackResult<Vec<u8>> {
    let broken = || PackError::invalid("this was not sealed for this computer, or was changed");
    let rest = sealed.strip_prefix(MARK).ok_or_else(broken)?;
    let (salt, text) = rest.split_at_checked(POINT).ok_or_else(broken)?;
    let other = PublicKey::from_sec1_bytes(salt).map_err(|_| broken())?;
    let payload = Payload {
        msg: text,
        aad: about.as_bytes(),
    };
    cipher(own, &other, salt, purpose)?
        .decrypt(&nonce(), payload)
        .map_err(|_| broken())
}

/// Seals a text towards the holder of `other`, as a phone does.
pub fn close(other: &PublicKey, text: &[u8], purpose: &str, about: &str) -> PackResult<Vec<u8>> {
    let own = new_key()?;
    let salt = point(&own.public_key());
    let payload = Payload {
        msg: text,
        aad: about.as_bytes(),
    };
    let closed = cipher(&own, other, &salt, purpose)?
        .encrypt(&nonce(), payload)
        .map_err(|error| PackError::internal(error.to_string()))?;
    Ok([MARK, &salt, &closed].concat())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_right_key_purpose_and_device_open_it() -> PackResult<()> {
        let own = new_key()?;
        let sealed = close(&own.public_key(), b"milk", "memo", "a")?;
        assert_eq!(open(&own, &sealed, "memo", "a")?, b"milk");
        assert!(open(&own, &sealed, "hello", "a").is_err());
        assert!(open(&own, &sealed, "memo", "b").is_err());
        assert!(open(&new_key()?, &sealed, "memo", "a").is_err());
        for at in 0..sealed.len() {
            let mut changed = sealed.clone();
            changed[at] ^= 1;
            assert!(open(&own, &changed, "memo", "a").is_err(), "{at}");
            assert!(open(&own, &sealed[..at], "memo", "a").is_err(), "{at}");
        }
        Ok(())
    }
}

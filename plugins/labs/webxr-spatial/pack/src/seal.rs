//! One secret per shared graph. It is in the part of the address that no server sees, and each
//! use has a key of its own: the graph, the answers and the pointers of the people in it.
//!
//! A sealed thing is a random nonce (12 bytes) and the text under AES-256-GCM.

use aes_gcm::aead::{Aead, KeyInit, Payload};
use aes_gcm::Aes256Gcm;
use hkdf::Hkdf;
use lattice_pack_sdk::{PackError, PackResult};
use sha2::Sha256;

pub const SCENE: &str = "lattice spatial scene";
pub const ANSWERS: &str = "lattice spatial answers";
const NONCE: usize = 12;

pub fn random<const N: usize>() -> PackResult<[u8; N]> {
    let mut bytes = [0; N];
    getrandom::fill(&mut bytes).map_err(|error| PackError::internal(error.to_string()))?;
    Ok(bytes)
}

fn cipher(secret: &[u8], purpose: &str) -> PackResult<Aes256Gcm> {
    let mut key = [0; 32];
    Hkdf::<Sha256>::new(None, secret)
        .expand(purpose.as_bytes(), &mut key)
        .map_err(|error| PackError::internal(error.to_string()))?;
    Aes256Gcm::new_from_slice(&key).map_err(|error| PackError::internal(error.to_string()))
}

fn payload<'a>(text: &'a [u8], purpose: &'a str) -> Payload<'a, 'a> {
    Payload {
        msg: text,
        aad: purpose.as_bytes(),
    }
}

pub fn close(secret: &[u8], text: &[u8], purpose: &str) -> PackResult<Vec<u8>> {
    let nonce = random::<NONCE>()?;
    let closed = cipher(secret, purpose)?
        .encrypt(&nonce.into(), payload(text, purpose))
        .map_err(|error| PackError::internal(error.to_string()))?;
    Ok([&nonce[..], &closed].concat())
}

/// Opens a text, or nothing when it was sealed with another secret or for another use.
pub fn open(secret: &[u8], sealed: &[u8], purpose: &str) -> PackResult<Option<Vec<u8>>> {
    let Some((nonce, closed)) = sealed.split_first_chunk::<NONCE>() else {
        return Ok(None);
    };
    let cipher = cipher(secret, purpose)?;
    Ok(cipher
        .decrypt(&(*nonce).into(), payload(closed, purpose))
        .ok())
}

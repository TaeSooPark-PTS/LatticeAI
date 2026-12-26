//! Authenticated encryption with a key that only paired devices hold.

use chacha20poly1305::{
    aead::{Aead, OsRng, Payload},
    AeadCore, KeyInit, XChaCha20Poly1305 as Cipher,
};

use crate::{Error, Id, Result};

const NONCE: usize = 24;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Envelope {
    pub nonce: [u8; NONCE],
    pub body: Vec<u8>,
}

impl Envelope {
    pub fn to_bytes(&self) -> Vec<u8> {
        [self.nonce.as_slice(), &self.body].concat()
    }

    pub fn from_bytes(bytes: &[u8]) -> Result<Self> {
        let (nonce, body) = bytes.split_at_checked(NONCE).ok_or(Error::Invalid)?;
        Ok(Self {
            nonce: nonce.try_into().map_err(|_| Error::Invalid)?,
            body: body.to_vec(),
        })
    }
}

/// Encrypts `data`. It only opens again with the same key and the same `context`.
pub fn seal(key: &Id, context: &[u8], data: &[u8]) -> Result<Envelope> {
    let nonce = Cipher::generate_nonce(&mut OsRng);
    let payload = Payload {
        msg: data,
        aad: context,
    };
    let body = Cipher::new(key.into())
        .encrypt(&nonce, payload)
        .map_err(|_| Error::Invalid)?;
    Ok(Envelope {
        nonce: nonce.into(),
        body,
    })
}

pub fn open(key: &Id, context: &[u8], envelope: &Envelope) -> Result<Vec<u8>> {
    let payload = Payload {
        msg: &envelope.body,
        aad: context,
    };
    Cipher::new(key.into())
        .decrypt((&envelope.nonce).into(), payload)
        .map_err(|_| Error::Invalid)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_changed_byte_or_another_context_does_not_open() {
        let mut envelope = seal(&[1; 32], b"x", b"checkpoint").unwrap();
        assert_eq!(open(&[1; 32], b"x", &envelope).unwrap(), b"checkpoint");
        assert!(open(&[1; 32], b"y", &envelope).is_err());
        assert!(open(&[2; 32], b"x", &envelope).is_err());
        let again = Envelope::from_bytes(&envelope.to_bytes()).unwrap();
        assert_eq!(again, envelope);
        envelope.body[0] ^= 1;
        assert!(open(&[1; 32], b"x", &envelope).is_err());
        assert!(Envelope::from_bytes(&[0; 5]).is_err());
    }
}

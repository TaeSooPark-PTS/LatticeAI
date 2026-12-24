use crate::*;
use chacha20poly1305::{
    aead::{Aead, OsRng, Payload},
    AeadCore, KeyInit, XChaCha20Poly1305 as Cipher,
};
#[derive(serde::Serialize, serde::Deserialize)]
pub struct Envelope {
    pub nonce: [u8; 24],
    pub body: Vec<u8>,
}
pub fn seal(key: &Id, context: &[u8], data: &[u8]) -> Result<Envelope> {
    let nonce = Cipher::generate_nonce(&mut OsRng);
    let body = Cipher::new(key.into())
        .encrypt(
            &nonce,
            Payload {
                msg: data,
                aad: context,
            },
        )
        .map_err(|_| Error::Invalid)?;
    Ok(Envelope {
        nonce: nonce.into(),
        body,
    })
}
pub fn open(key: &Id, context: &[u8], e: &Envelope) -> Result<Vec<u8>> {
    Cipher::new(key.into())
        .decrypt(
            (&e.nonce).into(),
            Payload {
                msg: &e.body,
                aad: context,
            },
        )
        .map_err(|_| Error::Invalid)
}
#[derive(serde::Serialize, serde::Deserialize)]
pub struct Handoff {
    pub checkpoint: Vec<u8>,
    pub blobs: Vec<(Id, Vec<u8>)>,
}
pub trait DurableStore {
    fn verify_and_accept_once(&mut self, transfer: Handoff) -> Result<()>;
}
impl Handoff {
    pub fn export(&self, p: &Peers, recipient: Id, pair_key: &Id) -> Result<Envelope> {
        p.authorize(recipient)?;
        seal(
            pair_key,
            b"lattice.workflow.handoff.v1",
            &serde_json::to_vec(self).map_err(|_| Error::Invalid)?,
        )
    }
    pub fn resume(
        p: &Peers,
        sender: Id,
        pair_key: &Id,
        e: &Envelope,
        store: &mut impl DurableStore,
    ) -> Result<()> {
        p.authorize(sender)?;
        let t: Self = serde_json::from_slice(&open(pair_key, b"lattice.workflow.handoff.v1", e)?)
            .map_err(|_| Error::Invalid)?;
        if t.checkpoint.is_empty()
            || t.blobs
                .iter()
                .any(|(id, b)| Id::from(Sha256::digest(b)) != *id)
        {
            return Err(Error::Invalid);
        }
        store.verify_and_accept_once(t)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn behavior() {
        let mut e = seal(&[1; 32], b"x", b"checkpoint").unwrap();
        assert!(open(&[1; 32], b"y", &e).is_err());
        e.body[0] ^= 1;
        assert!(open(&[1; 32], b"x", &e).is_err());
    }
}

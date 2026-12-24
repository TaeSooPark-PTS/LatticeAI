use ed25519_dalek::{Signature, VerifyingKey};
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;
pub type Id = [u8; 32];
#[derive(Debug, PartialEq)]
pub enum Error {
    Denied,
    Invalid,
    Conflict,
    Replay,
}
pub type Result<T> = std::result::Result<T, Error>;
pub trait HardwareKey {
    fn public(&self) -> Id;
    fn sign(&self, message: &[u8]) -> Result<Signature>;
}
pub trait MutualQuic {
    fn authenticated_peer(&self) -> Id;
    fn tls_exporter(&self) -> Result<Id>;
}
pub fn verify(peer: Id, msg: &[u8], sig: &Signature) -> Result<()> {
    VerifyingKey::from_bytes(&peer)
        .and_then(|k| k.verify_strict(msg, sig))
        .map_err(|_| Error::Invalid)
}
#[derive(Default)]
pub struct Peers {
    trusted: BTreeSet<Id>,
    revoked: BTreeSet<Id>,
}
impl Peers {
    pub fn revoke(&mut self, id: Id) {
        self.trusted.remove(&id);
        self.revoked.insert(id);
    }
    pub fn authorize(&self, id: Id) -> Result<()> {
        self.trusted
            .contains(&id)
            .then_some(())
            .ok_or(Error::Denied)
    }
    pub fn pair(&mut self, p: &Pairing, proof: &Signature, observed: &str) -> Result<()> {
        if self.revoked.contains(&p.peer) || observed != p.sas() {
            return Err(Error::Denied);
        }
        verify(p.peer, &p.challenge, proof)?;
        self.trusted.insert(p.peer);
        Ok(())
    }
}
pub struct Pairing {
    peer: Id,
    challenge: Id,
}
impl Pairing {
    pub fn start(local: Id, qr: Id, channel: &impl MutualQuic) -> Result<Self> {
        if qr == local || qr != channel.authenticated_peer() {
            return Err(Error::Denied);
        }
        let challenge = Sha256::new()
            .chain_update(b"lattice.pair.v1")
            .chain_update(local.min(qr))
            .chain_update(local.max(qr))
            .chain_update(channel.tls_exporter()?)
            .finalize()
            .into();
        Ok(Self {
            peer: qr,
            challenge,
        })
    }
    pub fn proof(&self, key: &impl HardwareKey) -> Result<Signature> {
        key.sign(&self.challenge)
    }
    pub fn sas(&self) -> String {
        let [a, b, c, d, ..] = self.challenge;
        format!("{:06}", u32::from_be_bytes([a, b, c, d]) % 1000000)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use ed25519_dalek::{Signer, SigningKey};
    #[test]
    fn pairing() {
        let k = SigningKey::from_bytes(&[8; 32]);
        let peer = k.verifying_key().to_bytes();
        let p = || Pairing {
            peer,
            challenge: [0; 32],
        };
        let s = Signer::sign(&k, &p().challenge);
        let mut peers = Peers::default();
        assert!(peers.pair(&p(), &s, "000001").is_err());
        peers.pair(&p(), &s, "000000").unwrap();
        peers.revoke(peer);
        assert!(peers.authorize(peer).is_err());
        assert!(peers.pair(&p(), &s, "000000").is_err());
    }
}
pub mod m151;
pub mod m152;
pub mod m153;
pub mod m154;
pub mod m158;
pub mod transport;

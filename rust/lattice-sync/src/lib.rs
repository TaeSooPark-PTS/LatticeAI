//! Direct synchronisation between the devices of one owner.
//!
//! Devices are known by an Ed25519 key ([`identity`]) and pair once with a code and six digits that
//! a person compares ([`pairing`]). They talk over QUIC with mutual TLS on the local network
//! ([`link`]) or through a relay that sees sealed frames only ([`relay`]). What they exchange is a
//! causal log of edits, sealed with a key per workspace ([`ledger`], [`exchange`]).
//!
//! Every byte leaves through `lattice-egress`. This crate opens no socket of its own.

use std::collections::BTreeSet;

use ed25519_dalek::VerifyingKey;

pub mod capsule;
pub mod exchange;
pub mod handoff;
pub mod identity;
pub mod jobs;
pub mod ledger;
pub mod link;
pub mod pack;
pub mod pairing;
pub mod relay;
pub mod replica;
pub mod seal;
pub mod selection;
mod socket;
mod tls;

pub use ed25519_dalek::Signature;
pub use tls::Gate;

pub type Id = [u8; 32];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    /// The other device, the person or a rule said no.
    Denied,
    /// What arrived is damaged, forged or not understood.
    Invalid,
    Conflict,
    /// It was done before and is not done again.
    Replay,
    /// The other device did not answer or the connection ended.
    Unreachable,
    /// The disk of this device failed.
    Storage,
}

impl std::fmt::Display for Error {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(match self {
            Self::Denied => "refused",
            Self::Invalid => "damaged or not genuine",
            Self::Conflict => "in conflict with what is here",
            Self::Replay => "done before",
            Self::Unreachable => "the device cannot be reached",
            Self::Storage => "the sync ledger could not be read or written",
        })
    }
}

impl std::error::Error for Error {}

pub type Result<T> = std::result::Result<T, Error>;

/// A signing key that may live in hardware and is only asked for signatures.
pub trait HardwareKey {
    fn public(&self) -> Id;
    fn sign(&self, message: &[u8]) -> Result<Signature>;
}

pub fn verify(peer: Id, message: &[u8], signature: &Signature) -> Result<()> {
    VerifyingKey::from_bytes(&peer)
        .and_then(|key| key.verify_strict(message, signature))
        .map_err(|_| Error::Invalid)
}

/// 32 bytes from the operating system.
pub fn random() -> Result<Id> {
    use chacha20poly1305::aead::{rand_core::RngCore, OsRng};
    let mut bytes = [0; 32];
    OsRng
        .try_fill_bytes(&mut bytes)
        .map_err(|_| Error::Invalid)?;
    Ok(bytes)
}

pub fn hex_id(id: Id) -> String {
    use std::fmt::Write;
    id.iter().fold(String::new(), |mut text, byte| {
        let _ = write!(text, "{byte:02x}");
        text
    })
}

pub fn parse_id(text: &str) -> Result<Id> {
    if text.len() != 64 || !text.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err(Error::Invalid);
    }
    let mut id = [0; 32];
    for (index, byte) in id.iter_mut().enumerate() {
        *byte =
            u8::from_str_radix(&text[index * 2..index * 2 + 2], 16).map_err(|_| Error::Invalid)?;
    }
    Ok(id)
}

/// The devices that this one trusts, and those it never trusts again.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Peers {
    pub(crate) trusted: BTreeSet<Id>,
    pub(crate) revoked: BTreeSet<Id>,
}

impl Peers {
    /// The devices that are trusted now.
    pub fn trusted(&self) -> impl Iterator<Item = Id> + '_ {
        self.trusted.iter().copied()
    }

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

    pub fn is_revoked(&self, id: Id) -> bool {
        self.revoked.contains(&id)
    }

    /// Trusts a device whose digits a person saw on both screens.
    pub fn pair(
        &mut self,
        pairing: &pairing::Pairing,
        proof: &Signature,
        observed: &str,
    ) -> Result<()> {
        if self.revoked.contains(&pairing.peer) || observed != pairing.sas() {
            return Err(Error::Denied);
        }
        pairing.verify(proof)?;
        self.trusted.insert(pairing.peer);
        Ok(())
    }
}

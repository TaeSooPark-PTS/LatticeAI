//! Making two devices of one owner trust each other.
//!
//! One device shows a code, as text and as a QR picture. It holds the key of the device, its
//! addresses on the local network and a secret that is used once and ends soon. The other device
//! calls the address, so it knows whom it talks to, and proves that it saw the code. Then both
//! show six digits that come from the encrypted connection itself. Only when a person on each side
//! confirms that they are equal do the devices trust each other.

use std::net::{IpAddr, Ipv4Addr, SocketAddr};

use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use ed25519_dalek::VerifyingKey;
use hmac::{Hmac, KeyInit, Mac};
use sha2::{Digest, Sha256};

use crate::link::Link;
use crate::{random, verify, Error, HardwareKey, Id, Result, Signature};

const PREFIX: &str = "lattice:pair:v2:";
/// How long a code can be used.
pub const CODE_LIFE_SECONDS: u64 = 180;
const MAX_ADDRESSES: usize = 4;
const FIXED: usize = 32 + 16 + 8;

/// What one device shows and the other reads.
#[derive(Clone, PartialEq, Eq)]
pub struct PairingCode {
    pub device: Id,
    pub addresses: Vec<SocketAddr>,
    /// Seconds since 1970 at which the code stops working.
    pub expires: u64,
    secret: [u8; 16],
}

impl std::fmt::Debug for PairingCode {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("PairingCode")
            .field("device", &crate::hex_id(self.device))
            .finish_non_exhaustive()
    }
}

impl PairingCode {
    pub fn fresh(device: Id, addresses: &[SocketAddr], now: u64) -> Result<Self> {
        let mut secret = [0; 16];
        secret.copy_from_slice(&random()?[..16]);
        Ok(Self {
            device,
            addresses: addresses
                .iter()
                .filter(|address| address.is_ipv4())
                .take(MAX_ADDRESSES)
                .copied()
                .collect(),
            expires: now + CODE_LIFE_SECONDS,
            secret,
        })
    }

    pub fn text(&self) -> String {
        let mut bytes = self.device.to_vec();
        bytes.extend(self.secret);
        bytes.extend(self.expires.to_be_bytes());
        for address in &self.addresses {
            if let IpAddr::V4(host) = address.ip() {
                bytes.extend(host.octets());
                bytes.extend(address.port().to_be_bytes());
            }
        }
        format!("{PREFIX}{}", URL_SAFE_NO_PAD.encode(bytes))
    }

    pub fn parse(text: &str, now: u64) -> Result<Self> {
        let coded = text.trim().strip_prefix(PREFIX).ok_or(Error::Invalid)?;
        let bytes = URL_SAFE_NO_PAD.decode(coded).map_err(|_| Error::Invalid)?;
        let (fixed, hosts) = bytes.split_at_checked(FIXED).ok_or(Error::Invalid)?;
        let code = Self {
            device: fixed[..32].try_into().map_err(|_| Error::Invalid)?,
            secret: fixed[32..48].try_into().map_err(|_| Error::Invalid)?,
            expires: u64::from_be_bytes(fixed[48..].try_into().map_err(|_| Error::Invalid)?),
            addresses: hosts
                .as_chunks::<6>()
                .0
                .iter()
                .map(|[a, b, c, d, high, low]| {
                    let address = Ipv4Addr::new(*a, *b, *c, *d);
                    SocketAddr::from((address, u16::from_be_bytes([*high, *low])))
                })
                .collect(),
        };
        let whole = hosts.len() % 6 == 0 && (1..=MAX_ADDRESSES).contains(&code.addresses.len());
        if !whole || VerifyingKey::from_bytes(&code.device).is_err() {
            return Err(Error::Invalid);
        }
        if now >= code.expires {
            return Err(Error::Denied);
        }
        Ok(code)
    }

    fn mac(&self, pairing: &Pairing, from: Id) -> Hmac<Sha256> {
        let mut block = [0u8; 64];
        block[..16].copy_from_slice(&self.secret);
        let mut mac = Hmac::<Sha256>::new(&block.into());
        mac.update(b"lattice.pair.seen.v2");
        mac.update(&pairing.challenge);
        mac.update(&from);
        mac
    }

    /// Proves on this connection that `from` saw the code.
    pub fn seen(&self, pairing: &Pairing, from: Id) -> Id {
        self.mac(pairing, from).finalize().into_bytes().into()
    }

    /// Checks the proof of the other device in constant time.
    pub fn check(&self, pairing: &Pairing, proof: &[u8], now: u64) -> Result<()> {
        if now >= self.expires {
            return Err(Error::Denied);
        }
        self.mac(pairing, pairing.peer)
            .verify_slice(proof)
            .map_err(|_| Error::Denied)
    }
}

/// Two devices on one connection, before a person confirmed it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pairing {
    pub(crate) peer: Id,
    pub(crate) challenge: Id,
}

impl Pairing {
    /// Binds the pairing to `link`, so that nothing from it holds on another connection.
    pub fn start(local: Id, link: &Link) -> Result<Self> {
        Self::bind(local, link.peer(), link.exporter()?)
    }

    pub(crate) fn bind(local: Id, peer: Id, exporter: Id) -> Result<Self> {
        if peer == local {
            return Err(Error::Denied);
        }
        let challenge = Sha256::new()
            .chain_update(b"lattice.pair.v2")
            .chain_update(local.min(peer))
            .chain_update(local.max(peer))
            .chain_update(exporter)
            .finalize()
            .into();
        Ok(Self { peer, challenge })
    }

    pub fn peer(&self) -> Id {
        self.peer
    }

    pub fn proof(&self, key: &impl HardwareKey) -> Result<Signature> {
        key.sign(&self.challenge)
    }

    pub(crate) fn verify(&self, proof: &Signature) -> Result<()> {
        verify(self.peer, &self.challenge, proof)
    }

    /// The six digits that a person compares on both devices.
    pub fn sas(&self) -> String {
        let [a, b, c, d, ..] = self.challenge;
        format!("{:06}", u32::from_be_bytes([a, b, c, d]) % 1_000_000)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::identity::DeviceKey;
    use crate::Peers;

    fn key(seed: u8) -> DeviceKey {
        DeviceKey::from_secret(&[seed; 32])
    }

    #[test]
    fn a_code_survives_its_text_and_ends() {
        let device = key(1).public();
        let addresses = ["192.168.0.4:4870".parse().unwrap()];
        let code = PairingCode::fresh(device, &addresses, 100).unwrap();
        assert_eq!(PairingCode::parse(&code.text(), 101), Ok(code.clone()));
        let late = 100 + CODE_LIFE_SECONDS;
        assert_eq!(PairingCode::parse(&code.text(), late), Err(Error::Denied));
        for broken in ["", "lattice:pair:v2:", "lattice:pair:v2:AAAA", "nonsense"] {
            assert_eq!(PairingCode::parse(broken, 1), Err(Error::Invalid));
        }
        let mut changed = code.text();
        changed.pop();
        assert!(PairingCode::parse(&changed, 101).is_err());
    }

    #[test]
    fn only_a_device_that_saw_the_code_can_prove_it_and_only_on_its_connection() {
        let (one, two) = (key(1), key(2));
        let code = PairingCode::fresh(one.public(), &["10.0.0.2:9".parse().unwrap()], 100).unwrap();
        let here = Pairing::bind(one.public(), two.public(), [7; 32]).unwrap();
        let there = Pairing::bind(two.public(), one.public(), [7; 32]).unwrap();
        assert_eq!(here.sas(), there.sas());
        let proof = code.seen(&there, two.public());
        assert_eq!(code.check(&here, &proof, 101), Ok(()));
        assert_eq!(
            code.check(&here, &proof, 100 + CODE_LIFE_SECONDS),
            Err(Error::Denied)
        );
        let elsewhere = Pairing::bind(one.public(), two.public(), [8; 32]).unwrap();
        assert_eq!(code.check(&elsewhere, &proof, 101), Err(Error::Denied));
        assert_ne!(elsewhere.sas(), here.sas());
        let other =
            PairingCode::fresh(one.public(), &["10.0.0.2:9".parse().unwrap()], 100).unwrap();
        assert_eq!(other.check(&here, &proof, 101), Err(Error::Denied));
        assert!(Pairing::bind(one.public(), one.public(), [7; 32]).is_err());
    }

    #[test]
    fn a_person_must_see_the_same_digits_and_a_revoked_device_stays_out() {
        let (one, two) = (key(1), key(2));
        let pairing = Pairing::bind(one.public(), two.public(), [0; 32]).unwrap();
        let proof = pairing.proof(&two).unwrap();
        let mut peers = Peers::default();
        assert!(peers.pair(&pairing, &proof, "nothing").is_err());
        let forged = pairing.proof(&one).unwrap();
        assert!(peers.pair(&pairing, &forged, &pairing.sas()).is_err());
        assert!(peers.authorize(two.public()).is_err());
        peers.pair(&pairing, &proof, &pairing.sas()).unwrap();
        peers.authorize(two.public()).unwrap();
        peers.revoke(two.public());
        assert!(peers.authorize(two.public()).is_err());
        assert!(peers.pair(&pairing, &proof, &pairing.sas()).is_err());
    }
}

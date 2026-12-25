//! What the computer keeps about each phone.

use std::collections::BTreeSet;

use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use lattice_pack_sdk::{Bytes, ErrorCode, Host, PackError, PackResult, StoreOp};
use p256::SecretKey;
use serde::{Deserialize, Serialize};

use crate::seal;

/// How long a pairing code can be used.
pub const PAIRING_MS: u64 = 24 * 60 * 60 * 1_000;
const FOLDER: &str = "device/";
const MOST_DEVICES: usize = 16;

/// The key on the phone that a fingerprint, a face or the screen lock opens.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Lock {
    /// Public key on P-256, 65 bytes.
    pub key: Bytes,
    /// Name of the computer that the key belongs to.
    pub host: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Device {
    pub id: String,
    pub name: String,
    pub paired_ms: u64,
    /// Everything up to this number has been read.
    pub read: u64,
    /// Numbers above it that have been read already.
    pub ahead: BTreeSet<u64>,
    pub last_ms: Option<u64>,
    pub revoked_ms: Option<u64>,
    pub lock: Option<Lock>,
    /// The half of the key that opens memos. It is gone once the phone is revoked.
    key: Option<Bytes>,
    /// What the phone proves to be the one that scanned the code.
    secret: Option<Bytes>,
}

#[derive(Debug, Clone)]
pub struct Kept {
    pub device: Device,
    pub revision: Option<u64>,
}

pub fn encoded(bytes: &[u8]) -> String {
    URL_SAFE_NO_PAD.encode(bytes)
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// The address and the secret part of a pairing code.
#[derive(Debug, Clone)]
pub struct Code {
    pub mailbox: String,
    pub fragment: String,
}

impl Device {
    pub fn new(name: &str, now_ms: u64) -> PackResult<(Self, Code)> {
        let key = seal::new_key()?;
        let secret = seal::random::<16>()?;
        let id = hex(&seal::random::<8>()?);
        let fragment = format!(
            "device={id}&key={}&secret={}",
            encoded(&seal::point(&key.public_key())),
            encoded(&secret)
        );
        let device = Self {
            id,
            name: name.to_string(),
            paired_ms: now_ms,
            read: 0,
            ahead: BTreeSet::new(),
            last_ms: None,
            revoked_ms: None,
            lock: None,
            key: Some(Bytes(key.to_bytes().to_vec())),
            secret: Some(Bytes(secret.to_vec())),
        };
        let mailbox = hex(&seal::random::<32>()?);
        Ok((device, Code { mailbox, fragment }))
    }

    /// The key that opens what this phone sent.
    pub fn key(&self) -> PackResult<SecretKey> {
        let kept = self.key.as_ref().filter(|_| self.revoked_ms.is_none());
        let kept = kept.ok_or_else(|| PackError::denied("this phone was revoked"))?;
        SecretKey::from_slice(&kept.0).map_err(|error| PackError::internal(error.to_string()))
    }

    /// Takes the lock of the phone that scanned the code, once.
    pub fn enroll(&mut self, secret: &[u8], lock: Lock, now_ms: u64) -> PackResult<()> {
        if now_ms > self.paired_ms.saturating_add(PAIRING_MS) {
            return Err(PackError::denied("the pairing code is too old"));
        }
        let known = self.secret.as_ref().filter(|_| self.lock.is_none());
        if known.is_none_or(|known| !same(&known.0, secret)) {
            return Err(PackError::denied("the pairing code was used before"));
        }
        self.secret = None;
        self.lock = Some(lock);
        self.last_ms = Some(now_ms);
        Ok(())
    }

    /// Notes that a delivery was read, which can happen once.
    pub fn count(&mut self, number: u64) -> PackResult<()> {
        if number == 0 || number <= self.read || !self.ahead.insert(number) {
            return Err(PackError::new(
                ErrorCode::Conflict,
                "this delivery was read before",
            ));
        }
        while self.ahead.remove(&(self.read + 1)) {
            self.read += 1;
        }
        Ok(())
    }

    /// Ends the phone. What it sealed and did not hand over yet can never be opened again.
    pub fn revoke(&mut self, now_ms: u64) {
        self.revoked_ms = self.revoked_ms.or(Some(now_ms));
        self.key = None;
        self.secret = None;
        self.lock = None;
    }
}

/// Compares two secrets without telling by the time where they differ.
fn same(one: &[u8], other: &[u8]) -> bool {
    one.len() == other.len() && one.iter().zip(other).fold(0, |all, (a, b)| all | (a ^ b)) == 0
}

pub fn all(host: &dyn Host) -> PackResult<Vec<Kept>> {
    host.store_scan(FOLDER, None, 1_000)?
        .into_iter()
        .map(|entry| {
            let device = serde_json::from_slice(&entry.value.0)
                .map_err(|error| PackError::internal(error.to_string()))?;
            Ok(Kept {
                device,
                revision: Some(entry.version),
            })
        })
        .collect()
}

pub fn room(devices: &[Kept]) -> PackResult<()> {
    if devices.len() >= MOST_DEVICES {
        return Err(PackError::new(
            ErrorCode::LimitExceeded,
            "forget a phone first",
        ));
    }
    Ok(())
}

pub fn found<'a>(devices: &'a mut [Kept], id: &str) -> PackResult<&'a mut Kept> {
    devices
        .iter_mut()
        .find(|kept| kept.device.id == id)
        .ok_or_else(|| PackError::new(ErrorCode::NotFound, "no such phone"))
}

pub fn put(kept: &Kept) -> PackResult<StoreOp> {
    let value =
        serde_json::to_vec(&kept.device).map_err(|error| PackError::internal(error.to_string()))?;
    Ok(StoreOp::Put {
        key: format!("{FOLDER}{}", kept.device.id),
        value: Bytes(value),
        expected: Some(kept.revision.unwrap_or(0)),
    })
}

pub fn delete(kept: &Kept) -> StoreOp {
    StoreOp::Delete {
        key: format!("{FOLDER}{}", kept.device.id),
        expected: kept.revision,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_delivery_counts_once_in_any_order() -> PackResult<()> {
        let mut device = Device::new("phone", 0)?.0;
        for number in [2, 5, 1, 3] {
            device.count(number)?;
        }
        assert_eq!((device.read, device.ahead.len()), (3, 1));
        for number in [0, 1, 3, 5] {
            assert!(device.count(number).is_err(), "{number}");
        }
        device.count(4)?;
        assert_eq!((device.read, device.ahead.len()), (5, 0));
        Ok(())
    }

    #[test]
    fn a_code_is_used_once_and_in_time() -> PackResult<()> {
        let (device, _) = Device::new("phone", 1_000)?;
        let secret = device.secret.clone().unwrap_or_default().0;
        let lock = Lock {
            key: Bytes(Vec::new()),
            host: "desk.local".into(),
        };
        let mut late = device.clone();
        assert!(late
            .enroll(&secret, lock.clone(), 1_001 + PAIRING_MS)
            .is_err());
        let mut wrong = device.clone();
        assert!(wrong.enroll(&secret[1..], lock.clone(), 1_000).is_err());
        let mut right = device;
        right.enroll(&secret, lock.clone(), 1_000 + PAIRING_MS)?;
        assert!(right.enroll(&secret, lock, 1_000).is_err());
        assert!(right.key().is_ok());
        right.revoke(2_000);
        right.revoke(3_000);
        assert_eq!(right.revoked_ms, Some(2_000));
        assert!(right.key().is_err());
        Ok(())
    }
}

//! Edits in a file, for devices that never meet on a network.
//!
//! A `.latticepack` is sealed with the key of the workspace and signed by the device that made it.

use base64::engine::general_purpose::STANDARD;
use base64::Engine;
use serde::{Deserialize, Serialize};

use crate::replica::{digest, Edit};
use crate::seal::{open, seal, Envelope};
use crate::{hex_id, parse_id, verify, Error, HardwareKey, Id, Peers, Result, Signature};

const MAGIC: &[u8; 14] = b"latticepack.v2";
const SIGNATURE: usize = 64;
const HEAD: usize = MAGIC.len() + 32 + 32;

/// The content of a pack: edits of one shared workspace.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Delta {
    pub space: Id,
    pub edits: Vec<Edit>,
}

#[derive(Serialize, Deserialize)]
struct Written {
    space: String,
    edits: Vec<String>,
}

/// What the outside of a pack says, after its signature was checked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Cover {
    pub device: Id,
    pub space: Id,
    /// The same for every copy of this pack.
    pub pack: Id,
}

/// Two edits of one device with the same count and different content cannot both be genuine.
fn is_consistent(delta: &Delta) -> bool {
    let mut seen = std::collections::BTreeMap::new();
    delta.edits.iter().all(|edit| {
        edit.is_valid()
            && seen
                .insert((edit.document, &edit.clock), &edit.value)
                .is_none_or(|value| *value == edit.value)
    })
}

pub fn export(delta: &Delta, key: &Id, device: &impl HardwareKey) -> Result<Vec<u8>> {
    if !is_consistent(delta) {
        return Err(Error::Conflict);
    }
    let edits = delta.edits.iter();
    let written = Written {
        space: hex_id(delta.space),
        edits: edits
            .map(|edit| Ok(STANDARD.encode(edit.to_bytes()?)))
            .collect::<Result<_>>()?,
    };
    let plain = serde_json::to_vec(&written).map_err(|_| Error::Invalid)?;
    let mut bytes = [MAGIC.as_slice(), &device.public(), &delta.space].concat();
    let envelope = seal(key, &bytes, &plain)?;
    bytes.extend(envelope.to_bytes());
    let signature = device.sign(&bytes)?;
    bytes.extend(signature.to_bytes());
    Ok(bytes)
}

/// Checks who made a pack, before anything in it is opened.
pub fn inspect(bytes: &[u8], peers: &Peers) -> Result<Cover> {
    let body = bytes.len().checked_sub(SIGNATURE).ok_or(Error::Invalid)?;
    if body < HEAD || !bytes.starts_with(MAGIC) {
        return Err(Error::Invalid);
    }
    let (signed, signature) = bytes.split_at(body);
    let id = |at: usize| Id::try_from(&signed[at..at + 32]).map_err(|_| Error::Invalid);
    let cover = Cover {
        device: id(MAGIC.len())?,
        space: id(MAGIC.len() + 32)?,
        pack: digest(signed),
    };
    let signature = Signature::from_slice(signature).map_err(|_| Error::Invalid)?;
    verify(cover.device, signed, &signature)?;
    peers.authorize(cover.device)?;
    Ok(cover)
}

pub fn import(bytes: &[u8], peers: &Peers, key: &Id) -> Result<(Cover, Delta)> {
    let cover = inspect(bytes, peers)?;
    let (head, rest) = bytes[..bytes.len() - SIGNATURE].split_at(HEAD);
    let plain = open(key, head, &Envelope::from_bytes(rest)?)?;
    let written: Written = serde_json::from_slice(&plain).map_err(|_| Error::Invalid)?;
    let edits = written.edits.iter();
    let delta = Delta {
        space: parse_id(&written.space)?,
        edits: edits
            .map(|text| Edit::from_bytes(&STANDARD.decode(text).map_err(|_| Error::Invalid)?))
            .collect::<Result<_>>()?,
    };
    if delta.space != cover.space {
        return Err(Error::Invalid);
    }
    if !is_consistent(&delta) {
        return Err(Error::Conflict);
    }
    Ok((cover, delta))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::identity::DeviceKey;
    use std::collections::BTreeMap;

    fn delta() -> Delta {
        Delta {
            space: [4; 32],
            edits: vec![Edit {
                document: [1; 32],
                clock: BTreeMap::from([([2; 32], 1)]),
                stamp: "2026".into(),
                value: b"offline".to_vec(),
            }],
        }
    }

    #[test]
    fn a_pack_opens_only_whole_with_its_key_and_from_a_trusted_device() {
        let device = DeviceKey::from_secret(&[2; 32]);
        let mut peers = Peers::default();
        let key = [5; 32];
        let bytes = export(&delta(), &key, &device).unwrap();
        assert!(!bytes.windows(7).any(|part| part == b"offline"));
        assert_eq!(import(&bytes, &peers, &key), Err(Error::Denied));
        peers.trusted.insert(device.public());
        let (cover, found) = import(&bytes, &peers, &key).unwrap();
        assert_eq!(found, delta());
        assert_eq!(cover.space, [4; 32]);
        assert_eq!(import(&bytes, &peers, &[6; 32]), Err(Error::Invalid));
        for at in 0..bytes.len() {
            let mut changed = bytes.clone();
            changed[at] ^= 1;
            assert!(import(&changed, &peers, &key).is_err(), "byte {at}");
        }
        assert!(import(&bytes[..bytes.len() - 1], &peers, &key).is_err());
        assert!(import(&[], &peers, &key).is_err());
        peers.revoke(device.public());
        assert_eq!(import(&bytes, &peers, &key), Err(Error::Denied));
    }

    #[test]
    fn edits_that_contradict_each_other_are_refused() {
        let device = DeviceKey::from_secret(&[2; 32]);
        let mut delta = delta();
        let mut other = delta.edits[0].clone();
        other.value = b"changed".to_vec();
        delta.edits.push(other);
        assert_eq!(export(&delta, &[5; 32], &device), Err(Error::Conflict));
    }
}

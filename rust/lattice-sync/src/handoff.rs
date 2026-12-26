//! Moving a running workflow to another device.

use std::collections::{BTreeMap, BTreeSet};

use base64::engine::general_purpose::STANDARD;
use base64::Engine;
use serde::{Deserialize, Serialize};

use crate::replica::digest;
use crate::seal::{open, seal, Envelope};
use crate::{hex_id, parse_id, Error, Id, Peers, Result};

const CONTEXT: &[u8] = b"lattice.workflow.handoff.v1";

/// A checkpoint and the files that the other device does not have yet.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Handoff {
    pub checkpoint: Vec<u8>,
    pub blobs: BTreeMap<Id, Vec<u8>>,
}

#[derive(Serialize, Deserialize)]
struct Written {
    checkpoint: String,
    blobs: BTreeMap<String, String>,
}

impl Handoff {
    /// Seals the workflow for a device that is trusted now.
    pub fn export(&self, peers: &Peers, recipient: Id, key: &Id) -> Result<Envelope> {
        peers.authorize(recipient)?;
        let blobs = self.blobs.iter();
        let written = Written {
            checkpoint: STANDARD.encode(&self.checkpoint),
            blobs: blobs
                .map(|(id, data)| (hex_id(*id), STANDARD.encode(data)))
                .collect(),
        };
        let bytes = serde_json::to_vec(&written).map_err(|_| Error::Invalid)?;
        seal(key, CONTEXT, &bytes)
    }

    /// Opens a workflow and checks every file in it. The caller still verifies the checkpoint.
    pub fn import(peers: &Peers, sender: Id, key: &Id, envelope: &Envelope) -> Result<Self> {
        peers.authorize(sender)?;
        let written: Written =
            serde_json::from_slice(&open(key, CONTEXT, envelope)?).map_err(|_| Error::Invalid)?;
        let decode = |text: &str| STANDARD.decode(text).map_err(|_| Error::Invalid);
        let mut blobs = BTreeMap::new();
        for (id, data) in &written.blobs {
            let (id, data) = (parse_id(id)?, decode(data)?);
            if digest(&data) != id {
                return Err(Error::Invalid);
            }
            blobs.insert(id, data);
        }
        let checkpoint = decode(&written.checkpoint)?;
        if checkpoint.is_empty() {
            return Err(Error::Invalid);
        }
        Ok(Self { checkpoint, blobs })
    }

    /// Adds the files that were not sent because this device has them already.
    pub fn hydrate(
        &mut self,
        required: &BTreeSet<Id>,
        mut local: impl FnMut(Id) -> Option<Vec<u8>>,
    ) -> Result<()> {
        if self.blobs.keys().any(|id| !required.contains(id)) {
            return Err(Error::Invalid);
        }
        for id in required {
            if !self.blobs.contains_key(id) {
                let data = local(*id).filter(|data| digest(data) == *id);
                self.blobs.insert(*id, data.ok_or(Error::Invalid)?);
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_trusted_device_opens_a_whole_and_unchanged_workflow() {
        let (one, two, key) = ([1; 32], [2; 32], [3; 32]);
        let mut peers = Peers::default();
        let blob = b"file".to_vec();
        let sent = Handoff {
            checkpoint: b"{}".to_vec(),
            blobs: BTreeMap::from([(digest(&blob), blob)]),
        };
        assert_eq!(sent.export(&peers, two, &key), Err(Error::Denied));
        peers.trusted.extend([one, two]);
        let mut envelope = sent.export(&peers, two, &key).unwrap();
        let import =
            |peers: &Peers, envelope: &Envelope| Handoff::import(peers, one, &key, envelope);
        assert_eq!(import(&peers, &envelope), Ok(sent.clone()));
        envelope.body[9] ^= 1;
        assert_eq!(import(&peers, &envelope), Err(Error::Invalid));
        let mut lying = sent.clone();
        lying.blobs.insert([9; 32], b"other".to_vec());
        let envelope = lying.export(&peers, two, &key).unwrap();
        assert_eq!(import(&peers, &envelope), Err(Error::Invalid));
        let envelope = sent.export(&peers, two, &key).unwrap();
        peers.revoke(one);
        assert_eq!(import(&peers, &envelope), Err(Error::Denied));
    }

    #[test]
    fn files_that_are_here_already_are_taken_from_here() {
        let required = BTreeSet::from([digest(b"here")]);
        let mut handoff = Handoff::default();
        assert!(handoff.hydrate(&required, |_| None).is_err());
        assert!(handoff
            .hydrate(&required, |_| Some(b"changed".to_vec()))
            .is_err());
        handoff
            .hydrate(&required, |_| Some(b"here".to_vec()))
            .unwrap();
        assert_eq!(handoff.blobs[&digest(b"here")], b"here");
        assert!(handoff.hydrate(&BTreeSet::new(), |_| None).is_err());
    }
}

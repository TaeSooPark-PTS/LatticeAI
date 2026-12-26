//! Transparency log: an append-only list of every signature that was ever published.
//!
//! The list is a Merkle tree as in RFC 9162. Its operator signs a checkpoint, the size and the
//! root, and gives a path from one entry to that root. A device keeps the checkpoints that it saw,
//! so an operator who shows different lists to different people is found out.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::checksum::{damaged, BundleError, BundleResult, Checksum};
use crate::signature::{is_valid, key_id, KeyRing, Signer};
use crate::types::Bytes;

const ENTRY_CONTEXT: &[u8] = b"lattice.log.v1\0";
const CHECKPOINT_CONTEXT: &str = "lattice.checkpoint.v1\0";
const MAX_ORIGIN: usize = 200;

/// Most checkpoints that wait for the rest of the log.
const MAX_SEEN: usize = 4_096;

/// Entry of a log: this key signed this bundle.
pub fn leaf(bundle: &Checksum, signer: &Checksum) -> Checksum {
    Checksum::of_parts(&[&[0], ENTRY_CONTEXT, &bundle.0, &signer.0])
}

fn node(left: &Checksum, right: &Checksum) -> Checksum {
    Checksum::of_parts(&[&[1], &left.0, &right.0])
}

/// Size of the left half: the largest power of two below `size`.
fn split(size: usize) -> usize {
    size.next_power_of_two() / 2
}

/// Root of the tree over these entries.
pub fn root(leaves: &[Checksum]) -> Checksum {
    match leaves {
        [] => Checksum(Sha256::digest([]).into()),
        [one] => *one,
        _ => {
            let (left, right) = leaves.split_at(split(leaves.len()));
            node(&root(left), &root(right))
        }
    }
}

/// Neighbours on the way from one entry up to the root.
pub fn path(leaves: &[Checksum], index: usize) -> Vec<Checksum> {
    if leaves.len() <= 1 || index >= leaves.len() {
        return Vec::new();
    }
    let middle = split(leaves.len());
    let (left, right) = leaves.split_at(middle);
    let (mut way, neighbour) = if index < middle {
        (path(left, index), root(right))
    } else {
        (path(right, index - middle), root(left))
    };
    way.push(neighbour);
    way
}

/// Root that follows from an entry and its path, or nothing when the path has a wrong length.
fn climb(entry: &Checksum, index: u64, size: u64, path: &[Checksum]) -> Option<Checksum> {
    if index >= size {
        return None;
    }
    let (mut at, mut last) = (index, size - 1);
    let mut hash = *entry;
    for neighbour in path {
        if last == 0 {
            return None;
        }
        if at & 1 == 1 || at == last {
            hash = node(neighbour, &hash);
            while at & 1 == 0 && at != 0 {
                at >>= 1;
                last >>= 1;
            }
        } else {
            hash = node(&hash, neighbour);
        }
        at >>= 1;
        last >>= 1;
    }
    (last == 0).then_some(hash)
}

/// What the operator signed about its log.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Checkpoint {
    /// Name of the log.
    pub origin: String,
    pub size: u64,
    pub root: Checksum,
    pub key_id: Checksum,
    pub signature: Bytes,
}

impl Checkpoint {
    fn message(origin: &str, size: u64, root: &Checksum) -> Vec<u8> {
        format!("{CHECKPOINT_CONTEXT}{origin}\n{size}\n{root}\n").into_bytes()
    }

    /// Checks the signature with the key that the owner trusts for this log.
    pub fn verify(&self, keys: &dyn KeyRing) -> BundleResult {
        if self.origin.is_empty()
            || self.origin.len() > MAX_ORIGIN
            || self.origin.chars().any(char::is_control)
        {
            return damaged("the log has an impossible name");
        }
        let key = keys.log(&self.origin).ok_or_else(|| {
            BundleError::Untrusted(format!("the log `{}` is not known", self.origin))
        })?;
        let message = Self::message(&self.origin, self.size, &self.root);
        if key_id(&key) != self.key_id || !is_valid(&key, &message, &self.signature.0) {
            return damaged("the log's signature is wrong");
        }
        Ok(())
    }
}

/// Proof that a log holds an entry.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LogProof {
    pub checkpoint: Checkpoint,
    pub index: u64,
    pub path: Vec<Checksum>,
}

impl LogProof {
    pub fn verify(&self, entry: &Checksum, keys: &dyn KeyRing) -> BundleResult {
        self.checkpoint.verify(keys)?;
        if climb(entry, self.index, self.checkpoint.size, &self.path) != Some(self.checkpoint.root)
        {
            return damaged("the log does not hold this signature");
        }
        Ok(())
    }
}

/// A log that this program writes: the project's own, or one that stays on this device.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Log {
    pub origin: String,
    pub entries: Vec<Checksum>,
}

impl Log {
    pub fn new(origin: &str) -> Self {
        Self {
            origin: origin.into(),
            entries: Vec::new(),
        }
    }

    pub fn checkpoint(&self, signer: &dyn Signer) -> BundleResult<Checkpoint> {
        let size = self.entries.len() as u64;
        let root = root(&self.entries);
        Ok(Checkpoint {
            origin: self.origin.clone(),
            size,
            root,
            key_id: key_id(&signer.public_key()),
            signature: Bytes(
                signer
                    .sign(&Checkpoint::message(&self.origin, size, &root))?
                    .to_vec(),
            ),
        })
    }

    /// Adds an entry and proves it.
    pub fn append(&mut self, entry: Checksum, signer: &dyn Signer) -> BundleResult<LogProof> {
        self.entries.push(entry);
        let index = self.entries.len() - 1;
        Ok(LogProof {
            checkpoint: self.checkpoint(signer)?,
            index: index as u64,
            path: path(&self.entries, index),
        })
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Witnessed {
    /// All entries that this device fetched.
    entries: Vec<Checksum>,
    /// Checkpoints beyond those entries, by size.
    seen: BTreeMap<u64, Checksum>,
}

/// What this device knows about the logs of others.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Witness(BTreeMap<String, Witnessed>);

fn two_faced<T>(origin: &str) -> BundleResult<T> {
    Err(BundleError::Untrusted(format!(
        "the log `{origin}` shows different lists to different people"
    )))
}

impl Witness {
    /// Compares a verified checkpoint with everything seen before, and remembers it.
    pub fn accept(&mut self, checkpoint: &Checkpoint) -> BundleResult {
        let known = self.0.entry(checkpoint.origin.clone()).or_default();
        let covered = usize::try_from(checkpoint.size)
            .ok()
            .and_then(|size| known.entries.get(..size));
        let expected = covered
            .map(root)
            .or_else(|| known.seen.get(&checkpoint.size).copied());
        match expected {
            Some(expected) if expected != checkpoint.root => two_faced(&checkpoint.origin),
            Some(_) => Ok(()),
            None => {
                known.seen.insert(checkpoint.size, checkpoint.root);
                if known.seen.len() > MAX_SEEN {
                    known.seen.pop_first();
                }
                Ok(())
            }
        }
    }

    /// Number of entries that this device holds of a log. The next fetch starts here.
    pub fn size(&self, origin: &str) -> u64 {
        self.0
            .get(origin)
            .map_or(0, |known| known.entries.len() as u64)
    }

    /// Takes new entries from the operator, up to a verified checkpoint. Every checkpoint that a
    /// bundle showed before must fit.
    pub fn extend(&mut self, checkpoint: &Checkpoint, new: &[Checksum]) -> BundleResult {
        let known = self.0.entry(checkpoint.origin.clone()).or_default();
        let mut entries = known.entries.clone();
        entries.extend_from_slice(new);
        if entries.len() as u64 != checkpoint.size || root(&entries) != checkpoint.root {
            return two_faced(&checkpoint.origin);
        }
        let fits = |(size, seen): (&u64, &Checksum)| {
            usize::try_from(*size)
                .ok()
                .and_then(|size| entries.get(..size))
                .is_none_or(|part| root(part) == *seen)
        };
        if !known.seen.iter().all(fits) {
            return two_faced(&checkpoint.origin);
        }
        known.seen.retain(|size, _| *size > checkpoint.size);
        known.entries = entries;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::signature::{Ed25519Signer, StaticKeys};

    fn entries(count: u8) -> Vec<Checksum> {
        (0..count)
            .map(|number| leaf(&Checksum::of(&[number]), &Checksum::of(b"key")))
            .collect()
    }

    fn keys(signer: &Ed25519Signer) -> StaticKeys {
        StaticKeys {
            logs: [("test".to_owned(), signer.public_key())].into(),
            ..StaticKeys::default()
        }
    }

    #[test]
    fn the_tree_matches_rfc_9162() {
        let empty = "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855";
        assert_eq!(root(&[]).to_string(), empty);
        let leaves: Vec<Checksum> = ["", "00", "10", "2021", "3031", "40414243"]
            .iter()
            .map(|text| {
                let bytes: Vec<u8> = (0..text.len() / 2)
                    .filter_map(|at| u8::from_str_radix(&text[at * 2..at * 2 + 2], 16).ok())
                    .collect();
                Checksum::of_parts(&[&[0], &bytes])
            })
            .collect();
        let expected = [
            "6e340b9cffb37a989ca544e6bb780a2c78901d3fb33738768511a30617afa01d",
            "fac54203e7cc696cf0dfcb42c92a1d9dbaf70ad9e621f4bd8d98662f00e3c125",
            "aeb6bcfe274b70a14fb067a5e5578264db0fa9b51af5e0ba159158f329e06e77",
            "d37ee418976dd95753c1c73862b9398fa2a2cf9b4ff0fdfe8b30cd95209614b7",
            "4e3bbb1f7b478dcfe71fb631631519a3bca12c9aefca1612bfce4c13a86264d4",
            "76e67dadbcdf1e10e1b74ddc608abd2f98dfb16fbce75277b5232a127f2087ef",
        ];
        for (size, expected) in (1..).zip(expected) {
            assert_eq!(root(&leaves[..size]).to_string(), expected, "{size}");
        }
    }

    #[test]
    fn every_entry_has_exactly_one_path() {
        for size in 1..=33_u8 {
            let leaves = entries(size);
            let top = root(&leaves);
            for (index, entry) in leaves.iter().enumerate() {
                let way = path(&leaves, index);
                let climbed = |at: usize, of: usize, way: &[Checksum]| {
                    climb(entry, at as u64, of as u64, way)
                };
                let size = leaves.len();
                assert_eq!(climbed(index, size, &way), Some(top));
                assert_ne!(
                    climbed((index + 1) % size, size, &way),
                    (size > 1).then_some(top)
                );
                assert_ne!(climbed(size, size, &way), Some(top));
                let mut longer = way.clone();
                longer.push(top);
                assert_ne!(climbed(index, size, &longer), Some(top));
                if let Some((_, shorter)) = way.split_last() {
                    assert_ne!(climbed(index, size, shorter), Some(top));
                }
            }
        }
    }

    #[test]
    fn a_proof_needs_the_right_entry_and_a_known_log() -> BundleResult {
        let signer = Ed25519Signer::from_seed(&[9; 32]);
        let mut log = Log::new("test");
        let all = entries(5);
        let mut proof = None;
        for entry in &all {
            proof = Some(log.append(*entry, &signer)?);
        }
        let proof = proof.ok_or(BundleError::Damaged("empty".into()))?;
        proof.verify(&all[4], &keys(&signer))?;
        assert!(proof.verify(&all[3], &keys(&signer)).is_err());
        assert!(proof.verify(&all[4], &StaticKeys::default()).is_err());
        let mut larger = proof.clone();
        larger.checkpoint.size += 1;
        assert!(larger.verify(&all[4], &keys(&signer)).is_err());
        let stranger = keys(&Ed25519Signer::from_seed(&[8; 32]));
        assert!(proof.verify(&all[4], &stranger).is_err());
        Ok(())
    }

    #[test]
    fn a_log_with_two_faces_is_found_out() -> BundleResult {
        let signer = Ed25519Signer::from_seed(&[9; 32]);
        let honest = |size: u8| {
            Log {
                origin: "test".into(),
                entries: entries(size),
            }
            .checkpoint(&signer)
        };
        let other = Log {
            origin: "test".into(),
            entries: entries(6).split_off(1),
        }
        .checkpoint(&signer)?;
        let mut witness = Witness::default();
        witness.accept(&honest(3)?)?;
        witness.accept(&honest(5)?)?;
        witness.accept(&honest(5)?)?;
        assert!(witness.accept(&other).is_err());
        witness.extend(&honest(4)?, &entries(4))?;
        assert_eq!(witness.size("test"), 4);
        assert!(witness.extend(&honest(6)?, &entries(5)[4..]).is_err());
        witness.extend(&honest(7)?, &entries(7)[4..])?;
        assert!(witness.accept(&other).is_err());
        let mut fooled = Witness::default();
        fooled.accept(&other)?;
        assert!(fooled.extend(&honest(7)?, &entries(7)).is_err());
        Ok(())
    }
}

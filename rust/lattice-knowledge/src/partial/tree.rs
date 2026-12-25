//! The two trees: secrets are derived from the top down, hashes are joined from the bottom up.

use std::fmt;
use std::slice;

use hmac::{Hmac, KeyInit, Mac};
use lattice_base::runtime::{from_hex, hex_lower};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::Cover;

const LEAF: &[u8] = b"\x00lattice.partial.v1\0";
const NODE: &[u8] = b"\x01lattice.partial.v1\0";

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct Bytes32(pub [u8; 32]);

impl From<Bytes32> for String {
    fn from(bytes: Bytes32) -> Self {
        hex_lower(&bytes.0)
    }
}

impl TryFrom<String> for Bytes32 {
    type Error = &'static str;

    fn try_from(text: String) -> Result<Self, Self::Error> {
        let bytes = from_hex(&text).ok_or("not 32 bytes in hexadecimal")?;
        let same = hex_lower(&bytes) == text;
        same.then_some(Self(bytes)).ok_or("not in lower case")
    }
}

impl fmt::Display for Bytes32 {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        out.write_str(&hex_lower(&self.0))
    }
}

impl fmt::Debug for Bytes32 {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(out, "{self}")
    }
}

/// What is hashed for a piece. The tag tells a title from a word.
pub fn content(tag: u8, text: &str) -> Vec<u8> {
    let mut content = Vec::with_capacity(text.len() + 1);
    content.push(tag);
    content.extend_from_slice(text.as_bytes());
    content
}

fn derive(seed: &Bytes32, label: u8) -> Bytes32 {
    let mut key = [0; 64];
    key[..32].copy_from_slice(&seed.0);
    let mut mac = Hmac::<Sha256>::new(&key.into());
    mac.update(&[label]);
    Bytes32(mac.finalize().into_bytes().into())
}

fn leaf(seed: &Bytes32, content: &[u8]) -> Bytes32 {
    let mut hash = Sha256::new();
    hash.update(LEAF);
    hash.update(derive(seed, b's').0);
    hash.update(content);
    Bytes32(hash.finalize().into())
}

fn node(left: &Bytes32, right: &Bytes32) -> Bytes32 {
    let mut hash = Sha256::new();
    hash.update(NODE);
    hash.update(left.0);
    hash.update(right.0);
    Bytes32(hash.finalize().into())
}

/// Length of the left half: the largest power of two below `length`.
fn half(length: usize) -> usize {
    length.next_power_of_two() / 2
}

/// The root of a branch of which everything is known.
pub fn root(content: &[impl AsRef<[u8]>], seed: &Bytes32) -> Bytes32 {
    match content {
        [] => Bytes32(Sha256::digest(NODE).into()),
        [one] => leaf(seed, one.as_ref()),
        _ => {
            let (left, right) = content.split_at(half(content.len()));
            node(
                &root(left, &derive(seed, b'l')),
                &root(right, &derive(seed, b'r')),
            )
        }
    }
}

/// The root, and what a reader needs to find it from the visible pieces.
pub fn cover(content: &[Vec<u8>], seed: &Bytes32, visible: &[bool]) -> (Bytes32, Vec<Cover>) {
    let mut covers = Vec::new();
    let root = cover_into(content, seed, visible, &mut covers);
    (root, covers)
}

fn cover_into(
    content: &[Vec<u8>],
    seed: &Bytes32,
    visible: &[bool],
    covers: &mut Vec<Cover>,
) -> Bytes32 {
    if visible.iter().all(|seen| *seen) {
        covers.push(Cover::Seed(*seed));
        return root(content, seed);
    }
    if !visible.contains(&true) {
        let hash = root(content, seed);
        covers.push(Cover::Hash(hash));
        return hash;
    }
    let middle = half(content.len());
    let (left, right) = content.split_at(middle);
    let (seen_left, seen_right) = visible.split_at(middle);
    let left = cover_into(left, &derive(seed, b'l'), seen_left, covers);
    let right = cover_into(right, &derive(seed, b'r'), seen_right, covers);
    node(&left, &right)
}

/// The root that follows from the visible pieces, or nothing when the covers do not fit them.
pub fn rebuild(content: &[Option<Vec<u8>>], covers: &[Cover]) -> Option<Bytes32> {
    let mut covers = covers.iter();
    let root = rebuild_from(content, &mut covers)?;
    covers.next().is_none().then_some(root)
}

fn rebuild_from(
    content: &[Option<Vec<u8>>],
    covers: &mut slice::Iter<'_, Cover>,
) -> Option<Bytes32> {
    let known: Vec<&[u8]> = content.iter().flatten().map(Vec::as_slice).collect();
    if known.len() == content.len() {
        return match covers.next()? {
            Cover::Seed(seed) => Some(root(&known, seed)),
            Cover::Hash(_) => None,
        };
    }
    if known.is_empty() {
        return match covers.next()? {
            Cover::Hash(hash) => Some(*hash),
            Cover::Seed(_) => None,
        };
    }
    let (left, right) = content.split_at(half(content.len()));
    let left = rebuild_from(left, covers)?;
    let right = rebuild_from(right, covers)?;
    Some(node(&left, &right))
}

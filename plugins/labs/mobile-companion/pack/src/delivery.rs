//! What a phone hands over: its hello after it scanned the code, and batches of memos that a
//! fingerprint, a face or the screen lock released.
//!
//! A batch is the length of its head (4 bytes, big endian), the head as JSON, and the sealed
//! memos one after the other. The key on the phone signs the hash of the device, the number of the
//! batch and every memo, and says that it recognized the owner.

use lattice_pack_sdk::{Bytes, PackError, PackResult};
use p256::ecdsa::signature::Verifier;
use p256::ecdsa::{Signature, VerifyingKey};
use serde::Deserialize;
use sha2::{Digest, Sha256};

use crate::device::{encoded, Device, Lock};
use crate::seal;

pub const HELLO: &str = "lattice phone hello";
pub const MEMO: &str = "lattice phone memo";
const BATCH: &[u8] = b"lattice phone batch";
const MOST_HEAD: usize = 64 * 1024;
const PRESENT: u8 = 1;
const RECOGNIZED: u8 = 4;

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Proof {
    pub client: Bytes,
    pub authenticator: Bytes,
    pub signature: Bytes,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Head {
    Hello {
        device: String,
    },
    Batch {
        device: String,
        number: u64,
        sizes: Vec<usize>,
        proof: Proof,
    },
}

impl Head {
    pub fn device(&self) -> &str {
        match self {
            Self::Hello { device } | Self::Batch { device, .. } => device,
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Hello {
    secret: Bytes,
    key: Bytes,
    host: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Text,
    Voice,
    Photo,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct About {
    kind: Kind,
    media_type: String,
    made_ms: u64,
}

#[derive(Debug, Clone)]
pub struct Memo {
    pub kind: Kind,
    pub media_type: &'static str,
    pub ending: &'static str,
    pub made_ms: u64,
    pub content: Vec<u8>,
}

#[derive(Deserialize)]
struct Client {
    #[serde(rename = "type")]
    kind: String,
    challenge: String,
    origin: String,
    #[serde(rename = "crossOrigin", default)]
    foreign: bool,
}

fn broken(why: &str) -> PackError {
    PackError::invalid(format!("this did not come from a paired phone: {why}"))
}

/// Splits the head and the rest of a delivery.
pub fn split(content: &[u8]) -> PackResult<(Head, &[u8])> {
    let (length, rest) = content
        .split_first_chunk::<4>()
        .ok_or_else(|| broken("it is too short"))?;
    let length = u32::from_be_bytes(*length) as usize;
    if length > MOST_HEAD {
        return Err(broken("its head is too long"));
    }
    let (head, rest) = rest
        .split_at_checked(length)
        .ok_or_else(|| broken("it is too short"))?;
    let head = serde_json::from_slice(head).map_err(|error| broken(&error.to_string()))?;
    Ok((head, rest))
}

/// Takes the hello of the phone that scanned the code.
pub fn enroll(device: &mut Device, sealed: &[u8], now_ms: u64) -> PackResult<()> {
    let text = seal::open(&device.key()?, sealed, HELLO, &device.id)?;
    let hello: Hello = serde_json::from_slice(&text).map_err(|error| broken(&error.to_string()))?;
    VerifyingKey::from_sec1_bytes(&hello.key.0).map_err(|error| broken(&error.to_string()))?;
    let lock = Lock {
        key: hello.key,
        host: hello.host,
    };
    device.enroll(&hello.secret.0, lock, now_ms)
}

/// What the key on the phone signs for a batch.
pub fn challenge(device: &str, number: u64, memos: &[&[u8]]) -> [u8; 32] {
    let mut hash = Sha256::new();
    hash.update(BATCH);
    hash.update(device.as_bytes());
    hash.update(number.to_be_bytes());
    for memo in memos {
        hash.update(Sha256::digest(memo));
    }
    hash.finalize().into()
}

/// Checks that the owner released exactly this batch on this phone.
fn check(lock: &Lock, proof: &Proof, challenge: &[u8; 32]) -> PackResult<()> {
    let client: Client =
        serde_json::from_slice(&proof.client.0).map_err(|error| broken(&error.to_string()))?;
    let place = client.origin.strip_prefix("https://").unwrap_or_default();
    let host = place.split_once(':').map_or(place, |(host, _)| host);
    if client.kind != "webauthn.get" || client.foreign || host != lock.host {
        return Err(broken("it was released for another page"));
    }
    if client.challenge != encoded(challenge) {
        return Err(broken("it was released for other memos"));
    }
    let about = &proof.authenticator.0;
    let (place, rest) = about
        .split_first_chunk::<32>()
        .ok_or_else(|| broken("its release is too short"))?;
    let flags = rest
        .first()
        .ok_or_else(|| broken("its release is too short"))?;
    if *place != <[u8; 32]>::from(Sha256::digest(&lock.host)) {
        return Err(broken("it was released for another computer"));
    }
    if flags & PRESENT == 0 || flags & RECOGNIZED == 0 {
        return Err(broken("the phone did not recognize its owner"));
    }
    let key = VerifyingKey::from_sec1_bytes(&lock.key.0)
        .map_err(|error| PackError::internal(error.to_string()))?;
    let signature =
        Signature::from_der(&proof.signature.0).map_err(|error| broken(&error.to_string()))?;
    let signed = [&about[..], &Sha256::digest(&proof.client.0)].concat();
    key.verify(&signed, &signature)
        .map_err(|_| broken("its signature is wrong"))
}

fn cut<'a>(mut content: &'a [u8], sizes: &[usize]) -> PackResult<Vec<&'a [u8]>> {
    let mut parts = Vec::with_capacity(sizes.len());
    for size in sizes {
        let (part, rest) = content
            .split_at_checked(*size)
            .ok_or_else(|| broken("it is too short"))?;
        parts.push(part);
        content = rest;
    }
    if content.is_empty() {
        Ok(parts)
    } else {
        Err(broken("it is too long"))
    }
}

/// The ending and the media type that a memo gets. A phone may name only kinds that it can make.
fn kind_of(about: &About) -> PackResult<(&'static str, &'static str)> {
    let base = about
        .media_type
        .split(';')
        .next()
        .unwrap_or_default()
        .trim();
    Ok(match (about.kind, base) {
        (Kind::Text, "text/plain") => ("txt", "text/plain"),
        (Kind::Voice, "audio/webm") => ("webm", "audio/webm"),
        (Kind::Voice, "audio/mp4") => ("m4a", "audio/mp4"),
        (Kind::Voice, "audio/ogg") => ("ogg", "audio/ogg"),
        (Kind::Photo, "image/jpeg") => ("jpg", "image/jpeg"),
        (Kind::Photo, "image/png") => ("png", "image/png"),
        (Kind::Photo, "image/webp") => ("webp", "image/webp"),
        (Kind::Photo, "image/heic") => ("heic", "image/heic"),
        _ => return Err(PackError::unsupported("a phone sent another kind of file")),
    })
}

fn memo(text: &[u8]) -> PackResult<Memo> {
    let (length, rest) = text
        .split_first_chunk::<4>()
        .ok_or_else(|| broken("a memo is too short"))?;
    let (about, content) = rest
        .split_at_checked(u32::from_be_bytes(*length) as usize)
        .ok_or_else(|| broken("a memo is too short"))?;
    let about: About = serde_json::from_slice(about).map_err(|error| broken(&error.to_string()))?;
    let (ending, media_type) = kind_of(&about)?;
    Ok(Memo {
        kind: about.kind,
        media_type,
        ending,
        made_ms: about.made_ms,
        content: content.to_vec(),
    })
}

/// Checks a batch and opens its memos.
pub fn read(
    device: &mut Device,
    number: u64,
    sizes: &[usize],
    proof: &Proof,
    content: &[u8],
    now_ms: u64,
) -> PackResult<Vec<Memo>> {
    let key = device.key()?;
    let sealed = cut(content, sizes)?;
    let challenge = challenge(&device.id, number, &sealed);
    let lock = device
        .lock
        .as_ref()
        .ok_or_else(|| PackError::denied("read the first delivery of this phone as well"))?;
    check(lock, proof, &challenge)?;
    device.count(number)?;
    let memos = sealed
        .into_iter()
        .map(|sealed| memo(&seal::open(&key, sealed, MEMO, &device.id)?))
        .collect::<PackResult<Vec<Memo>>>()?;
    device.last_ms = Some(now_ms);
    Ok(memos)
}

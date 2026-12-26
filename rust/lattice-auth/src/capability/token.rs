use std::fmt;

use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use hmac::{Hmac, KeyInit, Mac};
use serde::{Deserialize, Serialize};
use sha2::Sha256;

use super::scope::{is_name, MAX_DELEGATIONS};
use super::{Dimension, Refusal, Scope};

const FORMAT: &str = "lct1";
const LABEL: &[u8] = b"lattice.capability.block.v1\0";
const MAX_TEXT: usize = 256 * 1024;

pub(super) type Tag = [u8; 32];

/// A chain of signed blocks. Whoever shows it still has to be the holder it names.
#[derive(Clone, PartialEq, Eq)]
pub struct CapabilityToken {
    pub(super) blocks: Vec<Vec<u8>>,
    pub(super) tag: Tag,
}

impl CapabilityToken {
    /// Reads the text form. Nothing in it is believed until an authority checks it.
    pub fn parse(text: &str) -> Result<Self, Refusal> {
        if text.len() > MAX_TEXT {
            return Err(Refusal::Malformed);
        }
        let mut parts = text.split('.');
        if parts.next() != Some(FORMAT) {
            return Err(Refusal::Malformed);
        }
        let mut blocks = parts
            .take(usize::from(MAX_DELEGATIONS) + 3)
            .map(|part| URL_SAFE_NO_PAD.decode(part))
            .collect::<Result<Vec<_>, _>>()
            .map_err(|_| Refusal::Malformed)?;
        let tag = blocks
            .pop()
            .and_then(|last| Tag::try_from(last).ok())
            .ok_or(Refusal::Malformed)?;
        if blocks.is_empty() || blocks.len() > usize::from(MAX_DELEGATIONS) + 1 {
            return Err(Refusal::Malformed);
        }
        Ok(Self { blocks, tag })
    }

    /// The text to give to the holder. It must not be logged or stored.
    pub fn expose(&self) -> String {
        let mut text = String::from(FORMAT);
        for part in self
            .blocks
            .iter()
            .map(Vec::as_slice)
            .chain([self.tag.as_slice()])
        {
            text.push('.');
            URL_SAFE_NO_PAD.encode_string(part, &mut text);
        }
        text
    }
}

impl fmt::Debug for CapabilityToken {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("CapabilityToken")
            .field("blocks", &self.blocks.len())
            .field("tag", &"[redacted]")
            .finish()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Origin {
    pub principal: String,
    pub workspace: String,
    pub policy_epoch: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Block {
    pub nonce: String,
    pub holder: String,
    pub expires_ms: u64,
    pub scope: Scope,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin: Option<Origin>,
}

pub(super) struct Key([u8; 32]);

impl Key {
    pub fn random() -> Result<Self, Refusal> {
        let mut key = [0u8; 32];
        getrandom::fill(&mut key).map_err(|_| Refusal::Random)?;
        Ok(Self(key))
    }

    /// Signs `block` as the one after the block that `parent` signed.
    pub fn sign(&self, parent: Option<&Tag>, block: &[u8]) -> Tag {
        let mut padded = [0u8; 64];
        padded[..32].copy_from_slice(&self.0);
        let mut mac = Hmac::<Sha256>::new(&padded.into());
        mac.update(LABEL);
        mac.update(parent.unwrap_or(&[0; 32]));
        mac.update(block);
        mac.finalize().into_bytes().into()
    }
}

impl fmt::Debug for Key {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("Key([redacted])")
    }
}

/// A chain whose signature and narrowing hold. Time, policy and budget are still to be checked.
pub(super) struct Chain {
    pub origin: Origin,
    pub links: Vec<Link>,
    pub last: Block,
}

pub(super) struct Link {
    pub tag: Tag,
    pub limit: super::Budget,
    pub expires_ms: u64,
}

impl Chain {
    pub fn open(key: &Key, token: &CapabilityToken) -> Result<Self, Refusal> {
        let mut tags: Vec<Tag> = Vec::with_capacity(token.blocks.len());
        for block in &token.blocks {
            tags.push(key.sign(tags.last(), block));
        }
        let signed = tags
            .last()
            .is_some_and(|tag| crate::constant_time_eq(tag, &token.tag));
        if !signed {
            return Err(Refusal::BadSignature);
        }
        let mut origin = None;
        let mut last: Option<Block> = None;
        let mut links = Vec::with_capacity(tags.len());
        for (bytes, tag) in token.blocks.iter().zip(tags) {
            let mut block: Block = serde_json::from_slice(bytes).map_err(|_| Refusal::Malformed)?;
            block.scope.check()?;
            match (&last, block.origin.take()) {
                (None, Some(first)) => origin = Some(first),
                (Some(parent), None) => narrower(parent, &block)?,
                _ => return Err(Refusal::Malformed),
            }
            links.push(Link {
                tag,
                limit: block.scope.limit(),
                expires_ms: block.expires_ms,
            });
            last = Some(block);
        }
        match (origin, last) {
            (Some(origin), Some(last)) => Ok(Self {
                origin,
                links,
                last,
            }),
            _ => Err(Refusal::Malformed),
        }
    }
}

pub(super) fn narrower(parent: &Block, child: &Block) -> Result<(), Refusal> {
    if !is_name(&child.holder) {
        return Err(Refusal::Scope);
    }
    if child.expires_ms > parent.expires_ms {
        return Err(Refusal::Widens(Dimension::Time));
    }
    match parent.scope.widened_by(&child.scope) {
        Some(dimension) => Err(Refusal::Widens(dimension)),
        None => Ok(()),
    }
}

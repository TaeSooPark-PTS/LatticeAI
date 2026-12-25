//! What an adapter carries with it: what it was made from, how far it may travel and whether it
//! passed its trial. The card is inside the file, so that they cannot be parted.

use lattice_pack_sdk::{
    read_all, Bytes, ErrorCode, Host, PackError, PackResult, Request, StoreOp, TrustLabel,
};
use serde::{Deserialize, Serialize};
use serde_json::json;
use small_model::files::{write, Exact, Tensors};
use small_model::wear::Worn;
use small_model::Model;
use training_dataset::{sha256, Record, Rights};

use crate::judge::Trial;

const FORMAT: &str = "lattice.adapter.v1";
const MOST_FILE: u64 = 512 << 20;
const PAGE: u32 = 200;

/// The version that an adapter learned from.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Learned {
    pub name: String,
    pub version: u32,
    pub sha256: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Card {
    pub format: String,
    pub name: String,
    pub made_at_ms: u64,
    /// The model that it belongs to.
    pub base: String,
    pub four_bits: bool,
    pub learned: Learned,
    /// The strictest label of everything it learned from.
    pub label: TrustLabel,
    pub rights: Vec<Rights>,
    pub steps: usize,
    pub wanted: usize,
    pub worn: Worn,
}

impl Card {
    pub fn learned(record: &Record) -> Learned {
        Learned {
            name: record.name.clone(),
            version: record.version,
            sha256: record.samples_sha256.clone(),
        }
    }

    pub fn format() -> String {
        FORMAT.to_owned()
    }
}

/// An adapter as this computer remembers it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Entry {
    pub sha256: String,
    pub card: Card,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trial: Option<Trial>,
}

fn key(sha256: &str) -> String {
    format!("adapter/{sha256}")
}

/// The file of the adapters on a model, with the card inside.
pub fn file(model: &Model, card: &Card) -> PackResult<Vec<u8>> {
    let (tensors, _) = model
        .worn()
        .ok_or_else(|| PackError::internal("the model has no adapter"))?;
    let card = serde_json::to_string(card)?;
    Ok(write(
        &tensors,
        &json!({"format": "pt", "lattice": card}),
        Exact::Full,
    ))
}

/// An adapter that somebody chose, known to this computer and unchanged.
#[derive(Debug)]
pub struct Chosen {
    pub entry: Entry,
    pub bytes: Vec<u8>,
}

/// Reads the adapter of a request. One that this computer did not make has no card to trust.
pub fn chosen(host: &dyn Host, request: &Request) -> PackResult<Option<Chosen>> {
    let Some(blob) = request.blob("adapter") else {
        return Ok(None);
    };
    let bytes = read_all(host, blob, MOST_FILE)?;
    let entry = find(host, &sha256(&bytes))?.ok_or_else(|| {
        PackError::denied("this file is not an adapter that was made here, or it was changed")
            .at("/inputs/adapter")
    })?;
    Ok(Some(Chosen { entry, bytes }))
}

impl Chosen {
    /// Puts the adapter on the model it belongs to.
    pub fn on(&self, base: &mut small_model::base::Base) -> PackResult<()> {
        if self.entry.card.base != base.sha256 {
            return Err(
                PackError::invalid("this adapter belongs to another model").at("/inputs/model")
            );
        }
        base.model
            .wear(&self.entry.card.worn, &Tensors::read(&[&self.bytes])?)
    }
}

pub fn find(host: &dyn Host, sha256: &str) -> PackResult<Option<Entry>> {
    let entry = host.store_get(&key(sha256))?;
    Ok(match entry {
        Some(entry) => Some(serde_json::from_slice(&entry.value.0)?),
        None => None,
    })
}

pub fn keep(host: &dyn Host, entry: &Entry) -> PackResult<()> {
    host.store_apply(&[StoreOp::Put {
        key: key(&entry.sha256),
        value: Bytes(serde_json::to_vec(entry)?),
        expected: None,
    }])?;
    Ok(())
}

pub fn forget(host: &dyn Host, sha256: &str) -> PackResult<()> {
    if find(host, sha256)?.is_none() {
        return Err(PackError::new(ErrorCode::NotFound, "there is no such adapter").at("/sha256"));
    }
    host.store_apply(&[StoreOp::Delete {
        key: key(sha256),
        expected: None,
    }])?;
    Ok(())
}

pub fn all(host: &dyn Host) -> PackResult<Vec<Entry>> {
    let mut found: Vec<Entry> = Vec::new();
    loop {
        let after = found.last().map(|entry| key(&entry.sha256));
        let page = host.store_scan("adapter/", after.as_deref(), PAGE)?;
        if page.is_empty() {
            return Ok(found);
        }
        for entry in page {
            found.push(serde_json::from_slice(&entry.value.0)?);
        }
    }
}

//! A model from the files that somebody chose.

use std::collections::BTreeMap;
use std::fmt;

use lattice_pack_sdk::{
    read_all, Blob, ErrorCode, Host, PackError, PackResult, Request, MAX_BLOB_READ,
};
use serde::Deserialize;
use sha2::{Digest, Sha256};

use crate::files::{head, wrong, Place, Source, MOST_HEAD};
use crate::{Config, Model, Words};

/// Numbers that fit into the memory of this pack beside the work on them.
const MOST_NUMBERS: usize = 1_400_000_000;
const MOST_TEXT: u64 = 256 << 20;

#[derive(Debug)]
pub struct Base {
    pub model: Model,
    pub words: Words,
    /// Words that end an answer.
    pub ends: Vec<u32>,
    /// The only words that a model for guesses offers. Without any it offers all.
    pub offers: Vec<u32>,
    /// Tells this model from every other. Its files may come in any order.
    pub sha256: String,
}

/// The files of a model, whose weights are read when they are asked for. So a computer can hold
/// a part of a model that is larger than its memory.
pub struct Files<'a> {
    host: &'a dyn Host,
    pub config: Config,
    pub words: Words,
    /// Words that end an answer.
    pub ends: Vec<u32>,
    /// The only words that a model for guesses offers. Without any it offers all.
    pub offers: Vec<u32>,
    pub sha256: String,
    places: BTreeMap<String, (&'a Blob, u64, Place)>,
}

impl fmt::Debug for Files<'_> {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        out.debug_struct("Files")
            .field("sha256", &self.sha256)
            .finish_non_exhaustive()
    }
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Ends {
    One(u32),
    Many(Vec<u32>),
}

#[derive(Deserialize)]
struct Told {
    eos_token_id: Option<Ends>,
    #[serde(default)]
    draft_words: Vec<u32>,
}

fn read_some(host: &dyn Host, blob: &Blob, start: u64, count: usize) -> PackResult<Vec<u8>> {
    let mut bytes = Vec::with_capacity(count);
    while bytes.len() < count {
        let left = u32::try_from(count - bytes.len()).unwrap_or(u32::MAX);
        let at = start + bytes.len() as u64;
        let part = host.blob_read(blob.id, at, left.min(MAX_BLOB_READ))?;
        if part.is_empty() {
            return Err(wrong(format!("`{}` is cut off", blob.name)));
        }
        bytes.extend(part);
    }
    Ok(bytes)
}

impl Source for Files<'_> {
    fn has(&self, name: &str) -> bool {
        self.places.contains_key(name)
    }

    fn get(&self, name: &str, shape: &[usize]) -> PackResult<Vec<f32>> {
        let (blob, data, place) = self
            .places
            .get(name)
            .ok_or_else(|| wrong(format!("`{name}` is missing")))?;
        let [start, end] = place.data_offsets;
        let most = shape.iter().product::<usize>().saturating_mul(4);
        let count = end.checked_sub(start).filter(|count| *count <= most);
        let count = count.ok_or_else(|| wrong(format!("`{name}` is cut off")))?;
        let bytes = read_some(self.host, blob, data + start as u64, count)?;
        place.values(name, shape, &bytes)
    }
}

/// Finds `config.json`, the safetensors files and, when there is one, `tokenizer.json`.
pub fn files<'a>(host: &'a dyn Host, request: &'a Request, slot: &str) -> PackResult<Files<'a>> {
    let place = format!("/inputs/{slot}");
    let wrong = |text: &str| PackError::invalid(text).at(&place);
    let mut config = None;
    let mut words = Words::Bytes;
    let (mut ends, mut offers) = (Vec::new(), Vec::new());
    let mut places = BTreeMap::new();
    let mut sums = Vec::new();
    for blob in request.blobs.iter().filter(|blob| blob.slot == slot) {
        let name = blob.name.rsplit(['/', '\\']).next().unwrap_or_default();
        match name {
            "config.json" => {
                let text = read_all(host, blob, MOST_TEXT)?;
                config = Some(Config::read(&text)?);
                let told: Told = serde_json::from_slice(&text)
                    .map_err(|error| wrong(&format!("the configuration: {error}")))?;
                offers = told.draft_words;
                ends = match told.eos_token_id {
                    None => Vec::new(),
                    Some(Ends::One(end)) => vec![end],
                    Some(Ends::Many(ends)) => ends,
                };
            }
            "tokenizer.json" => words = Words::read(&read_all(host, blob, MOST_TEXT)?)?,
            _ if name.ends_with(".safetensors") => {
                let bytes = read_some(host, blob, 0, 8)?;
                let size = bytes
                    .first_chunk()
                    .map_or(0, |size| u64::from_le_bytes(*size));
                let long = usize::try_from(size).unwrap_or(usize::MAX);
                if long > MOST_HEAD || size > blob.size {
                    return Err(wrong("this is not a safetensors file"));
                }
                let (own, _) = head(&read_some(host, blob, 8, long)?)?;
                places.extend(
                    own.into_iter()
                        .map(|(name, place)| (name, (blob, 8 + size, place))),
                );
            }
            _ => continue,
        }
        sums.push(blob.sha256.to_ascii_lowercase());
    }
    let config = config.ok_or_else(|| wrong("`config.json` of the model is missing"))?;
    if places.is_empty() {
        return Err(wrong("the safetensors files of the model are missing"));
    }
    if !words.fits(config.vocab) {
        return Err(wrong("the tokenizer belongs to another model"));
    }
    sums.sort();
    Ok(Files {
        host,
        config,
        words,
        ends,
        offers,
        sha256: Sha256::digest(sums.concat())
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect(),
        places,
    })
}

/// Reads all of a model.
pub fn base(host: &dyn Host, request: &Request, slot: &str) -> PackResult<Base> {
    let files = files(host, request, slot)?;
    if files.config.numbers() > MOST_NUMBERS {
        let text = "this model is too large for the memory of this pack";
        let error = PackError::new(ErrorCode::LimitExceeded, text);
        return Err(error.at(format!("/inputs/{slot}")));
    }
    Ok(Base {
        model: Model::read(files.config.clone(), &files)?,
        words: files.words,
        ends: files.ends,
        offers: files.offers,
        sha256: files.sha256,
    })
}

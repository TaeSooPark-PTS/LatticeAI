//! The model that an adapter belongs to, from the files that somebody chose.

use lattice_pack_sdk::{read_all, ErrorCode, Host, PackError, PackResult, Request};
use small_model::files::Tensors;
use small_model::{Config, Model, Words};
use training_dataset::sha256;

/// Numbers that fit into the memory of this pack beside the work on them.
const MOST_NUMBERS: usize = 1_400_000_000;
const MOST_FILE: u64 = 2 << 30;

#[derive(Debug)]
pub struct Base {
    pub model: Model,
    pub words: Words,
    /// Tells this model from every other. Its files may come in any order.
    pub sha256: String,
}

fn wrong(text: &str) -> PackError {
    PackError::invalid(text).at("/inputs/model")
}

/// Reads `config.json`, the safetensors files and, when there is one, `tokenizer.json`.
pub fn base(host: &dyn Host, request: &Request) -> PackResult<Base> {
    let mut config = None;
    let mut words = Words::Bytes;
    let mut weights = Vec::new();
    let mut sums = Vec::new();
    for blob in request.blobs.iter().filter(|blob| blob.slot == "model") {
        let name = blob.name.rsplit(['/', '\\']).next().unwrap_or_default();
        let bytes = || read_all(host, blob, MOST_FILE);
        match name {
            "config.json" => config = Some(Config::read(&bytes()?)?),
            "tokenizer.json" => words = Words::read(&bytes()?)?,
            _ if name.ends_with(".safetensors") => weights.push(bytes()?),
            _ => continue,
        }
        sums.push(blob.sha256.to_ascii_lowercase());
    }
    let config = config.ok_or_else(|| wrong("`config.json` of the model is missing"))?;
    if weights.is_empty() {
        return Err(wrong("the safetensors files of the model are missing"));
    }
    if config.numbers() > MOST_NUMBERS {
        let text = "this model is too large to learn on this computer";
        return Err(PackError::new(ErrorCode::LimitExceeded, text).at("/inputs/model"));
    }
    if !words.fits(config.vocab) {
        return Err(wrong("the tokenizer belongs to another model"));
    }
    sums.sort();
    let parts: Vec<&[u8]> = weights.iter().map(Vec::as_slice).collect();
    Ok(Base {
        model: Model::read(config, &Tensors::read(&parts)?)?,
        words,
        sha256: sha256(sums.concat().as_bytes()),
    })
}

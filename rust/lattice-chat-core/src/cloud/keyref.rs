use std::path::Path;
use std::sync::OnceLock;

use serde_json::{Map, Value};

pub const CLOUD_KEY_REF_FIELD: &str = "api_key_ref";

pub type KeyLookup = fn(&Path, &Map<String, Value>) -> Option<String>;

static KEY_LOOKUP: OnceLock<KeyLookup> = OnceLock::new();

pub fn install_key_lookup(lookup: KeyLookup) {
    let _ = KEY_LOOKUP.set(lookup);
}

pub fn stored_cloud_key(data_dir: &Path, object: &Map<String, Value>) -> Option<String> {
    let lookup = KEY_LOOKUP.get()?;
    lookup(data_dir, object)
}

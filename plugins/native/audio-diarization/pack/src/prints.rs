//! Voices that the owner asked to remember. A voiceprint identifies a person, so none is stored
//! without an approval for exactly this person and recording, and none ever leaves the pack.

use lattice_pack_sdk::{Bytes, Host, PackError, PackResult, StoreOp};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

const PREFIX: &str = "voice/";
pub const MAX_VOICES: u32 = 200;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Voice {
    pub name: String,
    pub at_ms: u64,
    /// The approval that allowed to keep it.
    pub grant: String,
    /// Recording that it was made from.
    pub recording: String,
    pub vector: Vec<f32>,
}

fn key(name: &str) -> String {
    let digest = Sha256::digest(name.as_bytes());
    let name: String = digest.iter().map(|byte| format!("{byte:02x}")).collect();
    format!("{PREFIX}{name}")
}

pub fn save(host: &dyn Host, voice: &Voice) -> PackResult<()> {
    let value =
        serde_json::to_vec(voice).map_err(|error| PackError::internal(error.to_string()))?;
    host.store_apply(&[StoreOp::Put {
        key: key(&voice.name),
        value: Bytes(value),
        expected: None,
    }])?;
    Ok(())
}

/// Forgets a voice and tells whether it was known.
pub fn forget(host: &dyn Host, name: &str) -> PackResult<bool> {
    let key = key(name);
    let known = host.store_get(&key)?.is_some();
    if known {
        host.store_apply(&[StoreOp::Delete {
            key,
            expected: None,
        }])?;
    }
    Ok(known)
}

pub fn all(host: &dyn Host) -> PackResult<Vec<Voice>> {
    let entries = host.store_scan(PREFIX, None, MAX_VOICES)?;
    let read = |bytes: &Bytes| {
        serde_json::from_slice(&bytes.0)
            .map_err(|_| PackError::internal("a stored voice is damaged"))
    };
    entries.iter().map(|entry| read(&entry.value)).collect()
}

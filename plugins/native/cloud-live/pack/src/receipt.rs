//! Proof of what left this computer. A receipt is stored before the first byte goes out.

use lattice_pack_sdk::{Bytes, Host, PackError, PackResult, StoreOp};
use serde::{Deserialize, Serialize};

use crate::provider::Provider;

const PREFIX: &str = "receipt/";

/// One thing that the owner agreed to send.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Part {
    pub kind: String,
    pub name: String,
    pub sha256: String,
    /// Bytes as they are sent, before they are wrapped into messages.
    pub bytes: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Disclosure {
    /// Nothing was sent.
    Withheld,
    /// Some or all of it was sent, which cannot be undone.
    DisclosedIrrevocable,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Receipt {
    pub id: String,
    pub at_ms: u64,
    pub provider: Provider,
    pub origin: String,
    pub model: String,
    /// The approval that covered it.
    pub grant: String,
    pub parts: Vec<Part>,
    pub disclosure: Disclosure,
    /// Content bytes that went out. Absent while nobody knows, for example after a crash.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sent_bytes: Option<u64>,
}

impl Receipt {
    pub fn save(&self, host: &dyn Host) -> PackResult<()> {
        let value =
            serde_json::to_vec(self).map_err(|error| PackError::internal(error.to_string()))?;
        host.store_apply(&[StoreOp::Put {
            key: format!("{PREFIX}{}", self.id),
            value: Bytes(value),
            expected: None,
        }])?;
        Ok(())
    }
}

/// Receipts in the order they were made, after the given one.
pub fn after(host: &dyn Host, id: Option<&str>, limit: u32) -> PackResult<Vec<Receipt>> {
    let start = id.map(|id| format!("{PREFIX}{id}"));
    let entries = host.store_scan(PREFIX, start.as_deref(), limit)?;
    let read = |bytes: &Bytes| {
        serde_json::from_slice(&bytes.0).map_err(|_| PackError::internal("a receipt is damaged"))
    };
    entries.iter().map(|entry| read(&entry.value)).collect()
}

//! What the pack keeps between runs.

use std::collections::BTreeSet;

use ed25519_dalek::SigningKey;
use federated_query::message::{hex, unhex, Question};
use federated_query::table::Table;
use federated_query::total::Total;
use federated_query::Milli;
use lattice_pack_sdk::{Bytes, ErrorCode, Host, PackError, PackResult, StoreOp};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

const KEY: &str = "key";

/// An organisation that may ask.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Partner {
    pub name: String,
    /// Most that it may cost each table.
    pub limit: Milli,
}

/// A table with the totals that may be asked for.
#[derive(Debug, Serialize, Deserialize)]
pub struct Holding {
    pub person: String,
    #[serde(with = "Text")]
    pub table: Table,
    pub totals: Vec<Total>,
}

#[derive(Serialize, Deserialize)]
#[serde(remote = "Table")]
struct Text {
    columns: Vec<String>,
    rows: Vec<Vec<String>>,
}

impl Holding {
    /// Marks of everybody in the table. Without the key of this organisation they say nothing.
    pub fn people(&self, key: &SigningKey) -> BTreeSet<String> {
        let at = self.table.column(&self.person).unwrap_or(0);
        let cells = self.table.rows.iter().filter_map(|row| row.get(at));
        cells
            .map(|person| {
                let mut hash = Sha256::new();
                hash.update(b"lattice person");
                hash.update(key.to_bytes());
                hash.update(person);
                hex(&hash.finalize()[..12])
            })
            .collect()
    }
}

/// A question that this side sent.
#[derive(Debug, Serialize, Deserialize)]
pub struct Asked {
    pub question: Question,
}

/// An answer that this side gave.
#[derive(Debug, Serialize, Deserialize)]
pub struct Answered {
    pub question: String,
    pub file: String,
}

pub fn put<T: Serialize>(key: &str, value: &T, expected: Option<u64>) -> PackResult<StoreOp> {
    Ok(StoreOp::Put {
        key: key.into(),
        value: Bytes(serde_json::to_vec(value)?),
        expected,
    })
}

pub fn get<T: DeserializeOwned>(host: &dyn Host, key: &str) -> PackResult<Option<(T, u64)>> {
    host.store_get(key)?
        .map(|entry| Ok((serde_json::from_slice(&entry.value.0)?, entry.version)))
        .transpose()
}

/// All records below a place, with their key and version.
pub fn all<T: DeserializeOwned>(
    host: &dyn Host,
    prefix: &str,
) -> PackResult<Vec<(String, T, u64)>> {
    let mut found: Vec<(String, T, u64)> = Vec::new();
    loop {
        let after = found.last().map(|(key, _, _)| key.clone());
        let page = host.store_scan(prefix, after.as_deref(), 100)?;
        if page.is_empty() {
            return Ok(found);
        }
        for entry in page {
            let value = serde_json::from_slice(&entry.value.0)?;
            found.push((entry.key, value, entry.version));
        }
    }
}

/// The signing key of this organisation. The first use makes it.
pub fn key(host: &dyn Host) -> PackResult<SigningKey> {
    for _ in 0..2 {
        if let Some((text, _)) = get::<String>(host, KEY)? {
            let bytes = unhex(&text).ok_or_else(|| PackError::internal("the key is damaged"))?;
            return Ok(SigningKey::from_bytes(&bytes));
        }
        let mut bytes = [0; 32];
        getrandom::fill(&mut bytes).map_err(|error| PackError::internal(error.to_string()))?;
        match host.store_apply(&[put(KEY, &hex(&bytes), Some(0))?]) {
            // WHY: another run made the key at the same moment. That one counts.
            Err(error) if error.code != ErrorCode::Conflict => return Err(error),
            _ => {}
        }
    }
    Err(PackError::internal("the key could not be saved"))
}

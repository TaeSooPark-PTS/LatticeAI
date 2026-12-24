//! What packs store, one set per workspace and pack.

use std::path::Path;
use std::sync::Mutex;

use chacha20poly1305::aead::{Aead, Payload};
use chacha20poly1305::{KeyInit, XChaCha20Poly1305, XNonce};
use lattice_plugin_api::manifest::{Durability, StoreCapability};
use lattice_plugin_api::types::{Bytes, ErrorCode, PackError, PackResult, StoreEntry, StoreOp};
use rusqlite::{params, Connection, OptionalExtension, Row, Transaction, TransactionBehavior};

use crate::lock;

const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS pack_records (
    workspace TEXT NOT NULL,
    pack TEXT NOT NULL,
    key TEXT NOT NULL,
    value BLOB NOT NULL,
    size INTEGER NOT NULL,
    version INTEGER NOT NULL,
    PRIMARY KEY (workspace, pack, key)
) WITHOUT ROWID;
CREATE TABLE IF NOT EXISTS pack_revisions (
    workspace TEXT NOT NULL,
    pack TEXT NOT NULL,
    revision INTEGER NOT NULL,
    derived INTEGER NOT NULL,
    PRIMARY KEY (workspace, pack)
) WITHOUT ROWID;
";

const NONCE: usize = 24;
/// Most entries in one answer to a scan.
const MOST_SCANNED: u32 = 1_000;
/// Most bytes in one answer to a scan, so that it fits in a message.
const MOST_SCANNED_BYTES: usize = 5 * 1024 * 1024;
const MAX_KEY_BYTES: usize = 1_024;

/// The records of all packs.
pub struct Records {
    connection: Mutex<Connection>,
    key: [u8; 32],
}

/// The part that one run may touch.
#[derive(Debug, Clone)]
pub struct Shelf<'a> {
    pub workspace: &'a str,
    pub pack: &'a str,
    pub rules: &'a StoreCapability,
}

/// SQLite has signed numbers only. Versions and sizes never come near its largest one.
fn signed(number: u64) -> i64 {
    i64::try_from(number).unwrap_or(i64::MAX)
}

fn number(row: &Row<'_>, column: usize) -> rusqlite::Result<u64> {
    row.get::<_, i64>(column)
        .map(|value| value.max(0).unsigned_abs())
}

fn failed(error: impl std::fmt::Display) -> PackError {
    PackError::new(
        ErrorCode::Unavailable,
        format!("the records of the pack: {error}"),
    )
}

impl Records {
    pub fn open(path: &Path, key: [u8; 32]) -> PackResult<Self> {
        let connection = lattice_base::store::open_read_write(path).map_err(failed)?;
        connection.execute_batch(SCHEMA).map_err(failed)?;
        Ok(Self {
            connection: Mutex::new(connection),
            key,
        })
    }

    fn cipher(&self) -> XChaCha20Poly1305 {
        XChaCha20Poly1305::new(&self.key.into())
    }

    /// Ties a value to its place, so that it cannot be moved to another key, pack or workspace.
    fn place(shelf: &Shelf<'_>, key: &str, version: u64) -> Vec<u8> {
        let mut place = Vec::new();
        for part in [shelf.workspace, shelf.pack, key] {
            place.extend_from_slice(&(part.len() as u64).to_be_bytes());
            place.extend_from_slice(part.as_bytes());
        }
        place.extend_from_slice(&version.to_be_bytes());
        place
    }

    fn seal(
        &self,
        shelf: &Shelf<'_>,
        key: &str,
        version: u64,
        value: &[u8],
    ) -> PackResult<Vec<u8>> {
        if !shelf.rules.encrypted {
            return Ok(value.to_vec());
        }
        let mut nonce = [0; NONCE];
        getrandom::fill(&mut nonce).map_err(failed)?;
        let place = Self::place(shelf, key, version);
        let payload = Payload {
            msg: value,
            aad: &place,
        };
        let sealed = self
            .cipher()
            .encrypt(XNonce::from_slice(&nonce), payload)
            .map_err(failed)?;
        Ok([nonce.as_slice(), &sealed].concat())
    }

    fn unseal(
        &self,
        shelf: &Shelf<'_>,
        key: &str,
        version: u64,
        stored: Vec<u8>,
    ) -> PackResult<Vec<u8>> {
        if !shelf.rules.encrypted {
            return Ok(stored);
        }
        let (nonce, sealed) = stored
            .split_at_checked(NONCE)
            .ok_or_else(|| failed("a value is damaged"))?;
        let place = Self::place(shelf, key, version);
        let payload = Payload {
            msg: sealed,
            aad: &place,
        };
        self.cipher()
            .decrypt(XNonce::from_slice(nonce), payload)
            .map_err(|_| failed("a value is damaged or belongs to another installation"))
    }

    pub fn get(&self, shelf: &Shelf<'_>, key: &str) -> PackResult<Option<StoreEntry>> {
        let row: Option<(Vec<u8>, u64)> = lock(&self.connection)
            .prepare_cached(
                "SELECT value, version FROM pack_records
                 WHERE workspace = ?1 AND pack = ?2 AND key = ?3",
            )
            .and_then(|mut statement| {
                statement
                    .query_row(params![shelf.workspace, shelf.pack, key], |row| {
                        Ok((row.get(0)?, number(row, 1)?))
                    })
                    .optional()
            })
            .map_err(failed)?;
        row.map(|(stored, version)| self.entry(shelf, key.to_owned(), version, stored))
            .transpose()
    }

    fn entry(
        &self,
        shelf: &Shelf<'_>,
        key: String,
        version: u64,
        stored: Vec<u8>,
    ) -> PackResult<StoreEntry> {
        let value = Bytes(self.unseal(shelf, &key, version, stored)?);
        Ok(StoreEntry {
            key,
            value,
            version,
        })
    }

    pub fn scan(
        &self,
        shelf: &Shelf<'_>,
        prefix: &str,
        after: Option<&str>,
        limit: u32,
    ) -> PackResult<Vec<StoreEntry>> {
        let connection = lock(&self.connection);
        let mut statement = connection
            .prepare_cached(
                "SELECT key, value, version FROM pack_records
                 WHERE workspace = ?1 AND pack = ?2 AND key >= ?3 AND (?4 IS NULL OR key > ?4)
                 ORDER BY key LIMIT ?5",
            )
            .map_err(failed)?;
        let rows = statement
            .query_map(
                params![
                    shelf.workspace,
                    shelf.pack,
                    prefix,
                    after,
                    limit.min(MOST_SCANNED)
                ],
                |row| Ok((row.get(0)?, row.get(1)?, number(row, 2)?)),
            )
            .map_err(failed)?;
        let (mut entries, mut bytes) = (Vec::new(), 0);
        for row in rows {
            let (key, stored, version): (String, Vec<u8>, u64) = row.map_err(failed)?;
            if !key.starts_with(prefix) {
                break;
            }
            bytes += key.len() + stored.len();
            if bytes > MOST_SCANNED_BYTES && !entries.is_empty() {
                break;
            }
            entries.push(self.entry(shelf, key, version, stored)?);
        }
        Ok(entries)
    }

    /// Applies every operation or none, and answers the new revision.
    pub fn apply(&self, shelf: &Shelf<'_>, operations: &[StoreOp]) -> PackResult<u64> {
        let mut connection = lock(&self.connection);
        let change = connection
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(failed)?;
        for operation in operations {
            self.apply_one(&change, shelf, operation)?;
        }
        let size: u64 = change
            .query_row(
                "SELECT COALESCE(SUM(size), 0) FROM pack_records WHERE workspace = ?1 AND pack = ?2",
                [shelf.workspace, shelf.pack],
                |row| number(row, 0),
            )
            .map_err(failed)?;
        let most = u64::from(shelf.rules.max_mib) * 1024 * 1024;
        if size > most {
            return Err(PackError::new(
                ErrorCode::LimitExceeded,
                format!("the store would hold {size} bytes; the limit is {most}"),
            ));
        }
        let derived = shelf.rules.durability == Durability::Derived;
        let revision = change
            .query_row(
                "INSERT INTO pack_revisions (workspace, pack, revision, derived)
                 VALUES (?1, ?2, 1, ?3)
                 ON CONFLICT (workspace, pack)
                 DO UPDATE SET revision = revision + 1, derived = ?3
                 RETURNING revision",
                params![shelf.workspace, shelf.pack, derived],
                |row| number(row, 0),
            )
            .map_err(failed)?;
        change.commit().map_err(failed)?;
        Ok(revision)
    }

    fn apply_one(
        &self,
        change: &Transaction<'_>,
        shelf: &Shelf<'_>,
        operation: &StoreOp,
    ) -> PackResult<()> {
        let (StoreOp::Put { key, expected, .. } | StoreOp::Delete { key, expected }) = operation;
        if key.is_empty() || key.len() > MAX_KEY_BYTES {
            return Err(PackError::invalid(format!(
                "a key has 1 to {MAX_KEY_BYTES} bytes"
            )));
        }
        let current: u64 = change
            .prepare_cached(
                "SELECT version FROM pack_records
                 WHERE workspace = ?1 AND pack = ?2 AND key = ?3",
            )
            .and_then(|mut statement| {
                statement
                    .query_row([shelf.workspace, shelf.pack, key], |row| number(row, 0))
                    .optional()
            })
            .map_err(failed)?
            .unwrap_or(0);
        if expected.is_some_and(|expected| expected != current) {
            return Err(PackError::new(
                ErrorCode::Conflict,
                format!("`{key}` is at version {current}"),
            ));
        }
        match operation {
            StoreOp::Put { value, .. } => {
                let version = current + 1;
                let stored = self.seal(shelf, key, version, &value.0)?;
                let size = signed((key.len() + value.0.len()) as u64);
                change.execute(
                    "INSERT OR REPLACE INTO pack_records
                     (workspace, pack, key, value, size, version) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                    params![
                        shelf.workspace,
                        shelf.pack,
                        key,
                        stored,
                        size,
                        signed(version)
                    ],
                )
            }
            StoreOp::Delete { .. } => change.execute(
                "DELETE FROM pack_records WHERE workspace = ?1 AND pack = ?2 AND key = ?3",
                [shelf.workspace, shelf.pack, key],
            ),
        }
        .map(|_| ())
        .map_err(failed)
    }

    /// Bytes that a pack keeps in a workspace.
    pub fn size(&self, workspace: &str, pack: &str) -> PackResult<u64> {
        lock(&self.connection)
            .query_row(
                "SELECT COALESCE(SUM(size), 0) FROM pack_records WHERE workspace = ?1 AND pack = ?2",
                [workspace, pack],
                |row| number(row, 0),
            )
            .map_err(failed)
    }

    /// Deletes what a pack keeps, in one workspace or in all of them.
    pub fn erase(&self, pack: &str, workspace: Option<&str>) -> PackResult<()> {
        let mut connection = lock(&self.connection);
        let change = connection.transaction().map_err(failed)?;
        for table in ["pack_records", "pack_revisions"] {
            change
                .execute(
                    &format!(
                        "DELETE FROM {table} WHERE pack = ?1 AND (?2 IS NULL OR workspace = ?2)"
                    ),
                    params![pack, workspace],
                )
                .map_err(failed)?;
        }
        change.commit().map_err(failed)
    }
}

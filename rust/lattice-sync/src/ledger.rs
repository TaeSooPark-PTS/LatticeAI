//! What this device knows about the others: whom it trusts, which workspaces it shares and the
//! newest states of every shared document.
//!
//! The ledger is a SQLite file of its own beside the knowledge graph. Documents and workspace keys
//! are sealed in it with keys that come from the device secret. The graph itself is only touched
//! through a [`Projection`], and only from the state that the ledger saw last, so a change that
//! the owner makes in between becomes an edit of its own instead of being written over.

mod devices;
mod documents;
mod spaces;

use std::path::Path;

use lattice_base::store::{CoreError, Store};
use rusqlite::{OptionalExtension, Transaction};

use crate::identity::DeviceKey;
use crate::seal::{open, seal, Envelope};
use crate::{random, Error, HardwareKey, Id, Result};

pub use devices::Device;
pub use documents::{
    Captured, Conflict, Fate, Imported, LocalDocument, Outcome, Page, Projected, Projection, Target,
};
pub use spaces::{KeyState, Offer, Space};

const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS meta (name TEXT PRIMARY KEY, value BLOB NOT NULL);
CREATE TABLE IF NOT EXISTS devices (
    id BLOB PRIMARY KEY, name TEXT NOT NULL, addresses TEXT NOT NULL,
    revoked INTEGER NOT NULL DEFAULT 0, paired_at INTEGER NOT NULL, seen_at INTEGER);
CREATE TABLE IF NOT EXISTS spaces (
    id BLOB PRIMARY KEY, workspace TEXT NOT NULL, owner TEXT NOT NULL, name TEXT NOT NULL,
    key BLOB NOT NULL, epoch INTEGER NOT NULL, policy TEXT NOT NULL DEFAULT '{}');
CREATE TABLE IF NOT EXISTS members (
    space BLOB NOT NULL REFERENCES spaces(id) ON DELETE CASCADE, device BLOB NOT NULL,
    PRIMARY KEY (space, device));
CREATE TABLE IF NOT EXISTS offers (
    space BLOB PRIMARY KEY, device BLOB NOT NULL, name TEXT NOT NULL,
    key BLOB NOT NULL, epoch INTEGER NOT NULL);
CREATE TABLE IF NOT EXISTS heads (
    seq INTEGER PRIMARY KEY AUTOINCREMENT,
    space BLOB NOT NULL REFERENCES spaces(id) ON DELETE CASCADE,
    document BLOB NOT NULL, origin BLOB, sealed BLOB NOT NULL);
CREATE INDEX IF NOT EXISTS heads_by_document ON heads (space, document);
CREATE TABLE IF NOT EXISTS documents (
    space BLOB NOT NULL REFERENCES spaces(id) ON DELETE CASCADE, document BLOB NOT NULL,
    name TEXT, shown BLOB, clock TEXT, pending INTEGER NOT NULL DEFAULT 0,
    branches INTEGER NOT NULL DEFAULT 1, blocked TEXT, scan INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY (space, document));
CREATE INDEX IF NOT EXISTS documents_pending ON documents (space) WHERE pending = 1;
CREATE INDEX IF NOT EXISTS documents_branched ON documents (space) WHERE branches > 1;
CREATE TABLE IF NOT EXISTS cursors (
    space BLOB NOT NULL REFERENCES spaces(id) ON DELETE CASCADE, device BLOB NOT NULL,
    lineage BLOB NOT NULL, pulled INTEGER NOT NULL DEFAULT 0, pushed INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY (space, device));
CREATE TABLE IF NOT EXISTS once (kind TEXT NOT NULL, id BLOB NOT NULL, note TEXT NOT NULL,
    PRIMARY KEY (kind, id));
";

/// The sync state of this device.
pub struct Ledger {
    store: Store,
    key: DeviceKey,
    lineage: Id,
}

impl std::fmt::Debug for Ledger {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("Ledger")
            .field("path", &self.store.path())
            .finish_non_exhaustive()
    }
}

fn failed(_: CoreError) -> Error {
    Error::Storage
}

fn broken(_: rusqlite::Error) -> Error {
    Error::Storage
}

fn number(value: u64) -> i64 {
    i64::try_from(value).unwrap_or(i64::MAX)
}

fn count(value: i64) -> u64 {
    u64::try_from(value).unwrap_or(0)
}

fn as_id(bytes: Vec<u8>) -> Result<Id> {
    bytes.try_into().map_err(|_| Error::Storage)
}

impl Ledger {
    pub fn open(path: &Path, key: DeviceKey) -> Result<Self> {
        let store = Store::open_with_sizes(path, 1, 1).map_err(failed)?;
        let fresh = random()?;
        let lineage = store
            .with_write_txn(|txn| {
                txn.execute_batch(SCHEMA)?;
                txn.execute(
                    "INSERT INTO meta (name, value) VALUES ('lineage', ?1) \
                     ON CONFLICT (name) DO NOTHING",
                    [fresh.as_slice()],
                )?;
                let lineage: Vec<u8> =
                    txn.query_row("SELECT value FROM meta WHERE name = 'lineage'", [], |row| {
                        row.get(0)
                    })?;
                Ok(lineage)
            })
            .map_err(failed)?;
        Ok(Self {
            store,
            key,
            lineage: as_id(lineage)?,
        })
    }

    pub fn key(&self) -> &DeviceKey {
        &self.key
    }

    pub fn device(&self) -> Id {
        self.key.public()
    }

    /// Tells one ledger file from another, so that a new one is read from its beginning.
    pub fn lineage(&self) -> Id {
        self.lineage
    }

    /// Everything that `work` writes is kept, or nothing when it fails.
    fn change<T>(&self, work: impl FnOnce(&Transaction<'_>) -> Result<T>) -> Result<T> {
        self.store
            .with_write_conn(|conn| {
                let txn =
                    conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
                let done = work(&txn);
                if done.is_ok() {
                    txn.commit()?;
                }
                Ok(done)
            })
            .map_err(failed)?
    }

    fn read<T>(&self, work: impl FnOnce(&rusqlite::Connection) -> Result<T>) -> Result<T> {
        self.store
            .with_read_conn(|conn| Ok(work(conn)))
            .map_err(failed)?
    }

    fn wrap(&self, context: &Id, secret: &Id) -> Result<Vec<u8>> {
        Ok(seal(&self.key.wrapping_key(), context, secret)?.to_bytes())
    }

    fn unwrap_key(&self, context: &Id, wrapped: &[u8]) -> Result<Id> {
        let envelope = Envelope::from_bytes(wrapped)?;
        open(&self.key.wrapping_key(), context, &envelope)?
            .try_into()
            .map_err(|_| Error::Invalid)
    }

    /// Notes that `id` was handled. It fails with [`Error::Replay`] when it was noted before.
    pub fn once(&self, kind: &str, id: Id, note: &str) -> Result<()> {
        self.change(|txn| note_once(txn, kind, id, note))
    }

    /// What was noted with [`Ledger::once`], or nothing.
    pub fn noted(&self, kind: &str, id: Id) -> Result<Option<String>> {
        self.read(|conn| {
            conn.query_row(
                "SELECT note FROM once WHERE kind = ?1 AND id = ?2",
                rusqlite::params![kind, id.as_slice()],
                |row| row.get(0),
            )
            .optional()
            .map_err(broken)
        })
    }

    /// Changes the note of something that was noted before.
    pub fn amend(&self, kind: &str, id: Id, note: &str) -> Result<()> {
        self.change(|txn| {
            let changed = txn
                .execute(
                    "UPDATE once SET note = ?3 WHERE kind = ?1 AND id = ?2",
                    rusqlite::params![kind, id.as_slice(), note],
                )
                .map_err(broken)?;
            (changed == 1).then_some(()).ok_or(Error::Invalid)
        })
    }

    /// Takes a note back, because what it announced did not happen.
    pub fn undo(&self, kind: &str, id: Id) -> Result<()> {
        self.change(|txn| {
            txn.execute(
                "DELETE FROM once WHERE kind = ?1 AND id = ?2",
                rusqlite::params![kind, id.as_slice()],
            )
            .map(|_| ())
            .map_err(broken)
        })
    }

    /// All notes of one kind.
    pub fn notes(&self, kind: &str) -> Result<Vec<(Id, String)>> {
        self.read(|conn| {
            let mut statement = conn
                .prepare("SELECT id, note FROM once WHERE kind = ?1 ORDER BY rowid")
                .map_err(broken)?;
            let rows = statement
                .query_map([kind], |row| Ok((row.get::<_, Vec<u8>>(0)?, row.get(1)?)))
                .map_err(broken)?;
            rows.map(|row| {
                let (id, note) = row.map_err(broken)?;
                Ok((as_id(id)?, note))
            })
            .collect()
        })
    }
}

fn note_once(txn: &Transaction<'_>, kind: &str, id: Id, note: &str) -> Result<()> {
    let added = txn
        .execute(
            "INSERT INTO once (kind, id, note) VALUES (?1, ?2, ?3) ON CONFLICT DO NOTHING",
            rusqlite::params![kind, id.as_slice(), note],
        )
        .map_err(broken)?;
    (added == 1).then_some(()).ok_or(Error::Replay)
}

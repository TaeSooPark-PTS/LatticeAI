use lattice_base::store::CoreError;
use rusqlite::{Connection, OptionalExtension};
use serde::{Deserialize, Serialize};

use super::seal::{object_sql, outbox_exists};

/// Scope recorded when a change cannot be attributed to one workspace. It affects every reader.
pub const GLOBAL_SCOPE: &str = "*";

pub const LINEAGE_KEY: &str = "lineage";

const OUTBOX_SQL: &str = "CREATE TABLE IF NOT EXISTS graph_outbox(\
     seq INTEGER PRIMARY KEY, at_ms INTEGER NOT NULL, effects BLOB NOT NULL)";

/// One tracked table and workspace scope changed by a write transaction.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct GraphTouch {
    pub kind: String,
    pub scope: String,
    #[serde(default)]
    pub visibility_changed: bool,
}

impl GraphTouch {
    pub fn affects(&self, scope: &str) -> bool {
        self.scope == GLOBAL_SCOPE || scope == GLOBAL_SCOPE || self.scope == scope
    }
}

/// A committed write transaction, in commit order.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GraphOutboxEntry {
    pub seq: u64,
    pub at_ms: i64,
    pub effects: Vec<GraphTouch>,
}

impl GraphOutboxEntry {
    pub fn affects(&self, scope: &str) -> bool {
        self.effects.iter().any(|touch| touch.affects(scope))
    }
}

/// The commit position of a store. Positions are only comparable within one lineage.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct GraphEpoch {
    pub lineage: [u8; 16],
    pub seq: u64,
}

/// The oldest store state a reader of `scope` may be served from.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReadFence {
    pub lineage: [u8; 16],
    pub scope: String,
    pub min_seq: u64,
}

impl ReadFence {
    /// Captures a fence at the current commit position, or `None` on an unmigrated store.
    pub fn capture(conn: &Connection, scope: &str) -> Result<Option<Self>, CoreError> {
        Ok(read_epoch(conn)?.map(|epoch| Self {
            lineage: epoch.lineage,
            scope: scope.to_string(),
            min_seq: epoch.seq,
        }))
    }

    /// Whether an index that applied everything up to `epoch` satisfies this fence.
    ///
    /// An epoch from another lineage never does, however large its sequence is.
    pub fn is_satisfied_by(&self, epoch: &GraphEpoch) -> bool {
        self.lineage == epoch.lineage && epoch.seq >= self.min_seq
    }
}

pub(crate) fn encode_effects(touches: &[GraphTouch]) -> Result<Vec<u8>, serde_json::Error> {
    serde_json::to_vec(touches)
}

fn decode_lineage(raw: &str) -> Option<[u8; 16]> {
    if raw.len() != 32 || !raw.is_ascii() {
        return None;
    }
    let mut lineage = [0u8; 16];
    for (index, byte) in lineage.iter_mut().enumerate() {
        *byte = u8::from_str_radix(raw.get(index * 2..index * 2 + 2)?, 16).ok()?;
    }
    Some(lineage)
}

/// Reads the store lineage, or `None` when the store has none or it is malformed.
pub fn read_lineage(conn: &Connection) -> Result<Option<[u8; 16]>, CoreError> {
    if object_sql(conn, "table", "kg_meta")?.is_none() {
        return Ok(None);
    }
    let raw: Option<String> = conn
        .query_row(
            "SELECT value FROM kg_meta WHERE key = ?1",
            [LINEAGE_KEY],
            |row| row.get(0),
        )
        .optional()?;
    Ok(raw.as_deref().and_then(decode_lineage))
}

/// Replaces the lineage with a random one. Call after restoring or importing over a store.
///
/// Returns `None` on a store without `kg_meta`, which gets its lineage when it is migrated.
pub fn regenerate_lineage(conn: &Connection) -> Result<Option<[u8; 16]>, CoreError> {
    if object_sql(conn, "table", "kg_meta")?.is_none() {
        return Ok(None);
    }
    conn.execute(
        "INSERT INTO kg_meta(key, value) VALUES (?1, lower(hex(randomblob(16)))) \
         ON CONFLICT(key) DO UPDATE SET value = excluded.value",
        [LINEAGE_KEY],
    )?;
    read_lineage(conn)
}

/// Makes this store's lineage part of every prompt-cache key.
///
/// Call when a store starts being served and after its content was replaced. If the lineage cannot
/// be read, prompts cached so far are retired all the same.
pub fn serve_lineage(conn: &Connection) -> Result<(), CoreError> {
    let lineage = read_lineage(conn);
    lattice_base::runtime::epoch::adopt_lineage(lineage.as_ref().ok().copied().flatten());
    lineage.map(|_| ())
}

/// Reads the current lineage and last commit sequence without scanning graph rows.
pub fn read_epoch(conn: &Connection) -> Result<Option<GraphEpoch>, CoreError> {
    if !outbox_exists(conn)? {
        return Ok(None);
    }
    let Some(lineage) = read_lineage(conn)? else {
        return Ok(None);
    };
    let seq: i64 = conn.query_row(
        "SELECT COALESCE(MAX(seq), 0) FROM graph_outbox",
        [],
        |row| row.get(0),
    )?;
    Ok(Some(GraphEpoch {
        lineage,
        seq: u64::try_from(seq).unwrap_or(0),
    }))
}

/// Reads up to `limit` commits after `after_seq`, oldest first.
///
/// A gap between `after_seq` and the first entry means the outbox was pruned past the reader,
/// which must then rebuild instead of applying a delta.
pub fn read_outbox(
    conn: &Connection,
    after_seq: u64,
    limit: usize,
) -> Result<Vec<GraphOutboxEntry>, CoreError> {
    let mut statement = conn.prepare(
        "SELECT seq, at_ms, effects FROM graph_outbox WHERE seq > ?1 ORDER BY seq LIMIT ?2",
    )?;
    let rows = statement.query_map(
        [
            i64::try_from(after_seq).unwrap_or(i64::MAX),
            i64::try_from(limit).unwrap_or(i64::MAX),
        ],
        |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, i64>(1)?,
                row.get::<_, Vec<u8>>(2)?,
            ))
        },
    )?;
    let mut entries = Vec::new();
    for row in rows {
        let (seq, at_ms, raw) = row?;
        let effects = serde_json::from_slice(&raw)
            .map_err(|error| CoreError::Runtime(format!("graph_outbox row {seq}: {error}")))?;
        entries.push(GraphOutboxEntry {
            seq: u64::try_from(seq).unwrap_or(0),
            at_ms,
            effects,
        });
    }
    Ok(entries)
}

/// Deletes commits up to `through_seq`, always keeping the newest so sequences never restart.
pub fn prune_outbox(conn: &Connection, through_seq: u64) -> Result<usize, CoreError> {
    Ok(conn.execute(
        "DELETE FROM graph_outbox WHERE seq <= ?1 \
         AND seq < (SELECT MAX(seq) FROM graph_outbox)",
        [i64::try_from(through_seq).unwrap_or(i64::MAX)],
    )?)
}

/// How long a commit stays readable for indexes that follow the outbox.
pub const OUTBOX_RETENTION_MS: i64 = 7 * 24 * 60 * 60 * 1_000;
/// How many commits stay readable, however recent they are.
pub const OUTBOX_RETAINED_ROWS: i64 = 100_000;
/// The most commits one pass deletes, so that it holds the writer only briefly.
const PRUNE_ROWS: i64 = 5_000;

/// Deletes one batch of commits that are past the retention age or count.
///
/// Returns how many were deleted. Indexes that lag further than this rebuild from the tables.
pub fn prune_expired_outbox(conn: &Connection, now_ms: i64) -> Result<usize, CoreError> {
    let expired: Option<i64> = conn.query_row(
        "SELECT MAX(seq) FROM (SELECT seq, at_ms FROM graph_outbox ORDER BY seq LIMIT ?1) \
         WHERE at_ms < ?2 OR seq <= (SELECT MAX(seq) FROM graph_outbox) - ?3",
        [
            PRUNE_ROWS,
            now_ms - OUTBOX_RETENTION_MS,
            OUTBOX_RETAINED_ROWS,
        ],
        |row| row.get(0),
    )?;
    match expired.and_then(|seq| u64::try_from(seq).ok()) {
        Some(through) => prune_outbox(conn, through),
        None => Ok(0),
    }
}

/// Steps applied by [`migrate_ladder`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MigrationReport {
    pub from: i64,
    pub to: i64,
    pub applied: Vec<&'static str>,
}

/// Raises a store of format `from` to the current format and repairs a damaged seal.
pub fn migrate_ladder(conn: &Connection, from: i64) -> Result<MigrationReport, CoreError> {
    let mut applied = Vec::new();
    migrate_v4_to_v5(conn)?;
    if from < 5 {
        applied.push("v4->v5");
    }
    Ok(MigrationReport {
        from,
        to: super::schema::KG_DB_FORMAT_VERSION,
        applied,
    })
}

/// Adds `graph_outbox`, the lineage and the `lattice_touch` triggers. Safe to repeat.
pub fn migrate_v4_to_v5(conn: &Connection) -> Result<(), CoreError> {
    conn.execute_batch(OUTBOX_SQL)?;
    let unguarded = !super::seal::install_touch_triggers(conn)?.is_empty();
    if unguarded || read_lineage(conn)?.is_none() {
        regenerate_lineage(conn)?;
    }
    Ok(())
}

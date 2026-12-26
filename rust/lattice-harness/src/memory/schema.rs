use std::path::Path;
use std::time::Duration;

use lattice_harness_api::ids::{MemoryId, RunId, SessionId};
use lattice_harness_api::memory::{MemoryKind, MemoryRecord, MemoryTier};
use lattice_harness_api::{HarnessError, HarnessResult};
use rusqlite::types::Type;
use rusqlite::{params, Connection, ErrorCode, Params, Row};

pub const DB_FILE_NAME: &str = "harness_memory.sqlite";
pub const SCHEMA_VERSION: i64 = 1;

const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS memory_schema (
    version INTEGER PRIMARY KEY
);
CREATE TABLE IF NOT EXISTS memory_records (
    id TEXT PRIMARY KEY,
    tier TEXT NOT NULL,
    kind TEXT NOT NULL,
    text TEXT NOT NULL,
    norm_text TEXT NOT NULL,
    token_key TEXT NOT NULL,
    tags TEXT NOT NULL DEFAULT '[]',
    confidence REAL NOT NULL,
    verified INTEGER NOT NULL DEFAULT 0,
    created_ms INTEGER NOT NULL,
    last_used_ms INTEGER NOT NULL,
    uses INTEGER NOT NULL DEFAULT 0,
    session TEXT,
    source_run TEXT,
    supersedes TEXT,
    pending_supersedes TEXT,
    superseded_by TEXT,
    quarantined INTEGER NOT NULL DEFAULT 0,
    quarantine_reason TEXT,
    quarantine_reported INTEGER NOT NULL DEFAULT 0,
    conflicts TEXT NOT NULL DEFAULT '[]'
);
CREATE INDEX IF NOT EXISTS memory_records_tier ON memory_records(tier, verified);
CREATE INDEX IF NOT EXISTS memory_records_session ON memory_records(session);
CREATE INDEX IF NOT EXISTS memory_records_norm ON memory_records(tier, norm_text);
CREATE INDEX IF NOT EXISTS memory_records_window ON memory_records(created_ms, last_used_ms);
CREATE TABLE IF NOT EXISTS memory_episodes (
    run_id TEXT PRIMARY KEY,
    memory_id TEXT NOT NULL,
    session TEXT,
    task TEXT NOT NULL,
    success INTEGER NOT NULL,
    steps TEXT NOT NULL,
    failure_signature TEXT,
    model TEXT NOT NULL,
    tokens INTEGER NOT NULL,
    cost_usd REAL NOT NULL,
    duration_ms INTEGER NOT NULL,
    recorded_ms INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS memory_reviews (
    memory_id TEXT PRIMARY KEY,
    target TEXT,
    reason TEXT NOT NULL,
    status TEXT NOT NULL DEFAULT 'pending',
    staged_ms INTEGER NOT NULL,
    decided_ms INTEGER
);
CREATE INDEX IF NOT EXISTS memory_reviews_status ON memory_reviews(status, staged_ms);
CREATE TABLE IF NOT EXISTS memory_rejections (
    key TEXT PRIMARY KEY,
    decided_ms INTEGER NOT NULL
);
";

pub const COLUMNS: &str = "id, tier, kind, text, tags, confidence, verified, created_ms, \
last_used_ms, uses, session, source_run, supersedes, pending_supersedes, superseded_by, \
quarantined, quarantine_reason, quarantine_reported, conflicts, token_key";

#[derive(Debug, Clone, PartialEq)]
pub struct StoredRow {
    pub record: MemoryRecord,
    pub pending_supersedes: Option<MemoryId>,
    pub superseded_by: Option<MemoryId>,
    pub quarantined: bool,
    pub quarantine_reason: Option<String>,
    pub quarantine_reported: bool,
    pub conflicts: Vec<MemoryId>,
    pub token_key: String,
}

impl StoredRow {
    pub fn is_live(&self) -> bool {
        self.superseded_by.is_none()
    }
}

pub fn storage_error(error: rusqlite::Error) -> HarnessError {
    let busy = matches!(
        error.sqlite_error_code(),
        Some(ErrorCode::DatabaseBusy) | Some(ErrorCode::DatabaseLocked)
    );
    if busy {
        HarnessError::backend("harness_memory", error.to_string(), true)
    } else {
        HarnessError::Storage {
            detail: error.to_string(),
        }
    }
}

pub fn io_error(error: std::io::Error) -> HarnessError {
    use std::io::ErrorKind;
    match error.kind() {
        ErrorKind::Interrupted | ErrorKind::WouldBlock | ErrorKind::TimedOut => {
            HarnessError::backend("harness_memory", error.to_string(), true)
        }
        _ => HarnessError::Storage {
            detail: error.to_string(),
        },
    }
}

pub fn open(path: &Path) -> HarnessResult<Connection> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(io_error)?;
    }
    let conn =
        lattice_base::store::sealed::connect_to_write(path).map_err(|error| match error {
            lattice_base::store::CoreError::Sqlite(error) => storage_error(error),
            other => HarnessError::Storage {
                detail: other.to_string(),
            },
        })?;
    conn.busy_timeout(Duration::from_secs(5))
        .map_err(storage_error)?;
    conn.query_row("PRAGMA journal_mode=WAL", [], |row| row.get::<_, String>(0))
        .map_err(storage_error)?;
    conn.execute_batch(SCHEMA).map_err(storage_error)?;
    crate::memory::review::upgrade(&conn)?;
    conn.execute(
        "INSERT OR IGNORE INTO memory_schema(version) VALUES (?1)",
        params![SCHEMA_VERSION],
    )
    .map_err(storage_error)?;
    Ok(conn)
}

pub fn to_i64(value: u64) -> i64 {
    i64::try_from(value).unwrap_or(i64::MAX)
}

pub fn to_u64(value: i64) -> u64 {
    u64::try_from(value).unwrap_or(0)
}

pub fn tier_str(tier: MemoryTier) -> &'static str {
    match tier {
        MemoryTier::Working => "working",
        MemoryTier::Episodic => "episodic",
        MemoryTier::Semantic => "semantic",
        MemoryTier::Procedural => "procedural",
    }
}

pub fn parse_tier(value: &str) -> Option<MemoryTier> {
    match value {
        "working" => Some(MemoryTier::Working),
        "episodic" => Some(MemoryTier::Episodic),
        "semantic" => Some(MemoryTier::Semantic),
        "procedural" => Some(MemoryTier::Procedural),
        _ => None,
    }
}

pub fn kind_str(kind: MemoryKind) -> &'static str {
    match kind {
        MemoryKind::Fact => "fact",
        MemoryKind::Preference => "preference",
        MemoryKind::Rule => "rule",
        MemoryKind::Skill => "skill",
        MemoryKind::Trajectory => "trajectory",
        MemoryKind::Observation => "observation",
    }
}

pub fn parse_kind(value: &str) -> Option<MemoryKind> {
    match value {
        "fact" => Some(MemoryKind::Fact),
        "preference" => Some(MemoryKind::Preference),
        "rule" => Some(MemoryKind::Rule),
        "skill" => Some(MemoryKind::Skill),
        "trajectory" => Some(MemoryKind::Trajectory),
        "observation" => Some(MemoryKind::Observation),
        _ => None,
    }
}

pub fn is_long_term(tier: MemoryTier) -> bool {
    matches!(tier, MemoryTier::Semantic | MemoryTier::Procedural)
}

pub fn ids_json(ids: &[MemoryId]) -> String {
    serde_json::to_string(ids).unwrap_or_else(|_| "[]".to_string())
}

pub fn tags_json(tags: &[String]) -> String {
    serde_json::to_string(tags).unwrap_or_else(|_| "[]".to_string())
}

fn conversion(index: usize, detail: String) -> rusqlite::Error {
    rusqlite::Error::FromSqlConversionFailure(
        index,
        Type::Text,
        Box::new(HarnessError::Storage { detail }),
    )
}

fn read_row(row: &Row<'_>) -> rusqlite::Result<StoredRow> {
    let tier_text: String = row.get(1)?;
    let tier =
        parse_tier(&tier_text).ok_or_else(|| conversion(1, format!("unknown tier {tier_text}")))?;
    let kind_text: String = row.get(2)?;
    let kind =
        parse_kind(&kind_text).ok_or_else(|| conversion(2, format!("unknown kind {kind_text}")))?;
    let tags_text: String = row.get(4)?;
    let tags: Vec<String> =
        serde_json::from_str(&tags_text).map_err(|error| conversion(4, error.to_string()))?;
    let conflicts_text: String = row.get(18)?;
    let conflicts: Vec<MemoryId> =
        serde_json::from_str(&conflicts_text).map_err(|error| conversion(18, error.to_string()))?;
    let confidence: f64 = row.get(5)?;
    let uses: i64 = row.get(9)?;
    Ok(StoredRow {
        record: MemoryRecord {
            id: MemoryId::new(row.get::<_, String>(0)?),
            tier,
            kind,
            text: row.get(3)?,
            tags,
            confidence: confidence as f32,
            verified: row.get::<_, i64>(6)? != 0,
            created_ms: to_u64(row.get(7)?),
            last_used_ms: to_u64(row.get(8)?),
            uses: u32::try_from(uses.max(0)).unwrap_or(u32::MAX),
            session: row.get::<_, Option<String>>(10)?.map(SessionId::new),
            source_run: row.get::<_, Option<String>>(11)?.map(RunId::new),
            supersedes: row.get::<_, Option<String>>(12)?.map(MemoryId::new),
        },
        pending_supersedes: row.get::<_, Option<String>>(13)?.map(MemoryId::new),
        superseded_by: row.get::<_, Option<String>>(14)?.map(MemoryId::new),
        quarantined: row.get::<_, i64>(15)? != 0,
        quarantine_reason: row.get(16)?,
        quarantine_reported: row.get::<_, i64>(17)? != 0,
        conflicts,
        token_key: row.get(19)?,
    })
}

pub fn query_rows<P: Params>(
    conn: &Connection,
    clause: &str,
    params: P,
) -> HarnessResult<Vec<StoredRow>> {
    let sql = format!("SELECT {COLUMNS} FROM memory_records {clause}");
    let mut statement = conn.prepare(&sql).map_err(storage_error)?;
    let rows = statement
        .query_map(params, read_row)
        .map_err(storage_error)?;
    rows.collect::<Result<Vec<_>, _>>().map_err(storage_error)
}

pub fn scan_rows<P: Params>(
    conn: &Connection,
    clause: &str,
    params: P,
    mut visit: impl FnMut(StoredRow),
) -> HarnessResult<()> {
    let sql = format!("SELECT {COLUMNS} FROM memory_records {clause}");
    let mut statement = conn.prepare(&sql).map_err(storage_error)?;
    let rows = statement
        .query_map(params, read_row)
        .map_err(storage_error)?;
    for row in rows {
        visit(row.map_err(storage_error)?);
    }
    Ok(())
}

pub fn row_by_id(conn: &Connection, id: &MemoryId) -> HarnessResult<Option<StoredRow>> {
    Ok(query_rows(conn, "WHERE id = ?1", params![id.as_str()])?
        .into_iter()
        .next())
}

pub fn insert_row(conn: &Connection, row: &StoredRow, norm_text: &str) -> HarnessResult<()> {
    let record = &row.record;
    conn.execute(
        "INSERT INTO memory_records (id, tier, kind, text, norm_text, token_key, tags, confidence, \
         verified, created_ms, last_used_ms, uses, session, source_run, supersedes, \
         pending_supersedes, superseded_by, quarantined, quarantine_reason, quarantine_reported, \
         conflicts) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, \
         ?16, ?17, ?18, ?19, ?20, ?21)",
        params![
            record.id.as_str(),
            tier_str(record.tier),
            kind_str(record.kind),
            record.text,
            norm_text,
            row.token_key,
            tags_json(&record.tags),
            f64::from(record.confidence),
            i64::from(record.verified),
            to_i64(record.created_ms),
            to_i64(record.last_used_ms),
            i64::from(record.uses),
            record.session.as_ref().map(SessionId::as_str),
            record.source_run.as_ref().map(RunId::as_str),
            record.supersedes.as_ref().map(MemoryId::as_str),
            row.pending_supersedes.as_ref().map(MemoryId::as_str),
            row.superseded_by.as_ref().map(MemoryId::as_str),
            i64::from(row.quarantined),
            row.quarantine_reason,
            i64::from(row.quarantine_reported),
            ids_json(&row.conflicts),
        ],
    )
    .map_err(storage_error)?;
    Ok(())
}

pub fn delete_row(conn: &Connection, id: &MemoryId) -> HarnessResult<usize> {
    conn.execute(
        "DELETE FROM memory_reviews WHERE memory_id = ?1 AND status = 'pending'",
        params![id.as_str()],
    )
    .map_err(storage_error)?;
    conn.execute(
        "DELETE FROM memory_records WHERE id = ?1",
        params![id.as_str()],
    )
    .map_err(storage_error)
}

pub fn redirect_references(conn: &Connection, from: &MemoryId, to: &MemoryId) -> HarnessResult<()> {
    conn.execute(
        "UPDATE memory_records SET supersedes = ?2 WHERE supersedes = ?1",
        params![from.as_str(), to.as_str()],
    )
    .map_err(storage_error)?;
    conn.execute(
        "UPDATE memory_records SET pending_supersedes = ?2 WHERE pending_supersedes = ?1",
        params![from.as_str(), to.as_str()],
    )
    .map_err(storage_error)?;
    conn.execute(
        "UPDATE memory_reviews SET target = ?2 WHERE target = ?1 AND status = 'pending'",
        params![from.as_str(), to.as_str()],
    )
    .map_err(storage_error)?;
    for row in query_rows(conn, "WHERE quarantined = 1", [])? {
        if !row.conflicts.contains(from) {
            continue;
        }
        let mut conflicts: Vec<MemoryId> = Vec::new();
        for id in row.conflicts {
            let next = if &id == from { to.clone() } else { id };
            if !conflicts.contains(&next) && next != row.record.id {
                conflicts.push(next);
            }
        }
        conn.execute(
            "UPDATE memory_records SET conflicts = ?2 WHERE id = ?1",
            params![row.record.id.as_str(), ids_json(&conflicts)],
        )
        .map_err(storage_error)?;
    }
    Ok(())
}

use lattice_harness_api::ids::MemoryId;
use lattice_harness_api::memory::{ConsolidationAction, MemoryTier};
use lattice_harness_api::{HarnessError, HarnessResult};
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};

use crate::memory::schema::{row_by_id, storage_error, to_i64, to_u64, StoredRow};
use crate::memory::store::SqliteMemoryStore;
use crate::memory::text::{normalize, token_key};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReviewStatus {
    Pending,
    Approved,
    Rejected,
}

impl ReviewStatus {
    fn as_str(self) -> &'static str {
        match self {
            ReviewStatus::Pending => "pending",
            ReviewStatus::Approved => "approved",
            ReviewStatus::Rejected => "rejected",
        }
    }

    fn parse(text: &str) -> Self {
        match text {
            "approved" => ReviewStatus::Approved,
            "rejected" => ReviewStatus::Rejected,
            _ => ReviewStatus::Pending,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MemoryReview {
    pub memory_id: MemoryId,
    pub tier: MemoryTier,
    pub text: String,
    pub supersedes: Option<MemoryId>,
    pub superseded_text: Option<String>,
    pub reason: String,
    pub status: ReviewStatus,
    pub staged_ms: u64,
    pub decided_ms: Option<u64>,
}

/// Names a text by its words, so that the order of the words and their case do not matter.
pub(crate) fn text_key(text: &str) -> String {
    let words = token_key(text);
    if words.is_empty() {
        format!("text:{}", normalize(text))
    } else {
        format!("text:{words}")
    }
}

/// Brings a database of an earlier version up to date.
pub(crate) fn upgrade(conn: &Connection) -> HarnessResult<()> {
    let named: bool = conn
        .query_row(
            "SELECT COUNT(*) FROM pragma_table_info('memory_reviews') WHERE name = 'origin'",
            [],
            |row| row.get::<_, i64>(0).map(|count| count > 0),
        )
        .map_err(storage_error)?;
    if named {
        return Ok(());
    }
    let rejected: Vec<(String, i64)> = conn
        .prepare(
            "SELECT m.text, COALESCE(r.decided_ms, r.staged_ms) FROM memory_reviews r
             JOIN memory_records m ON m.id = r.memory_id WHERE r.status = 'rejected'",
        )
        .and_then(|mut statement| {
            statement
                .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
                .collect()
        })
        .map_err(storage_error)?;
    for (text, decided_ms) in rejected {
        remember_rejection(conn, &text_key(&text), decided_ms)?;
    }
    conn.execute("ALTER TABLE memory_reviews ADD COLUMN origin TEXT", [])
        .map_err(storage_error)?;
    Ok(())
}

fn remember_rejection(conn: &Connection, key: &str, decided_ms: i64) -> HarnessResult<()> {
    conn.execute(
        "INSERT OR IGNORE INTO memory_rejections(key, decided_ms) VALUES (?1, ?2)",
        params![key, decided_ms],
    )
    .map_err(storage_error)?;
    Ok(())
}

/// Whether a person rejected any of these before.
pub(crate) fn was_rejected(conn: &Connection, keys: &[String]) -> HarnessResult<bool> {
    let mut statement = conn
        .prepare_cached("SELECT 1 FROM memory_rejections WHERE key = ?1")
        .map_err(storage_error)?;
    for key in keys {
        if statement.exists(params![key]).map_err(storage_error)? {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Whether something of this origin was staged before, or the same words are a memory already.
pub(crate) fn knows(conn: &Connection, origin: &str, words: &str) -> HarnessResult<bool> {
    conn.query_row(
        "SELECT EXISTS (SELECT 1 FROM memory_reviews WHERE origin = ?1)
             OR EXISTS (SELECT 1 FROM memory_records WHERE token_key = ?2 AND verified = 1
                        AND superseded_by IS NULL AND tier IN ('semantic', 'procedural'))",
        params![origin, words],
        |row| row.get(0),
    )
    .map_err(storage_error)
}

pub(crate) fn name_origin(conn: &Connection, id: &MemoryId, origin: &str) -> HarnessResult<()> {
    conn.execute(
        "UPDATE memory_reviews SET origin = COALESCE(origin, ?2) WHERE memory_id = ?1",
        params![id.as_str(), origin],
    )
    .map_err(storage_error)?;
    Ok(())
}

/// Puts a memory into the reviews, unless its text was rejected before.
pub fn stage(
    conn: &Connection,
    row: &StoredRow,
    target: Option<&MemoryId>,
    reason: &str,
    now_ms: u64,
    actions: &mut Vec<ConsolidationAction>,
) -> HarnessResult<()> {
    if was_rejected(conn, &[text_key(&row.record.text)])? {
        return Ok(());
    }
    let inserted = conn
        .execute(
            "INSERT OR IGNORE INTO memory_reviews(memory_id, target, reason, status, staged_ms)
             VALUES (?1, ?2, ?3, 'pending', ?4)",
            params![
                row.record.id.as_str(),
                target.map(MemoryId::as_str),
                reason,
                to_i64(now_ms)
            ],
        )
        .map_err(storage_error)?;
    if inserted == 0 {
        conn.execute(
            "UPDATE memory_reviews SET target = ?2 WHERE memory_id = ?1 AND status = 'pending'",
            params![row.record.id.as_str(), target.map(MemoryId::as_str)],
        )
        .map_err(storage_error)?;
        return Ok(());
    }
    actions.push(ConsolidationAction::Review {
        id: row.record.id.clone(),
        to: row.record.tier,
        supersedes: target.cloned(),
        reason: reason.to_string(),
    });
    Ok(())
}

pub fn clear_target(conn: &Connection, id: &MemoryId) -> HarnessResult<()> {
    conn.execute(
        "UPDATE memory_reviews SET target = NULL WHERE target = ?1 AND status = 'pending'",
        params![id.as_str()],
    )
    .map_err(storage_error)?;
    Ok(())
}

type ReviewRow = (String, Option<String>, String, String, i64, Option<i64>);

fn read(row: &rusqlite::Row<'_>) -> rusqlite::Result<ReviewRow> {
    Ok((
        row.get(0)?,
        row.get(1)?,
        row.get(2)?,
        row.get(3)?,
        row.get(4)?,
        row.get(5)?,
    ))
}

fn hydrate(conn: &Connection, raw: ReviewRow) -> HarnessResult<Option<MemoryReview>> {
    let (memory_id, target, reason, status, staged_ms, decided_ms) = raw;
    let memory_id = MemoryId::new(memory_id);
    let Some(row) = row_by_id(conn, &memory_id)? else {
        return Ok(None);
    };
    let supersedes = target.map(MemoryId::new);
    let superseded_text = match &supersedes {
        Some(id) => row_by_id(conn, id)?.map(|old| old.record.text),
        None => None,
    };
    Ok(Some(MemoryReview {
        memory_id,
        tier: row.record.tier,
        text: row.record.text,
        supersedes,
        superseded_text,
        reason,
        status: ReviewStatus::parse(&status),
        staged_ms: to_u64(staged_ms),
        decided_ms: decided_ms.map(to_u64),
    }))
}

const SELECT: &str =
    "SELECT memory_id, target, reason, status, staged_ms, decided_ms FROM memory_reviews";

fn load(conn: &Connection, id: &MemoryId) -> HarnessResult<Option<MemoryReview>> {
    let raw = conn
        .query_row(
            &format!("{SELECT} WHERE memory_id = ?1"),
            params![id.as_str()],
            read,
        )
        .optional()
        .map_err(storage_error)?;
    match raw {
        Some(raw) => hydrate(conn, raw),
        None => Ok(None),
    }
}

fn not_pending(id: &MemoryId) -> HarnessError {
    HarnessError::not_found(format!("pending memory review {id}"))
}

fn decide(
    conn: &Connection,
    id: &MemoryId,
    status: ReviewStatus,
    now_ms: u64,
) -> HarnessResult<()> {
    conn.execute(
        "UPDATE memory_reviews SET status = ?2, decided_ms = ?3 WHERE memory_id = ?1",
        params![id.as_str(), status.as_str(), to_i64(now_ms)],
    )
    .map_err(storage_error)?;
    Ok(())
}

impl SqliteMemoryStore {
    pub fn pending_reviews(&self) -> HarnessResult<Vec<MemoryReview>> {
        let conn = self.conn();
        let raws = {
            let mut statement = conn
                .prepare(&format!(
                    "{SELECT} WHERE status = 'pending' ORDER BY staged_ms, memory_id"
                ))
                .map_err(storage_error)?;
            let rows = statement
                .query_map([], read)
                .map_err(storage_error)?
                .collect::<Result<Vec<_>, _>>()
                .map_err(storage_error)?;
            rows
        };
        let mut out = Vec::new();
        for raw in raws {
            if let Some(review) = hydrate(&conn, raw)? {
                out.push(review);
            }
        }
        Ok(out)
    }

    pub fn review(&self, id: &MemoryId) -> HarnessResult<Option<MemoryReview>> {
        load(&self.conn(), id)
    }

    pub fn approve_review(&self, id: &MemoryId) -> HarnessResult<Vec<ConsolidationAction>> {
        let now = (self.clock())();
        let mut guard = self.conn();
        let tx = guard.transaction().map_err(storage_error)?;
        let review = load(&tx, id)?
            .filter(|review| review.status == ReviewStatus::Pending)
            .ok_or_else(|| not_pending(id))?;
        let row = row_by_id(&tx, id)?
            .filter(StoredRow::is_live)
            .ok_or_else(|| not_pending(id))?;
        let target = match &review.supersedes {
            Some(old) => row_by_id(&tx, old)?.filter(|old| old.is_live() && old.record.id != *id),
            None => None,
        };
        let mut actions = vec![ConsolidationAction::Promote {
            id: id.clone(),
            to: row.record.tier,
        }];
        match target {
            Some(old) => {
                crate::memory::consolidate::supersede(&tx, &old.record.id, id)?;
                actions.push(ConsolidationAction::Supersede {
                    old: old.record.id,
                    new_text: row.record.text,
                });
            }
            None => {
                tx.execute(
                    "UPDATE memory_records SET verified = 1, pending_supersedes = NULL, \
                     quarantined = 0, conflicts = '[]' WHERE id = ?1",
                    params![id.as_str()],
                )
                .map_err(storage_error)?;
            }
        }
        decide(&tx, id, ReviewStatus::Approved, now)?;
        tx.commit().map_err(storage_error)?;
        Ok(actions)
    }

    /// Rejects a review for good. The same words, or another wording from the same origin, are
    /// never staged again, also after the memory itself was deleted.
    pub fn reject_review(&self, id: &MemoryId) -> HarnessResult<()> {
        let now = (self.clock())();
        let mut guard = self.conn();
        let tx = guard.transaction().map_err(storage_error)?;
        let review = load(&tx, id)?
            .filter(|review| review.status == ReviewStatus::Pending)
            .ok_or_else(|| not_pending(id))?;
        let origin: Option<String> = tx
            .query_row(
                "SELECT origin FROM memory_reviews WHERE memory_id = ?1",
                params![id.as_str()],
                |row| row.get(0),
            )
            .map_err(storage_error)?;
        for key in [Some(text_key(&review.text)), origin].into_iter().flatten() {
            remember_rejection(&tx, &key, to_i64(now))?;
        }
        decide(&tx, id, ReviewStatus::Rejected, now)?;
        tx.commit().map_err(storage_error)
    }
}

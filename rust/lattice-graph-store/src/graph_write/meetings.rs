//! Meetings that were written down, kept per person and workspace until the owner removes them.

use lattice_base::store::CoreError;
use rusqlite::{params, OptionalExtension, Row, Transaction};

use super::spatial::Partition;
use super::GraphWriter;

const MAX_MEETINGS: i64 = 2_000;
const MAX_SEGMENTS: i64 = 20_000;
const MAX_TITLE_CHARS: usize = 200;
const MAX_TEXT_CHARS: usize = 8_000;

const COLUMNS: &str = "m.id, m.title, m.started_at, m.ended, m.source_node, m.updated_at, \
     (SELECT COUNT(*) FROM meeting_segments s WHERE s.owner = m.owner \
      AND s.workspace = m.workspace AND s.meeting = m.id)";

/// One meeting without its words.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MeetingRecord {
    pub id: String,
    pub title: String,
    /// The local date and time of the beginning.
    pub started_at: String,
    pub ended: bool,
    /// The transcript in the graph, once the owner put it there.
    pub source_node: Option<String>,
    pub updated_at: String,
    pub segments: i64,
}

/// One span of speech.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MeetingSegment {
    /// Names the sound and the model that heard it.
    pub key: String,
    pub source: String,
    pub start_ms: u64,
    pub end_ms: u64,
    pub text: String,
}

pub(crate) fn ensure_meeting_schema(txn: &Transaction<'_>) -> Result<(), CoreError> {
    txn.execute_batch(
        "CREATE TABLE IF NOT EXISTS meeting_records(
         owner TEXT NOT NULL, workspace TEXT NOT NULL, id TEXT NOT NULL, title TEXT NOT NULL,
         started_at TEXT NOT NULL, ended INTEGER NOT NULL DEFAULT 0, source_node TEXT,
         updated_at TEXT NOT NULL, PRIMARY KEY(owner, workspace, id));
         CREATE TABLE IF NOT EXISTS meeting_segments(
         owner TEXT NOT NULL, workspace TEXT NOT NULL, meeting TEXT NOT NULL,
         source TEXT NOT NULL, start_ms INTEGER NOT NULL, end_ms INTEGER NOT NULL,
         key TEXT NOT NULL, text TEXT NOT NULL,
         PRIMARY KEY(owner, workspace, meeting, source, start_ms));",
    )?;
    Ok(())
}

fn is_meeting_id(id: &str) -> bool {
    (1..=80).contains(&id.len())
        && id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
}

fn record(row: &Row<'_>) -> rusqlite::Result<MeetingRecord> {
    Ok(MeetingRecord {
        id: row.get(0)?,
        title: row.get(1)?,
        started_at: row.get(2)?,
        ended: row.get(3)?,
        source_node: row.get(4)?,
        updated_at: row.get(5)?,
        segments: row.get(6)?,
    })
}

impl GraphWriter {
    pub fn meetings(&self, owner: &Partition) -> Result<Vec<MeetingRecord>, CoreError> {
        self.store.with_read_conn(|conn| {
            let mut statement = conn.prepare_cached(&format!(
                "SELECT {COLUMNS} FROM meeting_records m \
                 WHERE m.owner = ?1 AND m.workspace = ?2 ORDER BY m.started_at DESC, m.id"
            ))?;
            let meetings = statement.query_map(params![owner.owner, owner.workspace], record)?;
            Ok(meetings.collect::<Result<_, _>>()?)
        })
    }

    pub fn meeting(&self, owner: &Partition, id: &str) -> Result<Option<MeetingRecord>, CoreError> {
        self.store.with_read_conn(|conn| {
            Ok(conn
                .prepare_cached(&format!(
                    "SELECT {COLUMNS} FROM meeting_records m \
                     WHERE m.owner = ?1 AND m.workspace = ?2 AND m.id = ?3"
                ))?
                .query_row(params![owner.owner, owner.workspace, id], record)
                .optional()?)
        })
    }

    /// What was said, in the order of time.
    pub fn meeting_segments(
        &self,
        owner: &Partition,
        id: &str,
    ) -> Result<Vec<MeetingSegment>, CoreError> {
        self.store.with_read_conn(|conn| {
            let mut statement = conn.prepare_cached(
                "SELECT key, source, start_ms, end_ms, text FROM meeting_segments \
                 WHERE owner = ?1 AND workspace = ?2 AND meeting = ?3 ORDER BY start_ms, source",
            )?;
            let segments =
                statement.query_map(params![owner.owner, owner.workspace, id], |row| {
                    Ok(MeetingSegment {
                        key: row.get(0)?,
                        source: row.get(1)?,
                        start_ms: row.get::<_, i64>(2)?.unsigned_abs(),
                        end_ms: row.get::<_, i64>(3)?.unsigned_abs(),
                        text: row.get(4)?,
                    })
                })?;
            Ok(segments.collect::<Result<_, _>>()?)
        })
    }

    /// Begins a meeting, or takes up an earlier one of the same id. Its title and beginning stay.
    pub fn begin_meeting(
        &self,
        owner: &Partition,
        id: &str,
        title: &str,
        started_at: &str,
    ) -> Result<(), CoreError> {
        let title = title.trim();
        if !is_meeting_id(id)
            || title.is_empty()
            || title.chars().count() > MAX_TITLE_CHARS
            || started_at.len() > 40
        {
            return Err(CoreError::InvalidRequest("invalid meeting".into()));
        }
        let now = self.clock.now_iso();
        self.write_txn(|txn| {
            let others: i64 = txn.query_row(
                "SELECT COUNT(*) FROM meeting_records \
                 WHERE owner = ?1 AND workspace = ?2 AND id <> ?3",
                params![owner.owner, owner.workspace, id],
                |row| row.get(0),
            )?;
            if others >= MAX_MEETINGS {
                return Err(CoreError::InvalidRequest("too many meetings".into()));
            }
            txn.execute(
                "INSERT INTO meeting_records(owner, workspace, id, title, started_at, updated_at) \
                 VALUES(?1, ?2, ?3, ?4, ?5, ?6) \
                 ON CONFLICT(owner, workspace, id) DO UPDATE SET ended = 0, \
                 updated_at = excluded.updated_at",
                params![owner.owner, owner.workspace, id, title, started_at, now],
            )?;
            Ok(())
        })
    }

    /// Keeps one span. A span at the same time from the same source takes its place.
    pub fn save_meeting_segment(
        &self,
        owner: &Partition,
        id: &str,
        segment: &MeetingSegment,
    ) -> Result<(), CoreError> {
        let invalid = || CoreError::InvalidRequest("invalid meeting segment".into());
        if segment.end_ms < segment.start_ms || segment.text.chars().count() > MAX_TEXT_CHARS {
            return Err(invalid());
        }
        let start_ms = i64::try_from(segment.start_ms).map_err(|_| invalid())?;
        let end_ms = i64::try_from(segment.end_ms).map_err(|_| invalid())?;
        let now = self.clock.now_iso();
        self.write_txn(|txn| {
            let owned = txn.execute(
                "UPDATE meeting_records SET updated_at = ?4 \
                 WHERE owner = ?1 AND workspace = ?2 AND id = ?3",
                params![owner.owner, owner.workspace, id, now],
            )?;
            if owned == 0 {
                return Err(CoreError::InvalidRequest("there is no such meeting".into()));
            }
            let held: i64 = txn.query_row(
                "SELECT COUNT(*) FROM meeting_segments \
                 WHERE owner = ?1 AND workspace = ?2 AND meeting = ?3",
                params![owner.owner, owner.workspace, id],
                |row| row.get(0),
            )?;
            if held >= MAX_SEGMENTS {
                return Err(CoreError::InvalidRequest("the meeting is too long".into()));
            }
            txn.execute(
                "INSERT OR REPLACE INTO meeting_segments(owner, workspace, meeting, source, \
                 start_ms, end_ms, key, text) VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                params![
                    owner.owner,
                    owner.workspace,
                    id,
                    segment.source,
                    start_ms,
                    end_ms,
                    segment.key,
                    segment.text
                ],
            )?;
            Ok(())
        })
    }

    /// Marks a meeting as ended, and names its transcript in the graph when there is one.
    pub fn close_meeting(
        &self,
        owner: &Partition,
        id: &str,
        source_node: Option<&str>,
    ) -> Result<bool, CoreError> {
        let now = self.clock.now_iso();
        self.write_txn(|txn| {
            Ok(txn.execute(
                "UPDATE meeting_records SET ended = 1, updated_at = ?4, \
                 source_node = COALESCE(?5, source_node) \
                 WHERE owner = ?1 AND workspace = ?2 AND id = ?3",
                params![owner.owner, owner.workspace, id, now, source_node],
            )? == 1)
        })
    }

    /// Removes a meeting and its words. What was put into the graph stays there.
    pub fn delete_meeting(&self, owner: &Partition, id: &str) -> Result<bool, CoreError> {
        self.write_txn(|txn| {
            let key = params![owner.owner, owner.workspace, id];
            txn.execute(
                "DELETE FROM meeting_segments WHERE owner = ?1 AND workspace = ?2 AND meeting = ?3",
                key,
            )?;
            Ok(txn.execute(
                "DELETE FROM meeting_records WHERE owner = ?1 AND workspace = ?2 AND id = ?3",
                key,
            )? == 1)
        })
    }
}

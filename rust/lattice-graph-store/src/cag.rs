//! `cag.sqlite`: answers that may be given again, and the withdrawals that ended some of them.
//!
//! Every answer depends on `(workspace, commit)`. The store keeps the newest withdrawal of each
//! workspace, so whether an answer still holds is one comparison, however many are kept. The file
//! holds only derived data: it is never backed up and is started anew when it cannot be read.

use std::path::Path;
use std::sync::Mutex;

use lattice_base::runtime::{epoch, hex_lower, lock};
use lattice_base::store::{open_with_role, Access, CoreError, SqliteRole, SqliteTuneOptions};
use lattice_store_api::answers::AnswerFence;
use lattice_store_api::epoch::{GraphEpoch, GLOBAL_SCOPE};
use rusqlite::{params, Connection, OptionalExtension, Transaction, TransactionBehavior};

use crate::withdrawals::{withdrawn_since, Withdrawn};

/// How long an answer may be given again.
pub const ANSWER_TTL_MS: i64 = 7 * 24 * 60 * 60 * 1_000;
/// The most answers kept at once. The least recently used ones go first.
pub const ANSWER_CAPACITY: i64 = 512;
/// The longest answer worth keeping, in bytes.
pub const ANSWER_MAX_BYTES: usize = 32 * 1024;

/// The scope of a reader who named no workspace, and so depends on all of them.
const ANY_WORKSPACE: &str = "";

const SCHEMA: &str = "
    CREATE TABLE IF NOT EXISTS cag_followed(
      one INTEGER PRIMARY KEY CHECK (one = 1), lineage TEXT NOT NULL, seq INTEGER NOT NULL);
    CREATE TABLE IF NOT EXISTS cag_scopes(
      scope TEXT PRIMARY KEY, withdrawn_seq INTEGER NOT NULL) WITHOUT ROWID;
    CREATE TABLE IF NOT EXISTS cag_answers(
      id INTEGER PRIMARY KEY, bucket TEXT NOT NULL, workspace TEXT NOT NULL,
      reader TEXT NOT NULL, min_seq INTEGER NOT NULL, question TEXT NOT NULL,
      answer TEXT NOT NULL, model_id TEXT NOT NULL, vector BLOB NOT NULL,
      kept_at_ms INTEGER NOT NULL, used_at_ms INTEGER NOT NULL);
    CREATE INDEX IF NOT EXISTS idx_cag_answers_bucket ON cag_answers(bucket);
    CREATE INDEX IF NOT EXISTS idx_cag_answers_used ON cag_answers(used_at_ms);
";

const HOLDS: &str = "min_seq >= COALESCE((SELECT MAX(withdrawn_seq) FROM cag_scopes \
     WHERE scope = cag_answers.workspace OR scope = '*'), 0)";

/// One kept answer.
#[derive(Debug, Clone, PartialEq)]
pub struct KeptAnswer {
    pub id: i64,
    pub question: String,
    pub answer: String,
    pub model_id: String,
    pub vector: Vec<f32>,
    pub kept_at_ms: i64,
}

/// An answer to keep, with the scope it depends on.
#[derive(Debug, Clone, Copy)]
pub struct NewAnswer<'a> {
    /// Digest of everything that decides the answer besides the wording of the question.
    pub bucket: &'a str,
    pub workspace: Option<&'a str>,
    /// The person the answer is for.
    pub reader: Option<&'a str>,
    pub question: &'a str,
    pub answer: &'a str,
    pub model_id: &'a str,
    pub vector: &'a [f32],
}

struct Inner {
    conn: Connection,
    policy: u64,
}

/// The answer store of one process.
pub struct CagStore {
    inner: Mutex<Inner>,
}

impl std::fmt::Debug for CagStore {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.debug_struct("CagStore").finish_non_exhaustive()
    }
}

fn open_file(path: &Path) -> Result<Connection, CoreError> {
    let conn = open_with_role(
        path,
        Access::Write,
        SqliteTuneOptions::for_role(SqliteRole::DerivedIndex),
    )?;
    conn.execute_batch("PRAGMA secure_delete=ON;")?;
    conn.execute_batch(SCHEMA)?;
    Ok(conn)
}

fn drop_file(path: &Path) {
    for suffix in ["", "-wal", "-shm"] {
        let mut name = path.as_os_str().to_owned();
        name.push(suffix);
        let _ = std::fs::remove_file(name);
    }
}

fn normal_reader(reader: &str) -> String {
    reader.trim().to_lowercase()
}

/// Takes deleted text out of the log as well. The database itself overwrites it on deletion.
fn erase(conn: &Connection, gone: usize) -> Result<(), CoreError> {
    if gone > 0 {
        conn.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(()))?;
    }
    Ok(())
}

fn signed(seq: u64) -> i64 {
    i64::try_from(seq).unwrap_or(i64::MAX)
}

fn followed(conn: &Connection) -> Result<Option<GraphEpoch>, CoreError> {
    let row: Option<(String, i64)> = conn
        .query_row("SELECT lineage, seq FROM cag_followed", [], |row| {
            Ok((row.get(0)?, row.get(1)?))
        })
        .optional()?;
    Ok(row.and_then(|(lineage, seq)| {
        Some(GraphEpoch {
            lineage: crate::graph_write::outbox::decode_lineage(&lineage)?,
            seq: u64::try_from(seq).ok()?,
        })
    }))
}

fn drop_everything(txn: &Transaction<'_>) -> Result<(), CoreError> {
    txn.execute_batch("DELETE FROM cag_answers; DELETE FROM cag_scopes;")?;
    Ok(())
}

impl CagStore {
    /// Opens the store, starting an empty one when the file is damaged.
    pub fn open(path: &Path) -> Result<Self, CoreError> {
        let conn = match open_file(path) {
            Ok(conn) => conn,
            Err(_) => {
                drop_file(path);
                open_file(path)?
            }
        };
        Ok(Self {
            inner: Mutex::new(Inner {
                conn,
                policy: epoch::policy(),
            }),
        })
    }

    /// Follows the commit log of `graph` and marks what its withdrawals ended.
    ///
    /// Returns the state that answers read from `graph` afterwards depend on, or `None` for a
    /// graph without a commit log.
    pub fn follow(&self, graph: &Connection) -> Result<Option<AnswerFence>, CoreError> {
        let mut inner = lock(&self.inner);
        let policy = epoch::policy();
        let from = followed(&inner.conn)?;
        let Some((now, withdrawn)) = withdrawn_since(graph, from)? else {
            return Ok(None);
        };
        if policy != inner.policy || from != Some(now) {
            let changed = policy != inner.policy;
            let txn = inner
                .conn
                .transaction_with_behavior(TransactionBehavior::Immediate)?;
            match withdrawn {
                Withdrawn::Scopes(scopes) if !changed => {
                    let mut mark = txn.prepare_cached(
                        "INSERT INTO cag_scopes(scope, withdrawn_seq) VALUES (?1, ?2) \
                         ON CONFLICT(scope) DO UPDATE SET \
                         withdrawn_seq = MAX(withdrawn_seq, excluded.withdrawn_seq)",
                    )?;
                    for (scope, seq) in &scopes {
                        mark.execute(params![scope, signed(*seq)])?;
                        mark.execute(params![ANY_WORKSPACE, signed(*seq)])?;
                    }
                }
                _ => drop_everything(&txn)?,
            }
            txn.execute(
                "INSERT INTO cag_followed(one, lineage, seq) VALUES (1, ?1, ?2) \
                 ON CONFLICT(one) DO UPDATE SET lineage = excluded.lineage, seq = excluded.seq",
                params![hex_lower(&now.lineage), signed(now.seq)],
            )?;
            txn.commit()?;
            inner.policy = policy;
        }
        Ok(Some(AnswerFence {
            lineage: now.lineage,
            seq: now.seq,
            policy,
        }))
    }

    /// The answers in `bucket` that nothing has ended yet, newest first.
    pub fn answers(
        &self,
        fence: &AnswerFence,
        bucket: &str,
        now_ms: i64,
    ) -> Result<Vec<KeptAnswer>, CoreError> {
        let inner = lock(&self.inner);
        if !Self::is_followed(&inner, fence)? {
            return Ok(Vec::new());
        }
        let mut statement = inner.conn.prepare_cached(&format!(
            "SELECT id, question, answer, model_id, vector, kept_at_ms FROM cag_answers \
             WHERE bucket = ?1 AND kept_at_ms > ?2 AND kept_at_ms <= ?3 AND {HOLDS} \
             ORDER BY kept_at_ms DESC, id DESC"
        ))?;
        let rows = statement.query_map(params![bucket, now_ms - ANSWER_TTL_MS, now_ms], |row| {
            Ok(KeptAnswer {
                id: row.get(0)?,
                question: row.get(1)?,
                answer: row.get(2)?,
                model_id: row.get(3)?,
                vector: row
                    .get::<_, Vec<u8>>(4)?
                    .as_chunks()
                    .0
                    .iter()
                    .map(|raw| f32::from_le_bytes(*raw))
                    .collect(),
                kept_at_ms: row.get(5)?,
            })
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Records that an answer was given again, which keeps it longer when space runs out.
    pub fn used(&self, id: i64, now_ms: i64) -> Result<(), CoreError> {
        lock(&self.inner).conn.execute(
            "UPDATE cag_answers SET used_at_ms = ?2 WHERE id = ?1",
            [id, now_ms],
        )?;
        Ok(())
    }

    /// Keeps an answer that was read under `fence`. Returns `false` when it no longer holds.
    pub fn keep(
        &self,
        fence: &AnswerFence,
        answer: &NewAnswer<'_>,
        now_ms: i64,
    ) -> Result<bool, CoreError> {
        if answer.answer.len() > ANSWER_MAX_BYTES {
            return Ok(false);
        }
        let mut inner = lock(&self.inner);
        let workspace = answer.workspace.unwrap_or(ANY_WORKSPACE);
        let withdrawn: Option<i64> = inner.conn.query_row(
            "SELECT MAX(withdrawn_seq) FROM cag_scopes WHERE scope = ?1 OR scope = '*'",
            [workspace],
            |row| row.get(0),
        )?;
        if withdrawn.is_some_and(|at| at > signed(fence.seq)) || !Self::is_followed(&inner, fence)?
        {
            return Ok(false);
        }
        let vector: Vec<u8> = answer
            .vector
            .iter()
            .flat_map(|value| value.to_le_bytes())
            .collect();
        let txn = inner
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        txn.execute(
            "DELETE FROM cag_answers WHERE bucket = ?1 AND question = ?2",
            [answer.bucket, answer.question],
        )?;
        txn.execute(
            "INSERT INTO cag_answers(bucket, workspace, reader, min_seq, question, answer, \
             model_id, vector, kept_at_ms, used_at_ms) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?9)",
            params![
                answer.bucket,
                workspace,
                answer.reader.map(normal_reader).unwrap_or_default(),
                signed(fence.seq),
                answer.question,
                answer.answer,
                answer.model_id,
                vector,
                now_ms,
            ],
        )?;
        txn.execute(
            "DELETE FROM cag_answers WHERE id IN (SELECT id FROM cag_answers \
             ORDER BY used_at_ms DESC, id DESC LIMIT -1 OFFSET ?1)",
            [ANSWER_CAPACITY],
        )?;
        txn.commit()?;
        Ok(true)
    }

    /// Whether the store still follows the graph and the access rules that `fence` names.
    fn is_followed(inner: &Inner, fence: &AnswerFence) -> Result<bool, CoreError> {
        Ok(fence.policy == inner.policy
            && fence.policy == epoch::policy()
            && followed(&inner.conn)?.is_some_and(|at| at.lineage == fence.lineage))
    }

    /// Deletes every answer given to `reader`, or all of them when nobody is named.
    pub fn forget(&self, reader: Option<&str>) -> Result<usize, CoreError> {
        let inner = lock(&self.inner);
        let gone = inner.conn.execute(
            "DELETE FROM cag_answers WHERE ?1 IS NULL OR reader = ?1",
            [reader.map(normal_reader)],
        )?;
        erase(&inner.conn, gone)?;
        Ok(gone)
    }

    /// Deletes the answers that may not be given again. Their text does not stay on disk.
    pub fn sweep(&self, now_ms: i64) -> Result<usize, CoreError> {
        let inner = lock(&self.inner);
        let gone = inner.conn.execute(
            &format!("DELETE FROM cag_answers WHERE kept_at_ms <= ?1 OR NOT ({HOLDS})"),
            [now_ms - ANSWER_TTL_MS],
        )?;
        erase(&inner.conn, gone)?;
        Ok(gone)
    }
}

const _: () = assert!(GLOBAL_SCOPE.len() == 1 && GLOBAL_SCOPE.as_bytes()[0] == b'*');

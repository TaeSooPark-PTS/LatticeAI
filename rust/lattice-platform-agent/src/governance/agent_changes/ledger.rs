//! The rows behind the journal, in the database of the durable workflows.

use std::collections::BTreeMap;
use std::path::{Component, Path, PathBuf};

use lattice_agent::tools::journal::{RunIdentity, UndoReason, UndoReport};
use lattice_base::redact::redact_pii_and_secrets;
use lattice_base::runtime::sha256_bytes;
use rusqlite::{params, Connection, OptionalExtension};
use serde_json::{json, Value};

use super::super::learned_procedures::{now_ms, Owner};
use super::files::{self, Change, Origin};

const KEPT_RUNS: i64 = 50;
const KEPT_MS: i64 = 14 * 24 * 60 * 60 * 1000;
const SHOWN_RUNS: i64 = 30;
const REQUEST_CHARS: usize = 200;

pub(in super::super) const RUNNING: &str = "running";
pub(super) const FINISHED: &str = "finished";
pub(super) const RESTORED: &str = "restored";
pub(super) const NEEDS_REVIEW: &str = "needs_review";
pub(super) const UNDONE: &str = "undone";
pub(super) const REVIEWED: &str = "reviewed";
/// The reason of a running run whose person or workspace was deleted.
pub(in super::super) const ERASED: &str = "erased";

const TABLES: &str = "CREATE TABLE IF NOT EXISTS action_recovery_runs (
    run_id TEXT PRIMARY KEY,
    owner TEXT NOT NULL,
    workspace_id TEXT NOT NULL,
    request TEXT NOT NULL,
    root TEXT NOT NULL,
    state TEXT NOT NULL,
    reason TEXT NOT NULL DEFAULT '',
    report_json TEXT NOT NULL DEFAULT '{}',
    created_ms INTEGER NOT NULL,
    updated_ms INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_action_recovery_runs_owner
    ON action_recovery_runs(owner, workspace_id, created_ms);
CREATE TABLE IF NOT EXISTS action_recovery_steps (
    run_id TEXT NOT NULL REFERENCES action_recovery_runs(run_id) ON DELETE CASCADE,
    seq INTEGER NOT NULL,
    tool TEXT NOT NULL,
    tier TEXT NOT NULL,
    state TEXT NOT NULL,
    outside INTEGER NOT NULL,
    ui_before TEXT,
    ui_after TEXT,
    PRIMARY KEY (run_id, seq)
);
CREATE TABLE IF NOT EXISTS action_recovery_files (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    run_id TEXT NOT NULL REFERENCES action_recovery_runs(run_id) ON DELETE CASCADE,
    seq INTEGER NOT NULL,
    path TEXT NOT NULL,
    new_dir TEXT,
    before_bytes BLOB,
    after_sha256 TEXT,
    intended_bytes BLOB,
    after_bytes BLOB
);
CREATE INDEX IF NOT EXISTS idx_action_recovery_files_run ON action_recovery_files(run_id, id);";

fn text(error: impl std::fmt::Display) -> String {
    error.to_string()
}

fn path_text(path: &Path) -> Result<&str, String> {
    path.to_str()
        .ok_or_else(|| "the path is not valid text".to_string())
}

pub(super) struct RunRow {
    pub id: String,
    pub root: PathBuf,
    pub request: String,
    pub state: String,
    pub reason: String,
    pub report: UndoReport,
    pub updated_ms: i64,
}

pub(super) struct StepRow {
    pub tool: String,
    pub tier: String,
    pub outside: bool,
    pub ui: Option<Value>,
}

/// Why a person's own request to take changes back, or to bring them back, was refused.
#[derive(Debug)]
pub(super) enum Refusal {
    Missing,
    NotPossible,
    MovedOn(Vec<String>),
    Storage(String),
}

impl From<String> for Refusal {
    fn from(error: String) -> Self {
        Self::Storage(error)
    }
}

pub(in super::super) struct Ledger {
    conn: Connection,
}

impl Ledger {
    pub(in super::super) fn open(data_dir: &Path) -> Result<Self, String> {
        let path = data_dir.join(lattice_base::paths::DURABLE_WORKFLOW_DB_FILE_NAME);
        let conn = lattice_base::store::open_read_write(&path).map_err(text)?;
        // WHY: without it SQLite leaves deleted copies readable in the free pages of the file.
        conn.execute_batch("PRAGMA secure_delete=ON;")
            .map_err(text)?;
        conn.execute_batch(TABLES).map_err(text)?;
        Ok(Self { conn })
    }

    pub(super) fn start(&self, id: &str, run: &RunIdentity) -> Result<(), String> {
        let owner = Owner::new(run.user_email.as_deref(), run.workspace_id.as_deref());
        let request: String = redact_pii_and_secrets(run.request.trim())
            .chars()
            .take(REQUEST_CHARS)
            .collect();
        self.conn
            .execute(
                "INSERT INTO action_recovery_runs(run_id, owner, workspace_id, request, root,
                    state, created_ms, updated_ms) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?7)",
                params![
                    id,
                    owner.email,
                    owner.workspace,
                    request,
                    path_text(&run.root)?,
                    RUNNING,
                    now_ms()
                ],
            )
            .map(|_| ())
            .map_err(text)
    }

    pub(super) fn begin_step(
        &self,
        id: &str,
        seq: i64,
        (tool, tier, outside): (&str, &str, bool),
        ui: Option<&Value>,
    ) -> Result<(), String> {
        self.conn
            .execute(
                "INSERT INTO action_recovery_steps(run_id, seq, tool, tier, state, outside,
                    ui_before) VALUES (?1, ?2, ?3, ?4, 'started', ?5, ?6)",
                params![id, seq, tool, tier, outside, ui.map(Value::to_string)],
            )
            .map(|_| ())
            .map_err(text)
    }

    pub(super) fn end_step(
        &self,
        id: &str,
        seq: i64,
        ok: bool,
        ui: Option<&Value>,
    ) -> Result<(), String> {
        self.conn
            .execute(
                "UPDATE action_recovery_steps SET state = ?3, ui_after = ?4
                 WHERE run_id = ?1 AND seq = ?2",
                params![
                    id,
                    seq,
                    if ok { "done" } else { "failed" },
                    ui.map(Value::to_string)
                ],
            )
            .map(|_| ())
            .map_err(text)
    }

    pub(super) fn before_write(&self, id: &str, seq: i64, change: &Change) -> Result<i64, String> {
        self.conn
            .execute(
                "INSERT INTO action_recovery_files(run_id, seq, path, new_dir, before_bytes,
                    intended_bytes) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                params![
                    id,
                    seq,
                    path_text(&change.path)?,
                    change.new_dir.as_deref().map(path_text).transpose()?,
                    change.before,
                    change.intended,
                ],
            )
            .map_err(text)?;
        Ok(self.conn.last_insert_rowid())
    }

    pub(super) fn after_write(&self, row: i64, bytes: &[u8]) -> Result<(), String> {
        self.conn
            .execute(
                "UPDATE action_recovery_files SET after_sha256 = ?2, intended_bytes = NULL
                 WHERE id = ?1",
                params![row, sha256_bytes(bytes)],
            )
            .map(|_| ())
            .map_err(text)
    }

    pub(super) fn forget_write(&self, row: i64) -> Result<(), String> {
        self.conn
            .execute("DELETE FROM action_recovery_files WHERE id = ?1", [row])
            .map(|_| ())
            .map_err(text)
    }

    fn set_state(&self, id: &str, from: &str, to: &str) -> Result<bool, String> {
        self.conn
            .execute(
                "UPDATE action_recovery_runs SET state = ?3, updated_ms = ?4
                 WHERE run_id = ?1 AND state = ?2",
                params![id, from, to, now_ms()],
            )
            .map(|changed| changed == 1)
            .map_err(text)
    }

    /// Lets the changes of a run stand and drops what is too old to be taken back.
    pub(super) fn finish(&self, id: &str) -> Result<(), String> {
        let (files, outside) = (self.changes(id)?, self.outside(id)?);
        if (files.is_empty() && outside.is_empty()) || self.is_erased(id)? {
            return self.forget_run(id);
        }
        self.set_state(id, RUNNING, FINISHED)?;
        self.conn
            .execute(
                "DELETE FROM action_recovery_runs
                 WHERE state NOT IN (?1, ?2) AND (updated_ms < ?3 OR run_id NOT IN (
                    SELECT kept.run_id FROM action_recovery_runs AS kept
                    WHERE kept.owner = action_recovery_runs.owner
                      AND kept.workspace_id = action_recovery_runs.workspace_id
                    ORDER BY kept.created_ms DESC, kept.run_id LIMIT ?4))",
                params![RUNNING, NEEDS_REVIEW, now_ms() - KEPT_MS, KEPT_RUNS],
            )
            .map(|_| ())
            .map_err(text)
    }

    /// Whether the person or the workspace of a run was deleted while it was going on.
    fn is_erased(&self, id: &str) -> Result<bool, String> {
        self.conn
            .query_row(
                "SELECT reason = ?2 FROM action_recovery_runs WHERE run_id = ?1",
                [id, ERASED],
                |row| row.get(0),
            )
            .map_err(text)
    }

    fn forget_run(&self, id: &str) -> Result<(), String> {
        self.conn
            .execute("DELETE FROM action_recovery_runs WHERE run_id = ?1", [id])
            .map(|_| ())
            .map_err(text)
    }

    pub(super) fn running(&self) -> Result<Vec<String>, String> {
        let mut statement = self
            .conn
            .prepare("SELECT run_id FROM action_recovery_runs WHERE state = ?1 ORDER BY created_ms")
            .map_err(text)?;
        let rows = statement
            .query_map([RUNNING], |row| row.get(0))
            .map_err(text)?;
        rows.collect::<Result<_, _>>().map_err(text)
    }

    pub(super) fn owner(&self, id: &str) -> Result<Owner, String> {
        self.conn
            .query_row(
                "SELECT owner, workspace_id FROM action_recovery_runs WHERE run_id = ?1",
                [id],
                |row| {
                    Ok(Owner {
                        email: row.get(0)?,
                        workspace: row.get(1)?,
                    })
                },
            )
            .map_err(text)
    }

    pub(super) fn runs(&self, owner: &Owner) -> Result<Vec<RunRow>, String> {
        let mut statement = self
            .conn
            .prepare(
                "SELECT run_id, root, request, state, reason, report_json, updated_ms
                 FROM action_recovery_runs
                 WHERE owner = ?1 AND workspace_id = ?2 AND state <> ?3
                 ORDER BY state = ?4 DESC, updated_ms DESC, run_id LIMIT ?5",
            )
            .map_err(text)?;
        let rows = statement
            .query_map(
                params![
                    owner.email,
                    owner.workspace,
                    RUNNING,
                    NEEDS_REVIEW,
                    SHOWN_RUNS
                ],
                |row| {
                    Ok(RunRow {
                        id: row.get(0)?,
                        root: PathBuf::from(row.get::<_, String>(1)?),
                        request: row.get(2)?,
                        state: row.get(3)?,
                        reason: row.get(4)?,
                        report: serde_json::from_str(&row.get::<_, String>(5)?).unwrap_or_default(),
                        updated_ms: row.get(6)?,
                    })
                },
            )
            .map_err(text)?;
        rows.collect::<Result<_, _>>().map_err(text)
    }

    fn owned(&self, owner: &Owner, id: &str) -> Result<RunRow, Refusal> {
        self.runs(owner)?
            .into_iter()
            .find(|row| row.id == id)
            .ok_or(Refusal::Missing)
    }

    /// The writes of a run, grouped by file.
    pub(super) fn changes(&self, id: &str) -> Result<BTreeMap<PathBuf, Vec<Change>>, String> {
        let mut statement = self
            .conn
            .prepare(
                "SELECT id, path, new_dir, before_bytes, after_sha256, intended_bytes
                 FROM action_recovery_files WHERE run_id = ?1 ORDER BY id",
            )
            .map_err(text)?;
        let rows = statement
            .query_map([id], |row| {
                Ok(Change {
                    id: row.get(0)?,
                    path: PathBuf::from(row.get::<_, String>(1)?),
                    new_dir: row.get::<_, Option<String>>(2)?.map(PathBuf::from),
                    before: row.get(3)?,
                    after: row.get(4)?,
                    intended: row.get(5)?,
                })
            })
            .map_err(text)?;
        let mut grouped: BTreeMap<PathBuf, Vec<Change>> = BTreeMap::new();
        for row in rows {
            let change = row.map_err(text)?;
            grouped.entry(change.path.clone()).or_default().push(change);
        }
        Ok(grouped)
    }

    pub(super) fn steps(&self, id: &str) -> Result<Vec<StepRow>, String> {
        let mut statement = self
            .conn
            .prepare(
                "SELECT tool, tier, outside, coalesce(ui_before, ui_after)
                 FROM action_recovery_steps WHERE run_id = ?1 ORDER BY seq",
            )
            .map_err(text)?;
        let rows = statement
            .query_map([id], |row| {
                Ok(StepRow {
                    tool: row.get(0)?,
                    tier: row.get(1)?,
                    outside: row.get(2)?,
                    ui: row
                        .get::<_, Option<String>>(3)?
                        .and_then(|ui| serde_json::from_str(&ui).ok()),
                })
            })
            .map_err(text)?;
        rows.collect::<Result<_, _>>().map_err(text)
    }

    fn outside(&self, id: &str) -> Result<Vec<String>, String> {
        let steps = self.steps(id)?;
        Ok(steps
            .into_iter()
            .filter(|step| step.outside)
            .map(|step| step.tool)
            .collect())
    }

    /// Takes back all that can be taken back of a run that did not finish.
    pub(super) fn take_back(&self, id: &str, reason: UndoReason) -> Result<UndoReport, String> {
        let root: Option<String> = self
            .conn
            .query_row(
                "SELECT root FROM action_recovery_runs WHERE run_id = ?1 AND state = ?2",
                [id, RUNNING],
                |row| row.get(0),
            )
            .optional()
            .map_err(text)?;
        let Some(root) = root.map(PathBuf::from) else {
            return Ok(UndoReport::default());
        };
        let mut report = UndoReport {
            outside: self.outside(id)?,
            ..UndoReport::default()
        };
        for (path, changes) in self.changes(id)? {
            let held = files::held(&path);
            let (name, new_dir) = (shown(&root, &path), new_dir(&changes));
            let target = match &held {
                Ok(held) => files::origin(&changes, held.as_deref()),
                Err(_) => Origin::MovedOn,
            };
            match target {
                Origin::Reachable(bytes)
                    if held.is_ok_and(|held| held.as_deref() == bytes)
                        && (bytes.is_some() || new_dir.is_none()) =>
                {
                    report.restored.push(name);
                }
                Origin::Reachable(bytes) => match files::put(&path, bytes, new_dir) {
                    Ok(()) => report.restored.push(name),
                    Err(error) => {
                        tracing::error!("a file changed by a run was not put back: {error}");
                        report.kept.push(name);
                    }
                },
                Origin::MovedOn => report.kept.push(name),
            }
        }
        if report.is_empty() || self.is_erased(id)? {
            self.forget_run(id)?;
            return Ok(report);
        }
        let state = if report.needs_review() {
            NEEDS_REVIEW
        } else {
            RESTORED
        };
        self.conn
            .execute(
                "UPDATE action_recovery_runs
                 SET state = ?2, reason = ?3, report_json = ?4, updated_ms = ?5 WHERE run_id = ?1",
                params![
                    id,
                    state,
                    reason.as_str(),
                    json!(report).to_string(),
                    now_ms()
                ],
            )
            .map_err(text)?;
        if state == RESTORED {
            self.drop_bytes(id)?;
        }
        Ok(report)
    }

    fn drop_bytes(&self, id: &str) -> Result<(), String> {
        self.conn
            .execute(
                "UPDATE action_recovery_files
                 SET before_bytes = CASE WHEN before_bytes IS NULL THEN NULL ELSE x'' END,
                     intended_bytes = NULL, after_bytes = NULL
                 WHERE run_id = ?1",
                [id],
            )
            .map(|_| ())
            .map_err(text)
    }

    /// Takes a finished run back for its owner: every file, or none of them.
    pub(super) fn undo(&self, owner: &Owner, id: &str) -> Result<(), Refusal> {
        let run = self.owned(owner, id)?;
        let changes = self.changes(id)?;
        if run.state != FINISHED || changes.is_empty() {
            return Err(Refusal::NotPossible);
        }
        let mut plan = Vec::new();
        let mut moved = Vec::new();
        for (path, changes) in &changes {
            let held = files::held(path);
            let target = match &held {
                Ok(held) => files::origin(changes, held.as_deref()),
                Err(_) => Origin::MovedOn,
            };
            match (target, held) {
                (Origin::Reachable(bytes), Ok(held)) => plan.push((path, changes, bytes, held)),
                _ => moved.push(shown(&run.root, path)),
            }
        }
        if !moved.is_empty() {
            return Err(Refusal::MovedOn(moved));
        }
        for (path, changes, bytes, held) in plan {
            if held.as_deref() == bytes {
                continue;
            }
            let last = changes.last().map(|change| change.id);
            self.conn
                .execute(
                    "UPDATE action_recovery_files SET after_bytes = ?2 WHERE id = ?1",
                    params![last, held],
                )
                .map_err(text)?;
            files::put(path, bytes, new_dir(changes)).map_err(text)?;
        }
        self.set_state(id, FINISHED, UNDONE)?;
        Ok(())
    }

    /// Brings back what [`Self::undo`] took away, if nothing was changed since.
    pub(super) fn redo(&self, owner: &Owner, id: &str) -> Result<(), Refusal> {
        let run = self.owned(owner, id)?;
        if run.state != UNDONE {
            return Err(Refusal::NotPossible);
        }
        let mut plan = Vec::new();
        let mut moved = Vec::new();
        for (path, changes) in self.changes(id)? {
            let last = changes.last().map(|change| change.id);
            let after: Option<Vec<u8>> = self
                .conn
                .query_row(
                    "SELECT after_bytes FROM action_recovery_files WHERE id = ?1",
                    [last],
                    |row| row.get(0),
                )
                .map_err(text)?;
            let before = changes.first().and_then(|change| change.before.clone());
            match files::held(&path) {
                Ok(held) if held == before || held == after => plan.push((path, held, after)),
                _ => moved.push(shown(&run.root, &path)),
            }
        }
        if !moved.is_empty() {
            return Err(Refusal::MovedOn(moved));
        }
        for (path, held, after) in plan {
            if after.is_some() && held != after {
                files::put(&path, after.as_deref(), None).map_err(text)?;
            }
        }
        self.set_state(id, UNDONE, FINISHED)?;
        Ok(())
    }

    /// The owner looked at what could not be taken back.
    pub(super) fn accept(&self, owner: &Owner, id: &str) -> Result<(), Refusal> {
        self.owned(owner, id)?;
        if !self.set_state(id, NEEDS_REVIEW, REVIEWED)? {
            return Err(Refusal::NotPossible);
        }
        Ok(self.drop_bytes(id)?)
    }
}

fn new_dir(changes: &[Change]) -> Option<&Path> {
    changes.iter().find_map(|change| change.new_dir.as_deref())
}

/// The name a person knows a file by: inside the folder of the run, or else its last two parts.
pub(super) fn shown(root: &Path, path: &Path) -> String {
    let inside = path.strip_prefix(root).ok();
    let names: Vec<_> = inside
        .unwrap_or(path)
        .components()
        .filter(|part| matches!(part, Component::Normal(_)))
        .map(|part| part.as_os_str().to_string_lossy())
        .collect();
    let first = if inside.is_some() {
        0
    } else {
        names.len().saturating_sub(2)
    };
    names[first..].join("/")
}

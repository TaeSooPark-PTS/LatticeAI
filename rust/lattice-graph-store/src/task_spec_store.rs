use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::graph_write::clock::{Clock, SystemClock};
use lattice_base::runtime::sha256_text;
use lattice_base::store::CoreError;
use lattice_store_api::task_spec::{
    skill_name_for, RuleOrigin, SpecBody, SpecRevision, SpecState, TaskSpec, TrialReport,
};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CreateSpec {
    pub workspace_id: String,
    pub owner: String,
    pub title: String,
    pub body: SpecBody,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SpecEvent {
    pub spec_id: String,
    pub revision: u32,
    pub kind: String,
    pub actor: String,
    pub at: String,
    pub detail: Value,
}

pub fn ensure_schema(conn: &Connection) -> Result<(), CoreError> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS task_specs (
            spec_id TEXT PRIMARY KEY,
            workspace_id TEXT NOT NULL,
            owner TEXT NOT NULL,
            title TEXT NOT NULL,
            skill_name TEXT NOT NULL,
            active_revision INTEGER,
            latest_revision INTEGER NOT NULL,
            local_only INTEGER NOT NULL DEFAULT 1 CHECK (local_only = 1),
            created_at TEXT NOT NULL,
            updated_at TEXT NOT NULL
        );
        CREATE INDEX IF NOT EXISTS idx_task_specs_ws ON task_specs(workspace_id, owner);
        CREATE TABLE IF NOT EXISTS task_spec_revisions (
            spec_id TEXT NOT NULL,
            revision INTEGER NOT NULL,
            state TEXT NOT NULL,
            body_json TEXT NOT NULL,
            previous_revision INTEGER,
            trial_json TEXT,
            created_by TEXT NOT NULL,
            created_at TEXT NOT NULL,
            PRIMARY KEY (spec_id, revision)
        );
        CREATE TABLE IF NOT EXISTS task_spec_events (
            event_id INTEGER PRIMARY KEY AUTOINCREMENT,
            spec_id TEXT NOT NULL,
            revision INTEGER NOT NULL,
            kind TEXT NOT NULL,
            actor TEXT NOT NULL,
            at TEXT NOT NULL,
            detail_json TEXT NOT NULL DEFAULT '{}'
        );
        CREATE INDEX IF NOT EXISTS idx_task_spec_events ON task_spec_events(spec_id, event_id);",
    )?;
    Ok(())
}

fn now() -> String {
    SystemClock.now_iso()
}

fn invalid(message: impl Into<String>) -> CoreError {
    CoreError::InvalidRequest(message.into())
}

fn encode<T: Serialize>(value: &T) -> Result<String, CoreError> {
    serde_json::to_string(value).map_err(|error| CoreError::Runtime(error.to_string()))
}

fn parse_state(raw: &str) -> SpecState {
    match raw {
        "trial" => SpecState::Trial,
        "active" => SpecState::Active,
        "retired" => SpecState::Retired,
        _ => SpecState::Draft,
    }
}

fn validate_body(body: &SpecBody) -> Result<(), CoreError> {
    if body.goal.trim().is_empty() {
        return Err(invalid("a task spec needs a goal"));
    }
    if body.fields.is_empty() {
        return Err(invalid("a task spec needs at least one output field"));
    }
    let mut names: Vec<&str> = body.fields.iter().map(|f| f.name.as_str()).collect();
    names.sort_unstable();
    names.dedup();
    if names.len() != body.fields.len() || names.iter().any(|name| name.trim().is_empty()) {
        return Err(invalid("output field names must be unique and non-empty"));
    }
    if body
        .rules
        .iter()
        .any(|rule| rule.origin == RuleOrigin::ModelSuggestion)
    {
        return Err(invalid(
            "a model suggestion is not a rule until its owner adopts it",
        ));
    }
    Ok(())
}

fn log_event(
    conn: &Connection,
    spec_id: &str,
    revision: u32,
    kind: &str,
    actor: &str,
    detail: Value,
) -> Result<(), CoreError> {
    conn.execute(
        "INSERT INTO task_spec_events(spec_id, revision, kind, actor, at, detail_json)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        params![spec_id, revision, kind, actor, now(), encode(&detail)?],
    )?;
    Ok(())
}

fn row_spec(row: &rusqlite::Row<'_>) -> rusqlite::Result<TaskSpec> {
    Ok(TaskSpec {
        spec_id: row.get(0)?,
        workspace_id: row.get(1)?,
        owner: row.get(2)?,
        title: row.get(3)?,
        skill_name: row.get(4)?,
        active_revision: row.get(5)?,
        latest_revision: row.get(6)?,
        created_at: row.get(7)?,
        updated_at: row.get(8)?,
    })
}

const SPEC_COLUMNS: &str = "spec_id, workspace_id, owner, title, skill_name, active_revision, latest_revision, created_at, updated_at";

pub fn load_spec(conn: &Connection, spec_id: &str) -> Result<Option<TaskSpec>, CoreError> {
    ensure_schema(conn)?;
    Ok(conn
        .query_row(
            &format!("SELECT {SPEC_COLUMNS} FROM task_specs WHERE spec_id = ?1"),
            params![spec_id],
            row_spec,
        )
        .optional()?)
}

pub fn load_spec_in(
    conn: &Connection,
    workspace_id: &str,
    spec_id: &str,
) -> Result<TaskSpec, CoreError> {
    match load_spec(conn, spec_id)? {
        Some(spec) if spec.workspace_id == workspace_id => Ok(spec),
        _ => Err(invalid(format!(
            "task spec '{spec_id}' not found in workspace '{workspace_id}'"
        ))),
    }
}

pub fn list_specs(conn: &Connection, workspace_id: &str) -> Result<Vec<TaskSpec>, CoreError> {
    ensure_schema(conn)?;
    let mut stmt = conn.prepare(&format!(
        "SELECT {SPEC_COLUMNS} FROM task_specs WHERE workspace_id = ?1 ORDER BY updated_at DESC, spec_id"
    ))?;
    let rows = stmt
        .query_map(params![workspace_id], row_spec)?
        .collect::<Result<Vec<_>, _>>()?;
    Ok(rows)
}

type RevisionRow = (String, String, Option<u32>, Option<String>, String, String);

pub fn load_revision(
    conn: &Connection,
    spec_id: &str,
    revision: u32,
) -> Result<Option<SpecRevision>, CoreError> {
    ensure_schema(conn)?;
    let row: Option<RevisionRow> = conn
        .query_row(
            "SELECT state, body_json, previous_revision, trial_json, created_by, created_at
             FROM task_spec_revisions WHERE spec_id = ?1 AND revision = ?2",
            params![spec_id, revision],
            |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get(4)?,
                    r.get(5)?,
                ))
            },
        )
        .optional()?;
    let Some((state, body_json, previous_revision, trial_json, created_by, created_at)) = row
    else {
        return Ok(None);
    };
    let body: SpecBody =
        serde_json::from_str(&body_json).map_err(|error| CoreError::Runtime(error.to_string()))?;
    let trial: Option<TrialReport> = trial_json
        .as_deref()
        .and_then(|text| serde_json::from_str(text).ok());
    Ok(Some(SpecRevision {
        spec_id: spec_id.to_string(),
        revision,
        state: parse_state(&state),
        body,
        previous_revision,
        trial,
        created_by,
        created_at,
    }))
}

pub fn require_owner(spec: &TaskSpec, actor: &str) -> Result<(), CoreError> {
    if spec.owner.trim().eq_ignore_ascii_case(actor.trim()) {
        Ok(())
    } else {
        Err(invalid(format!(
            "only the owner of task spec '{}' may change it",
            spec.spec_id
        )))
    }
}

pub fn create_spec(conn: &mut Connection, request: &CreateSpec) -> Result<TaskSpec, CoreError> {
    ensure_schema(conn)?;
    validate_body(&request.body)?;
    if request.owner.trim().is_empty() || request.title.trim().is_empty() {
        return Err(invalid("a task spec needs an owner and a title"));
    }
    let at = now();
    let basis = format!(
        "{}|{}|{}|{at}",
        request.workspace_id, request.owner, request.title
    );
    let mut spec_id = format!("spec:{}", &sha256_text(&basis)[..16]);
    let mut attempt = 0u32;
    while load_spec(conn, &spec_id)?.is_some() {
        attempt += 1;
        spec_id = format!("spec:{}", &sha256_text(&format!("{basis}|{attempt}"))[..16]);
    }
    let skill_name = skill_name_for(&request.title, &spec_id);
    let tx = conn.transaction()?;
    tx.execute(
        "INSERT INTO task_specs(spec_id, workspace_id, owner, title, skill_name, active_revision,
                                latest_revision, local_only, created_at, updated_at)
         VALUES (?1, ?2, ?3, ?4, ?5, NULL, 1, 1, ?6, ?6)",
        params![
            spec_id,
            request.workspace_id,
            request.owner,
            request.title,
            skill_name,
            at
        ],
    )?;
    tx.execute(
        "INSERT INTO task_spec_revisions(spec_id, revision, state, body_json, previous_revision,
                                         trial_json, created_by, created_at)
         VALUES (?1, 1, 'draft', ?2, NULL, NULL, ?3, ?4)",
        params![spec_id, encode(&request.body)?, request.owner, at],
    )?;
    log_event(&tx, &spec_id, 1, "created", &request.owner, json!({}))?;
    tx.commit()?;
    load_spec(conn, &spec_id)?.ok_or_else(|| invalid("task spec missing after insert"))
}

pub fn revise_spec(
    conn: &mut Connection,
    spec: &TaskSpec,
    actor: &str,
    body: &SpecBody,
) -> Result<SpecRevision, CoreError> {
    require_owner(spec, actor)?;
    validate_body(body)?;
    let revision = spec.latest_revision + 1;
    let at = now();
    let tx = conn.transaction()?;
    tx.execute(
        "INSERT INTO task_spec_revisions(spec_id, revision, state, body_json, previous_revision,
                                         trial_json, created_by, created_at)
         VALUES (?1, ?2, 'draft', ?3, ?4, NULL, ?5, ?6)",
        params![
            spec.spec_id,
            revision,
            encode(body)?,
            spec.latest_revision,
            actor,
            at
        ],
    )?;
    tx.execute(
        "UPDATE task_specs SET latest_revision = ?2, updated_at = ?3 WHERE spec_id = ?1",
        params![spec.spec_id, revision, at],
    )?;
    log_event(&tx, &spec.spec_id, revision, "revised", actor, json!({}))?;
    tx.commit()?;
    load_revision(conn, &spec.spec_id, revision)?.ok_or_else(|| invalid("revision missing"))
}

pub fn record_trial(
    conn: &mut Connection,
    spec: &TaskSpec,
    revision: u32,
    actor: &str,
    report: &TrialReport,
) -> Result<SpecRevision, CoreError> {
    let current = load_revision(conn, &spec.spec_id, revision)?
        .ok_or_else(|| invalid(format!("revision {revision} does not exist")))?;
    if matches!(current.state, SpecState::Active | SpecState::Retired) {
        return Err(invalid("only a draft or trial revision can be tried"));
    }
    let state = if report.passed {
        SpecState::Trial
    } else {
        SpecState::Draft
    };
    let tx = conn.transaction()?;
    tx.execute(
        "UPDATE task_spec_revisions SET state = ?3, trial_json = ?4
         WHERE spec_id = ?1 AND revision = ?2",
        params![spec.spec_id, revision, state.as_str(), encode(report)?],
    )?;
    log_event(
        &tx,
        &spec.spec_id,
        revision,
        "trial",
        actor,
        json!({"passed": report.passed, "cases": report.cases.len(), "passed_cases": report.passed_count()}),
    )?;
    tx.commit()?;
    load_revision(conn, &spec.spec_id, revision)?.ok_or_else(|| invalid("revision missing"))
}

fn set_active(
    conn: &mut Connection,
    spec: &TaskSpec,
    revision: u32,
    actor: &str,
    kind: &str,
) -> Result<TaskSpec, CoreError> {
    let at = now();
    let tx = conn.transaction()?;
    if let Some(previous) = spec.active_revision.filter(|prior| *prior != revision) {
        tx.execute(
            "UPDATE task_spec_revisions SET state = 'retired' WHERE spec_id = ?1 AND revision = ?2",
            params![spec.spec_id, previous],
        )?;
    }
    tx.execute(
        "UPDATE task_spec_revisions SET state = 'active' WHERE spec_id = ?1 AND revision = ?2",
        params![spec.spec_id, revision],
    )?;
    tx.execute(
        "UPDATE task_specs SET active_revision = ?2, updated_at = ?3 WHERE spec_id = ?1",
        params![spec.spec_id, revision, at],
    )?;
    log_event(
        &tx,
        &spec.spec_id,
        revision,
        kind,
        actor,
        json!({"from": spec.active_revision}),
    )?;
    tx.commit()?;
    load_spec(conn, &spec.spec_id)?.ok_or_else(|| invalid("task spec missing"))
}

pub fn activate(
    conn: &mut Connection,
    spec: &TaskSpec,
    revision: u32,
    actor: &str,
) -> Result<TaskSpec, CoreError> {
    require_owner(spec, actor)?;
    let target = load_revision(conn, &spec.spec_id, revision)?
        .ok_or_else(|| invalid(format!("revision {revision} does not exist")))?;
    let tried = target.state == SpecState::Trial && target.trial.as_ref().is_some_and(|t| t.passed);
    if !tried {
        return Err(invalid(
            "a revision must pass its counterexample trial before it becomes active",
        ));
    }
    set_active(conn, spec, revision, actor, "activated")
}

pub fn activation_history(conn: &Connection, spec_id: &str) -> Result<Vec<SpecEvent>, CoreError> {
    ensure_schema(conn)?;
    let mut stmt = conn.prepare(
        "SELECT spec_id, revision, kind, actor, at, detail_json FROM task_spec_events
         WHERE spec_id = ?1 ORDER BY event_id",
    )?;
    let rows = stmt
        .query_map(params![spec_id], |r| {
            let detail: String = r.get(5)?;
            Ok(SpecEvent {
                spec_id: r.get(0)?,
                revision: r.get(1)?,
                kind: r.get(2)?,
                actor: r.get(3)?,
                at: r.get(4)?,
                detail: serde_json::from_str(&detail).unwrap_or_else(|_| json!({})),
            })
        })?
        .collect::<Result<Vec<_>, _>>()?;
    Ok(rows)
}

pub fn rollback(
    conn: &mut Connection,
    spec: &TaskSpec,
    actor: &str,
) -> Result<TaskSpec, CoreError> {
    require_owner(spec, actor)?;
    let Some(current) = spec.active_revision else {
        return Err(invalid("there is no active revision to roll back"));
    };
    let history = activation_history(conn, &spec.spec_id)?;
    let mut stack: Vec<u32> = Vec::new();
    for event in &history {
        match event.kind.as_str() {
            "activated" => stack.push(event.revision),
            "rolled_back" => {
                stack.pop();
            }
            _ => {}
        }
    }
    if stack.last() == Some(&current) {
        stack.pop();
    }
    let Some(previous) = stack.last().copied() else {
        return Err(invalid("there is no earlier active revision to restore"));
    };
    set_active(conn, spec, previous, actor, "rolled_back")
}

pub fn pinned_revision(conn: &Connection, spec: &TaskSpec) -> Result<SpecRevision, CoreError> {
    let revision = spec.active_revision.ok_or_else(|| {
        invalid(format!(
            "task spec '{}' has no active revision",
            spec.spec_id
        ))
    })?;
    load_revision(conn, &spec.spec_id, revision)?
        .ok_or_else(|| invalid("the active revision is missing"))
}

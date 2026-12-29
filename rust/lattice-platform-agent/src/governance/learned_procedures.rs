//! Procedures distilled from repeated runs, and what their owner decides about them.
//!
//! Finished runs are kept per person and workspace. When enough of them agree, a draft with its
//! trials goes to that person's review queue. Only an approved, unchanged draft whose trials
//! still pass is ever used.

use axum::extract::{Path as AxumPath, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use lattice_agent::kernel::procedure::{
    alike, distill, LearnedProcedure, ObservedRun, Procedure, ProcedureBook, ProcedureTrial,
    MIN_RUNS,
};
use lattice_agent::tools::CallScope;
use lattice_auth::Identity;
use lattice_base::redact::redact_pii_and_secrets_value;
use lattice_base::runtime::sha256_text;
use lattice_knowledge::task_spec::{flag_embedded_instructions, skill_risk::SkillRisk};
use lattice_platform::review_queue::http::{gate_read, gate_write, localized, require_user};
use lattice_platform::review_queue::store::{
    create_review_item, guard, transition_approve, ReviewError,
};
use lattice_platform::review_queue::GovernanceState;
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

pub const REVIEW_SOURCE: &str = "skill_distillation";
pub const REVIEW_KIND: &str = "learned_procedure";

pub const MOUNTED: &[(&str, &str)] = &[
    ("GET", "/api/agent/procedures"),
    ("POST", "/api/agent/procedures/:procedure_id/pause"),
    ("POST", "/api/agent/procedures/:procedure_id/resume"),
];

const KEPT_RUNS: i64 = 200;
const RECENT_RUNS: i64 = 24;
const KEPT_MS: i64 = 60 * 24 * 60 * 60 * 1000;
const PERSONAL: &str = "personal";

const TABLES: &str = "CREATE TABLE IF NOT EXISTS learned_runs (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    owner TEXT NOT NULL,
    workspace_id TEXT NOT NULL,
    run_json TEXT NOT NULL,
    created_ms INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_learned_runs_owner ON learned_runs(owner, workspace_id, id);
CREATE TABLE IF NOT EXISTS learned_procedures (
    procedure_id TEXT PRIMARY KEY,
    owner TEXT NOT NULL,
    workspace_id TEXT NOT NULL,
    status TEXT NOT NULL,
    title TEXT NOT NULL,
    draft_json TEXT NOT NULL,
    usual_llm_calls INTEGER NOT NULL,
    uses INTEGER NOT NULL DEFAULT 0,
    stops INTEGER NOT NULL DEFAULT 0,
    llm_calls INTEGER NOT NULL DEFAULT 0,
    created_ms INTEGER NOT NULL,
    updated_ms INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_learned_procedures_owner
    ON learned_procedures(owner, workspace_id, status);";

pub(super) fn now_ms() -> i64 {
    i64::try_from(lattice_base::runtime::now_ms()).unwrap_or(i64::MAX)
}

const DRAFT: &str = "draft";
const ACTIVE: &str = "active";
const PAUSED: &str = "paused";

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Draft {
    procedure: Procedure,
    trials: Vec<ProcedureTrial>,
}

struct Row {
    id: String,
    status: String,
    title: String,
    draft: String,
    usual_llm_calls: u64,
    uses: u64,
    stops: u64,
    llm_calls: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Owner {
    pub(super) email: String,
    pub(super) workspace: String,
}

impl Owner {
    pub(super) fn new(email: Option<&str>, workspace: Option<&str>) -> Self {
        let present = |value: Option<&str>| {
            value
                .map(str::trim)
                .filter(|v| !v.is_empty())
                .map(str::to_string)
        };
        Self {
            email: present(email).unwrap_or_default(),
            workspace: present(workspace).unwrap_or_else(|| PERSONAL.into()),
        }
    }

    fn of(scope: &CallScope) -> Self {
        Self::new(scope.user_email.as_deref(), scope.workspace_id.as_deref())
    }
}

fn identify(owner: &Owner, draft: &str) -> String {
    let digest = sha256_text(&json!([owner.email, owner.workspace, draft]).to_string());
    format!("proc-{}", &digest[..32])
}

fn only_the_workspace(procedure: &Procedure) -> bool {
    let tools: Vec<&str> = procedure
        .steps
        .iter()
        .map(|step| step.action.as_str())
        .collect();
    let risk = SkillRisk::for_tools(&tools);
    !(risk.destructive || risk.shell || risk.network || risk.desktop || risk.outside_workspace)
}

/// Runs that read or wrote instructions, secrets or personal data are never kept.
fn safe_to_keep(run: &ObservedRun) -> bool {
    let Ok(value) = serde_json::to_value(run) else {
        return false;
    };
    let mut texts = vec![run.answer.clone()];
    for step in &run.steps {
        texts.extend(step.results.values().cloned());
        texts.extend(
            step.args
                .values()
                .filter_map(Value::as_str)
                .map(str::to_string),
        );
    }
    redact_pii_and_secrets_value(&value) == value
        && texts
            .iter()
            .all(|text| flag_embedded_instructions(text).is_empty())
}

/// The draft, if it is byte for byte the one that was filed and still passes its trials.
fn checked(owner: &Owner, row: &Row) -> Option<Procedure> {
    if identify(owner, &row.draft) != row.id {
        return None;
    }
    let draft: Draft = serde_json::from_str(&row.draft).ok()?;
    (only_the_workspace(&draft.procedure) && draft.procedure.passes(&draft.trials))
        .then_some(draft.procedure)
}

/// The kept runs and the procedures of everyone, in the database of the durable workflows.
#[derive(Clone)]
pub struct ProcedureLedger {
    governance: GovernanceState,
}

impl std::fmt::Debug for ProcedureLedger {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.debug_struct("ProcedureLedger").finish()
    }
}

impl ProcedureLedger {
    pub fn new(governance: GovernanceState) -> Self {
        Self { governance }
    }

    pub(super) fn open(&self) -> Result<Connection, String> {
        let path = self
            .governance
            .data_dir
            .join(lattice_base::paths::DURABLE_WORKFLOW_DB_FILE_NAME);
        let conn = lattice_base::store::open_read_write(&path).map_err(|e| e.to_string())?;
        // WHY: without it SQLite leaves deleted runs readable in the free pages of the file.
        conn.execute_batch("PRAGMA secure_delete=ON;")
            .map_err(|e| e.to_string())?;
        conn.execute_batch(TABLES).map_err(|e| e.to_string())?;
        Ok(conn)
    }

    /// Whether the account was deleted while its run was going on.
    fn has_left(&self, owner: &Owner) -> bool {
        let auth = &self.governance.auth;
        auth.effective_require_auth()
            && !owner.email.is_empty()
            && !auth.users().load().contains(&owner.email)
    }

    fn rows(&self, owner: &Owner, status: Option<&str>) -> Result<Vec<Row>, String> {
        let conn = self.open()?;
        let mut statement = conn
            .prepare(
                "SELECT procedure_id, status, title, draft_json, usual_llm_calls, uses, stops,
                        llm_calls
                 FROM learned_procedures
                 WHERE owner = ?1 AND workspace_id = ?2 AND (?3 IS NULL OR status = ?3)
                 ORDER BY updated_ms DESC, procedure_id",
            )
            .map_err(|e| e.to_string())?;
        let rows = statement
            .query_map(params![owner.email, owner.workspace, status], |row| {
                Ok(Row {
                    id: row.get(0)?,
                    status: row.get(1)?,
                    title: row.get(2)?,
                    draft: row.get(3)?,
                    usual_llm_calls: row.get::<_, i64>(4)?.unsigned_abs(),
                    uses: row.get::<_, i64>(5)?.unsigned_abs(),
                    stops: row.get::<_, i64>(6)?.unsigned_abs(),
                    llm_calls: row.get::<_, i64>(7)?.unsigned_abs(),
                })
            })
            .map_err(|e| e.to_string())?;
        rows.collect::<Result<_, _>>().map_err(|e| e.to_string())
    }

    fn row(&self, owner: &Owner, id: &str) -> Result<Option<Row>, String> {
        Ok(self.rows(owner, None)?.into_iter().find(|row| row.id == id))
    }

    fn set_status(&self, owner: &Owner, id: &str, from: &str, to: &str) -> Result<bool, String> {
        self.open()?
            .execute(
                "UPDATE learned_procedures SET status = ?1, updated_ms = ?2
                 WHERE procedure_id = ?3 AND owner = ?4 AND workspace_id = ?5 AND status = ?6",
                params![to, now_ms(), id, owner.email, owner.workspace, from],
            )
            .map(|changed| changed == 1)
            .map_err(|e| e.to_string())
    }

    /// Keeps the run and returns the latest runs that look like the same task, oldest first.
    fn keep(&self, owner: &Owner, run: &ObservedRun) -> Result<Vec<ObservedRun>, String> {
        let text = serde_json::to_string(run).map_err(|e| e.to_string())?;
        let conn = self.open()?;
        let now = now_ms();
        conn.execute(
            "INSERT INTO learned_runs(owner, workspace_id, run_json, created_ms)
             VALUES (?1, ?2, ?3, ?4)",
            params![owner.email, owner.workspace, text, now],
        )
        .map_err(|e| e.to_string())?;
        conn.execute(
            "DELETE FROM learned_runs WHERE created_ms < ?1 OR (owner = ?2 AND workspace_id = ?3
                AND id NOT IN (SELECT id FROM learned_runs WHERE owner = ?2 AND workspace_id = ?3
                               ORDER BY id DESC LIMIT ?4))",
            params![now - KEPT_MS, owner.email, owner.workspace, KEPT_RUNS],
        )
        .map_err(|e| e.to_string())?;
        let mut statement = conn
            .prepare(
                "SELECT run_json FROM learned_runs WHERE owner = ?1 AND workspace_id = ?2
                 ORDER BY id DESC LIMIT ?3",
            )
            .map_err(|e| e.to_string())?;
        let texts = statement
            .query_map(params![owner.email, owner.workspace, RECENT_RUNS], |row| {
                row.get::<_, String>(0)
            })
            .map_err(|e| e.to_string())?;
        let mut same: Vec<ObservedRun> = texts
            .filter_map(Result::ok)
            .filter_map(|text| serde_json::from_str(&text).ok())
            .filter(|other| alike(run, other))
            .take(MIN_RUNS)
            .collect();
        same.reverse();
        Ok(same)
    }

    /// Files a draft once. One the owner turned down is not filed again.
    fn file(&self, owner: &Owner, runs: &[ObservedRun]) -> Result<Option<String>, String> {
        let Some(procedure) = distill(runs).filter(only_the_workspace) else {
            return Ok(None);
        };
        let trials = procedure.trials(runs);
        if !procedure.passes(&trials) {
            return Ok(None);
        }
        let title = procedure.pattern();
        let steps = procedure.describe_steps();
        let answers = procedure.answer.is_some();
        let draft =
            serde_json::to_string(&Draft { procedure, trials }).map_err(|e| e.to_string())?;
        let id = identify(owner, &draft);
        let usual = runs.iter().map(|run| run.llm_calls).min().unwrap_or(0);
        let conn = self.open()?;
        let known: Option<String> = conn
            .query_row(
                "SELECT procedure_id FROM learned_procedures
                 WHERE owner = ?1 AND workspace_id = ?2 AND title = ?3 LIMIT 1",
                params![owner.email, owner.workspace, title],
                |row| row.get(0),
            )
            .optional()
            .map_err(|e| e.to_string())?;
        if known.is_some() {
            return Ok(None);
        }
        let now = now_ms();
        let filed = conn
            .execute(
                "INSERT INTO learned_procedures(procedure_id, owner, workspace_id, status, title,
                    draft_json, usual_llm_calls, created_ms, updated_ms)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?8) ON CONFLICT DO NOTHING",
                params![
                    id,
                    owner.email,
                    owner.workspace,
                    DRAFT,
                    title,
                    draft,
                    i64::try_from(usual).unwrap_or(i64::MAX),
                    now
                ],
            )
            .map_err(|e| e.to_string())?;
        if filed == 0 {
            return Ok(None);
        }
        let language = if title.chars().any(|ch| ('가'..='힣').contains(&ch)) {
            "ko"
        } else {
            "en"
        };
        let count = runs.len().to_string();
        let summary =
            lattice_base::messages::text("learned.review_summary", language, &[("runs", &count)]);
        let offered = create_review_item(
            &self.governance,
            &title,
            &summary,
            REVIEW_SOURCE,
            REVIEW_KIND,
            json!({
                "procedure_id": id,
                "steps": steps,
                "examples": runs.iter().map(|run| run.request.as_str()).collect::<Vec<_>>(),
                "usual_llm_calls": usual,
                "answers_without_model": answers,
            }),
            json!({"learned_from_runs": runs.len()}),
            (!owner.email.is_empty()).then_some(owner.email.as_str()),
            Some(&owner.workspace),
        );
        if let Err(error) = offered {
            conn.execute(
                "DELETE FROM learned_procedures WHERE procedure_id = ?1 AND status = ?2",
                params![id, DRAFT],
            )
            .map_err(|e| e.to_string())?;
            return Err(error.to_string());
        }
        Ok(Some(id))
    }

    /// Puts a reviewed draft into use. Only the person it was learned from can do that.
    pub fn approve(
        state: &GovernanceState,
        item: &Value,
        user: &Identity,
        scope: Option<&str>,
    ) -> Result<Value, ReviewError> {
        guard("approve", item).map_err(ReviewError::Conflict)?;
        let ledger = Self::new(state.clone());
        let owner = Owner::new(Some(&user.email), scope);
        let id = item["payload"]["procedure_id"].as_str().unwrap_or_default();
        let row = ledger
            .row(&owner, id)
            .map_err(ReviewError::Failed)?
            .ok_or(ReviewError::NotFound)?;
        if checked(&owner, &row).is_none() {
            return Err(ReviewError::Conflict(
                "the draft changed or no longer passes its trials".into(),
            ));
        }
        let activated = ledger
            .set_status(&owner, id, DRAFT, ACTIVE)
            .map_err(ReviewError::Failed)?;
        if !activated {
            return Err(ReviewError::Conflict(
                "the draft was already decided".into(),
            ));
        }
        let item_id = item["id"].as_str().unwrap_or_default();
        transition_approve(state, item_id, scope).inspect_err(|_| {
            if let Err(error) = ledger.set_status(&owner, id, ACTIVE, DRAFT) {
                tracing::error!("an unapproved procedure could not be taken back: {error}");
            }
        })
    }
}

impl ProcedureBook for ProcedureLedger {
    fn find(&self, scope: &CallScope, request: &str) -> Option<LearnedProcedure> {
        let owner = Owner::of(scope);
        let rows = match self.rows(&owner, Some(ACTIVE)) {
            Ok(rows) => rows,
            Err(error) => {
                tracing::warn!("learned procedures could not be read: {error}");
                return None;
            }
        };
        let mut fitting = rows.into_iter().filter_map(|row| {
            let procedure = checked(&owner, &row)?;
            let parameters = procedure.bind(request)?;
            Some(LearnedProcedure {
                id: row.id,
                title: row.title,
                procedure,
                parameters,
                usual_llm_calls: row.usual_llm_calls,
            })
        });
        let found = fitting.next()?;
        fitting.next().is_none().then_some(found)
    }

    fn learn(&self, scope: &CallScope, run: &ObservedRun) {
        let owner = Owner::of(scope);
        if !safe_to_keep(run) || self.has_left(&owner) {
            return;
        }
        let filed = self
            .keep(&owner, run)
            .and_then(|runs| self.file(&owner, &runs));
        if let Err(error) = filed {
            tracing::warn!("a finished run was not kept for learning: {error}");
        }
    }

    fn used(&self, scope: &CallScope, id: &str, llm_calls: u64, finished: bool) {
        let owner = Owner::of(scope);
        let counted = self.open().and_then(|conn| {
            conn.execute(
                "UPDATE learned_procedures
                 SET uses = uses + ?1, stops = stops + ?2, llm_calls = llm_calls + ?3
                 WHERE procedure_id = ?4 AND owner = ?5 AND workspace_id = ?6",
                params![
                    i64::from(finished),
                    i64::from(!finished),
                    if finished {
                        i64::try_from(llm_calls).unwrap_or(i64::MAX)
                    } else {
                        0
                    },
                    id,
                    owner.email,
                    owner.workspace
                ],
            )
            .map_err(|e| e.to_string())
        });
        if let Err(error) = counted {
            tracing::warn!("the use of a learned procedure was not counted: {error}");
        }
    }
}

fn view(owner: &Owner, row: &Row) -> Value {
    let steps = checked(owner, row).map(|procedure| procedure.describe_steps());
    json!({
        "procedure_id": row.id,
        "title": row.title,
        "status": row.status,
        "usable": steps.is_some(),
        "steps": steps.unwrap_or_default(),
        "uses": row.uses,
        "stops": row.stops,
        "saved_llm_calls": (row.usual_llm_calls * row.uses).saturating_sub(row.llm_calls),
    })
}

pub(super) fn unavailable(error: &str) -> Response {
    let body = Json(json!({ "detail": error }));
    (StatusCode::INTERNAL_SERVER_ERROR, body).into_response()
}

async fn list(
    State(state): State<GovernanceState>,
    headers: HeaderMap,
) -> Result<Response, Response> {
    let user = require_user(&state, &headers)?;
    let owner = Owner::new(Some(&user.email), gate_read(&headers).as_deref());
    let rows = ProcedureLedger::new(state)
        .rows(&owner, None)
        .map_err(|error| unavailable(&error))?;
    let shown: Vec<Value> = rows
        .iter()
        .filter(|row| row.status != DRAFT)
        .map(|row| view(&owner, row))
        .collect();
    Ok(Json(json!({ "procedures": shown })).into_response())
}

fn switch(
    state: GovernanceState,
    headers: &HeaderMap,
    id: &str,
    from: &str,
    to: &str,
) -> Result<Response, Response> {
    let user = require_user(&state, headers)?;
    let owner = Owner::new(Some(&user.email), gate_write(headers).as_deref());
    let ledger = ProcedureLedger::new(state);
    let missing = || localized(headers, StatusCode::NOT_FOUND, "learned.not_found");
    let row = ledger
        .row(&owner, id)
        .map_err(|error| unavailable(&error))?
        .ok_or_else(missing)?;
    if to == ACTIVE && checked(&owner, &row).is_none() {
        return Err(localized(
            headers,
            StatusCode::CONFLICT,
            "learned.not_usable",
        ));
    }
    let changed = ledger
        .set_status(&owner, id, from, to)
        .map_err(|error| unavailable(&error))?;
    if !changed {
        return Err(localized(
            headers,
            StatusCode::CONFLICT,
            "learned.not_usable",
        ));
    }
    let row = ledger
        .row(&owner, id)
        .map_err(|error| unavailable(&error))?
        .ok_or_else(missing)?;
    Ok(Json(view(&owner, &row)).into_response())
}

async fn pause(
    State(state): State<GovernanceState>,
    AxumPath(id): AxumPath<String>,
    headers: HeaderMap,
) -> Result<Response, Response> {
    switch(state, &headers, &id, ACTIVE, PAUSED)
}

async fn resume(
    State(state): State<GovernanceState>,
    AxumPath(id): AxumPath<String>,
    headers: HeaderMap,
) -> Result<Response, Response> {
    switch(state, &headers, &id, PAUSED, ACTIVE)
}

pub fn router(state: GovernanceState) -> Router {
    Router::new()
        .route("/api/agent/procedures", get(list))
        .route("/api/agent/procedures/{procedure_id}/pause", post(pause))
        .route("/api/agent/procedures/{procedure_id}/resume", post(resume))
        .with_state(state)
}

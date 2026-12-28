//! What agent runs change, kept so that it can be taken back.
//!
//! Every file a run writes is copied before it is touched. A run that fails, is stopped or dies
//! with the application is taken back; what cannot be taken back goes to the person's review
//! queue. A run that finished can be undone, and that can be reversed, until its files change.

mod files;
mod ledger;

use std::fs::{File, TryLockError};
use std::path::Path;
use std::sync::{Arc, Mutex};

use axum::extract::{Path as AxumPath, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use lattice_agent::kernel::runs::token_urlsafe;
use lattice_agent::tools::journal::{
    acts_outside_files, ActionNote, JournalBook, RunIdentity, RunJournal, UndoReason, UndoReport,
    Write,
};
use lattice_agent::tools::sandbox::ToolError;
use lattice_base::messages;
use lattice_base::runtime::lock;
use lattice_platform::review_queue::http::{
    gate_read, gate_write, http_detail, language, localized, require_user,
};
use lattice_platform::review_queue::store::create_review_item;
use lattice_platform::review_queue::GovernanceState;
use serde_json::{json, Value};

use super::learned_procedures::{unavailable, Owner};
use files::Change;
pub(super) use ledger::{Ledger, ERASED, RUNNING};
use ledger::{Refusal, RunRow, FINISHED, NEEDS_REVIEW, UNDONE};

pub const REVIEW_SOURCE: &str = "agent_followup";
pub const REVIEW_KIND: &str = "agent_changes";

pub const MOUNTED: &[(&str, &str)] = &[
    ("GET", "/api/agent/changes"),
    ("GET", "/api/agent/changes/:run_id/proof"),
    ("POST", "/api/agent/changes/:run_id/undo"),
    ("POST", "/api/agent/changes/:run_id/redo"),
    ("POST", "/api/agent/changes/:run_id/accept"),
];

/// Opens the journal of each run and takes back what an earlier process left unfinished.
#[derive(Clone)]
pub struct ActionRecoveryLedger {
    governance: GovernanceState,
    /// Held as long as the application runs, so that a second one leaves live runs alone.
    alone: Arc<Option<File>>,
}

impl std::fmt::Debug for ActionRecoveryLedger {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("ActionRecoveryLedger")
            .field("alone", &self.alone.is_some())
            .finish()
    }
}

fn only_process(data_dir: &Path) -> Option<File> {
    let path = data_dir.join(lattice_base::store::tables::state_files::AGENT_CHANGES_LOCK);
    let opened = std::fs::create_dir_all(data_dir).and_then(|()| {
        File::options()
            .create(true)
            .truncate(false)
            .write(true)
            .open(path)
    });
    let file = opened
        .inspect_err(|error| tracing::error!("unfinished agent runs are not taken back: {error}"))
        .ok()?;
    match file.try_lock() {
        Ok(()) => Some(file),
        Err(TryLockError::WouldBlock) => None,
        Err(TryLockError::Error(error)) => {
            tracing::error!("unfinished agent runs are not taken back: {error}");
            None
        }
    }
}

impl ActionRecoveryLedger {
    pub fn new(governance: GovernanceState) -> Self {
        let alone = Arc::new(only_process(&governance.data_dir));
        Self { governance, alone }
    }

    fn open_ledger(&self) -> Result<Ledger, String> {
        Ledger::open(&self.governance.data_dir)
    }

    /// Takes back the runs that were cut off when the application last stopped.
    pub fn recover_interrupted(&self) -> Result<usize, String> {
        if self.alone.is_none() {
            return Ok(0);
        }
        let ids = self.open_ledger()?.running()?;
        for id in &ids {
            self.take_back(id, UndoReason::Interrupted)?;
        }
        Ok(ids.len())
    }

    fn take_back(&self, id: &str, reason: UndoReason) -> Result<UndoReport, String> {
        let ledger = self.open_ledger()?;
        let owner = ledger.owner(id)?;
        let report = ledger.take_back(id, reason)?;
        if report.needs_review() {
            let run = ledger.runs(&owner)?.into_iter().find(|run| run.id == id);
            if let Some(run) = run {
                self.ask_for_review(&owner, &run);
            }
        }
        Ok(report)
    }

    fn ask_for_review(&self, owner: &Owner, run: &RunRow) {
        let language = if run.request.chars().any(|ch| ('가'..='힣').contains(&ch)) {
            "ko"
        } else {
            "en"
        };
        let left: Vec<&str> = run
            .report
            .kept
            .iter()
            .chain(&run.report.outside)
            .map(String::as_str)
            .collect();
        let asked = create_review_item(
            &self.governance,
            &run.request,
            &messages::text(
                "agent.changes_left",
                language,
                &[("items", &left.join(", "))],
            ),
            REVIEW_SOURCE,
            REVIEW_KIND,
            json!({"run_id": run.id, "changes": run.report}),
            json!({"reason": run.reason}),
            (!owner.email.is_empty()).then_some(owner.email.as_str()),
            Some(&owner.workspace),
        );
        if let Err(error) = asked {
            tracing::error!(%error, run = %run.id, "changes left behind could not be put up for review");
        }
    }
}

impl JournalBook for ActionRecoveryLedger {
    fn open(&self, run: RunIdentity) -> Arc<dyn RunJournal> {
        Arc::new(ChangeJournal {
            book: self.clone(),
            run,
            progress: Mutex::default(),
        })
    }
}

#[derive(Debug, Default)]
struct Progress {
    id: Option<String>,
    /// The name the run gets once it changes something.
    planned: Option<String>,
    seq: i64,
    over: bool,
}

#[derive(Debug)]
struct ChangeJournal {
    book: ActionRecoveryLedger,
    run: RunIdentity,
    progress: Mutex<Progress>,
}

fn new_id() -> std::io::Result<String> {
    token_urlsafe(12).map(|token| format!("change-{token}"))
}

fn refused(error: impl std::fmt::Display) -> ToolError {
    ToolError::tool(format!(
        "Nothing was changed, because the earlier state could not be kept: {error}"
    ))
}

impl ChangeJournal {
    fn step(
        &self,
        progress: &mut Progress,
        tool: (&str, &str, bool),
        ui: Option<&Value>,
    ) -> Result<(Ledger, String), ToolError> {
        if progress.over {
            return Err(ToolError::tool(
                "The run was stopped. Nothing more is changed.",
            ));
        }
        let ledger = self.book.open_ledger().map_err(refused)?;
        let id = match &progress.id {
            Some(id) => id.clone(),
            None => {
                let id = match progress.planned.take() {
                    Some(id) => id,
                    None => new_id().map_err(refused)?,
                };
                ledger.start(&id, &self.run).map_err(refused)?;
                progress.id = Some(id.clone());
                id
            }
        };
        ledger
            .begin_step(&id, progress.seq + 1, tool, ui)
            .map_err(refused)?;
        progress.seq += 1;
        Ok((ledger, id))
    }
}

impl RunJournal for ChangeJournal {
    fn run_id(&self) -> Option<String> {
        let mut progress = lock(&self.progress);
        if let Some(id) = progress.id.as_ref().or(progress.planned.as_ref()) {
            return Some(id.clone());
        }
        progress.planned = new_id().ok();
        progress.planned.clone()
    }

    fn begin(&self, action: &ActionNote) -> Result<(), ToolError> {
        let outside = acts_outside_files(&action.tool);
        let mut progress = lock(&self.progress);
        self.step(
            &mut progress,
            (&action.tool, action.tier, outside),
            action.ui.as_ref(),
        )
        .map(|_| ())
    }

    fn end(&self, ok: bool, ui: Option<Value>) {
        let progress = lock(&self.progress);
        let Some(id) = &progress.id else {
            return;
        };
        let ended = self
            .book
            .open_ledger()
            .and_then(|ledger| ledger.end_step(id, progress.seq, ok, ui.as_ref()));
        if let Err(error) = ended {
            tracing::warn!("the end of an agent action was not noted: {error}");
        }
    }

    fn write(&self, path: &Path, intended: &[u8], write: Write<'_>) -> Result<bool, ToolError> {
        let mut progress = lock(&self.progress);
        let (ledger, id) = match (&progress.id, progress.over) {
            (Some(id), false) => (self.book.open_ledger().map_err(refused)?, id.clone()),
            _ => self.step(&mut progress, ("write", "A3", false), None)?,
        };
        let change = Change {
            id: 0,
            path: path.to_path_buf(),
            new_dir: files::first_new_dir(path),
            before: files::held(path).map_err(refused)?,
            after: None,
            intended: Some(intended.to_vec()),
        };
        let row = ledger
            .before_write(&id, progress.seq, &change)
            .map_err(refused)?;
        let noted = match write() {
            Ok(true) => {
                if let Err(error) = ledger.after_write(row, intended) {
                    tracing::warn!("a finished write was not noted: {error}");
                }
                return Ok(true);
            }
            Ok(false) => Ok(false),
            Err(error) => Err(error),
        };
        let as_before = match files::held(path) {
            Ok(held) if held == change.before && change.new_dir.is_none() => true,
            Ok(_) if noted.is_ok() => true,
            _ => files::put(path, change.before.as_deref(), change.new_dir.as_deref()).is_ok(),
        };
        if as_before {
            if let Err(error) = ledger.forget_write(row) {
                tracing::warn!("a write that did not happen stays noted: {error}");
            }
        }
        noted
    }

    fn keep(&self) {
        let mut progress = lock(&self.progress);
        progress.over = true;
        let Some(id) = &progress.id else {
            return;
        };
        let kept = self.book.open_ledger().and_then(|ledger| ledger.finish(id));
        if let Err(error) = kept {
            tracing::error!("a finished agent run was not settled: {error}");
        }
    }

    fn undo(&self, reason: UndoReason) -> UndoReport {
        let mut progress = lock(&self.progress);
        progress.over = true;
        let Some(id) = &progress.id else {
            return UndoReport::default();
        };
        self.book.take_back(id, reason).unwrap_or_else(|error| {
            tracing::error!("an agent run was not taken back: {error}");
            UndoReport {
                kept: vec![error],
                ..UndoReport::default()
            }
        })
    }
}

fn view(ledger: &Ledger, run: &RunRow) -> Result<Value, String> {
    let changes = ledger.changes(&run.id)?;
    let files: Vec<Value> = changes
        .iter()
        .map(|(path, changes)| {
            let name = ledger::shown(&run.root, path);
            let created = changes.first().is_some_and(|first| first.before.is_none());
            json!({
                "left": run.report.kept.contains(&name),
                "path": name,
                "created": created,
            })
        })
        .collect();
    let outside: Vec<Value> = ledger
        .steps(&run.id)?
        .into_iter()
        .filter(|step| step.outside)
        .map(|step| {
            let seen = |key: &str| step.ui.as_ref().and_then(|ui| ui[key].as_str());
            json!({
                "tool": step.tool,
                "tier": step.tier,
                "app": seen("app"),
                "window": seen("title"),
            })
        })
        .collect();
    Ok(json!({
        "run_id": run.id,
        "request": run.request,
        "state": run.state,
        "reason": run.reason,
        "updated_ms": run.updated_ms,
        "can_undo": run.state == FINISHED && !files.is_empty(),
        "can_redo": run.state == UNDONE,
        "needs_review": run.state == NEEDS_REVIEW,
        "files": files,
        "outside": outside,
    }))
}

fn listed(ledger: &Ledger, owner: &Owner) -> Result<Value, String> {
    let runs: Vec<Value> = ledger
        .runs(owner)?
        .iter()
        .map(|run| view(ledger, run))
        .collect::<Result<_, _>>()?;
    Ok(json!({ "runs": runs }))
}

type Decide = fn(&Ledger, &Owner, &str) -> Result<(), Refusal>;

async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> T + Send + 'static,
) -> Result<T, Response> {
    tokio::task::spawn_blocking(work)
        .await
        .map_err(|error| unavailable(&error.to_string()))
}

async fn list(
    State(book): State<ActionRecoveryLedger>,
    headers: HeaderMap,
) -> Result<Response, Response> {
    let user = require_user(&book.governance, &headers)?;
    let owner = Owner::new(Some(&user.email), gate_read(&headers).as_deref());
    let shown = blocking(move || {
        book.open_ledger()
            .and_then(|ledger| listed(&ledger, &owner))
    })
    .await?;
    shown
        .map(|body| Json(body).into_response())
        .map_err(|error| unavailable(&error))
}

async fn decide(
    book: ActionRecoveryLedger,
    headers: HeaderMap,
    id: String,
    decide: Decide,
) -> Result<Response, Response> {
    let user = require_user(&book.governance, &headers)?;
    let owner = Owner::new(Some(&user.email), gate_write(&headers).as_deref());
    let decided = blocking(move || {
        let ledger = book.open_ledger()?;
        decide(&ledger, &owner, &id)?;
        Ok(listed(&ledger, &owner)?)
    })
    .await?;
    decided
        .map(|body| Json(body).into_response())
        .map_err(|refusal| match refusal {
            Refusal::Missing => localized(&headers, StatusCode::NOT_FOUND, "changes.not_found"),
            Refusal::NotPossible => {
                localized(&headers, StatusCode::CONFLICT, "changes.not_possible")
            }
            Refusal::MovedOn(files) => http_detail(
                StatusCode::CONFLICT,
                &messages::text(
                    "changes.moved_on",
                    language(&headers),
                    &[("files", &files.join(", "))],
                ),
            ),
            Refusal::Storage(error) => unavailable(&error),
        })
}

async fn proof(
    State(book): State<ActionRecoveryLedger>,
    AxumPath(id): AxumPath<String>,
    headers: HeaderMap,
) -> Result<Response, Response> {
    let user = require_user(&book.governance, &headers)?;
    let owner = Owner::new(Some(&user.email), gate_read(&headers).as_deref());
    let shown = blocking(move || {
        let owned = book.open_ledger()?.runs(&owner)?;
        if !owned.iter().any(|run| run.id == id) {
            return Ok(None);
        }
        lattice_auth::step_proof::view(&book.governance.data_dir, &id).map(Some)
    })
    .await?;
    match shown {
        Ok(Some(body)) => Ok(Json(body).into_response()),
        Ok(None) => Err(localized(
            &headers,
            StatusCode::NOT_FOUND,
            "changes.not_found",
        )),
        Err(error) => Err(unavailable(&error)),
    }
}

async fn undo(
    State(book): State<ActionRecoveryLedger>,
    AxumPath(id): AxumPath<String>,
    headers: HeaderMap,
) -> Result<Response, Response> {
    decide(book, headers, id, Ledger::undo).await
}

async fn redo(
    State(book): State<ActionRecoveryLedger>,
    AxumPath(id): AxumPath<String>,
    headers: HeaderMap,
) -> Result<Response, Response> {
    decide(book, headers, id, Ledger::redo).await
}

async fn accept(
    State(book): State<ActionRecoveryLedger>,
    AxumPath(id): AxumPath<String>,
    headers: HeaderMap,
) -> Result<Response, Response> {
    decide(book, headers, id, Ledger::accept).await
}

pub fn router(book: ActionRecoveryLedger) -> Router {
    Router::new()
        .route("/api/agent/changes", get(list))
        .route("/api/agent/changes/{run_id}/proof", get(proof))
        .route("/api/agent/changes/{run_id}/undo", post(undo))
        .route("/api/agent/changes/{run_id}/redo", post(redo))
        .route("/api/agent/changes/{run_id}/accept", post(accept))
        .with_state(book)
}

#[cfg(test)]
mod tests;

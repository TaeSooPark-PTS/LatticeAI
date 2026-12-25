//! Settles what a run changed: its changes stand, or they are taken back.

use std::sync::Arc;

use serde_json::json;

use super::{RunRequest, Runtime};
use crate::kernel::state::{AgentRunContext, AgentState};
use crate::tools::journal::{RunJournal, UndoReason, UndoReport};

const NAMED: usize = 5;

/// Takes the changes back when the run is dropped before it is settled, as when its caller leaves.
pub(super) struct Unsettled(Option<Arc<dyn RunJournal>>);

impl Unsettled {
    pub(super) fn new(journal: Option<&Arc<dyn RunJournal>>) -> Self {
        Self(journal.cloned())
    }

    pub(super) fn settled(mut self) {
        self.0 = None;
    }
}

impl Drop for Unsettled {
    fn drop(&mut self) {
        let Some(journal) = self.0.take() else {
            return;
        };
        let spawned = lattice_base::resource::tasks::spawn_thread(
            "agent.undo",
            lattice_base::resource::WorkClass::Interactive,
            move || journal.undo(UndoReason::Cancelled),
        );
        if let Err(error) = spawned {
            tracing::error!("a dropped agent run was not undone: {error}");
        }
    }
}

fn named(items: &[String]) -> String {
    let mut text = items
        .iter()
        .take(NAMED)
        .cloned()
        .collect::<Vec<_>>()
        .join(", ");
    if items.len() > NAMED {
        text.push_str(" …");
    }
    text
}

/// What a person is told about the changes that were taken back.
pub(super) fn undone_note(report: Option<&UndoReport>, hint: &str) -> String {
    let Some(report) = report else {
        return String::new();
    };
    let mut notes = Vec::new();
    if !report.restored.is_empty() {
        let (count, files) = (report.restored.len().to_string(), named(&report.restored));
        notes.push(super::localized_with(
            "agent.changes_undone",
            hint,
            &[("count", &count), ("files", &files)],
        ));
    }
    if report.needs_review() {
        let left: Vec<String> = report.kept.iter().chain(&report.outside).cloned().collect();
        notes.push(super::localized_with(
            "agent.changes_left",
            hint,
            &[("items", &named(&left))],
        ));
    }
    notes.join(" ")
}

pub(super) fn joined(first: &str, second: &str) -> String {
    [first.trim(), second]
        .into_iter()
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

impl Runtime {
    async fn undo(&self, journal: Arc<dyn RunJournal>) -> UndoReport {
        let reason = if self.disconnected() {
            UndoReason::Cancelled
        } else {
            UndoReason::Failed
        };
        tokio::task::spawn_blocking(move || journal.undo(reason))
            .await
            .unwrap_or_else(|error| UndoReport {
                kept: vec![error.to_string()],
                ..UndoReport::default()
            })
    }

    /// Keeps the changes of a run that finished and takes back those of any other.
    pub(super) async fn settle_changes(
        &mut self,
        ctx: &mut AgentRunContext,
        req: &RunRequest,
        broke_off: bool,
    ) {
        let Some(journal) = self.deps.workspace.journal().cloned() else {
            return;
        };
        if !broke_off && matches!(ctx.state, AgentState::Done | AgentState::NeedsReview) {
            if let Err(error) = tokio::task::spawn_blocking(move || journal.keep()).await {
                tracing::error!("the changes of a finished run were not settled: {error}");
            }
            return;
        }
        let report = self.undo(journal).await;
        if report.is_empty() {
            return;
        }
        ctx.trace.decision(
            "rollback",
            "changes_undone",
            &[
                ("recovered", json!(report.restored.len())),
                ("left", json!(report.kept.len() + report.outside.len())),
            ],
        );
        self.audit(
            "agent_changes_undone",
            &[
                ("user_email", json!(req.user_email)),
                ("changes", json!(report)),
            ],
        );
        ctx.transcript.push(json!({
            "state": AgentState::Rollback.as_str(),
            "undone": report,
        }));
        let note = undone_note(Some(&report), &req.language_hint);
        ctx.final_message = joined(&ctx.final_message, &note);
        if report.needs_review() {
            ctx.state = AgentState::NeedsReview;
        }
        ctx.undone = Some(report);
    }
}

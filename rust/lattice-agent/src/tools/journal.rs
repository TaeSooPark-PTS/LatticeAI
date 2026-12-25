//! What a run changes, kept so that it can be taken back.
//!
//! A [`RunJournal`] travels with the workspace of one run. Every write keeps what the file held
//! before it touches the file, so that a run that fails, is stopped or dies can be undone. The
//! host decides where the journal is stored.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::tools::sandbox::ToolError;

/// For whom a run works, and what it was asked to do.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RunIdentity {
    pub user_email: Option<String>,
    pub workspace_id: Option<String>,
    pub request: String,
    /// The folder of the run, for showing its files by their short names.
    pub root: PathBuf,
}

/// One action that changes something, before it runs.
#[derive(Debug, Clone, PartialEq)]
pub struct ActionNote {
    pub tool: String,
    pub tier: &'static str,
    /// What the desktop showed, for an action on it.
    pub ui: Option<Value>,
}

/// Why the changes of a run are taken back.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UndoReason {
    Failed,
    Cancelled,
    Interrupted,
}

impl UndoReason {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Failed => "failed",
            Self::Cancelled => "cancelled",
            Self::Interrupted => "interrupted",
        }
    }
}

/// What taking a run back came to. Nothing is left to a person when `kept` and `outside` are empty.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct UndoReport {
    /// Files that hold again what they held before the run.
    pub restored: Vec<String>,
    /// Files left alone, because someone else changed them or they could not be written.
    pub kept: Vec<String>,
    /// Actions whose effect is not a file, such as a click.
    pub outside: Vec<String>,
}

impl UndoReport {
    pub fn is_empty(&self) -> bool {
        self.restored.is_empty() && !self.needs_review()
    }

    pub fn needs_review(&self) -> bool {
        !(self.kept.is_empty() && self.outside.is_empty())
    }
}

/// The write itself. It answers whether the file was written.
pub type Write<'a> = &'a mut dyn FnMut() -> Result<bool, ToolError>;

/// The changes of one run. All methods may block.
pub trait RunJournal: std::fmt::Debug + Send + Sync {
    /// The name under which the run is kept.
    fn run_id(&self) -> Option<String> {
        None
    }

    /// Notes an action before it runs. On an error the action must not run.
    fn begin(&self, action: &ActionNote) -> Result<(), ToolError>;

    /// Notes how the action begun last ended.
    fn end(&self, ok: bool, ui: Option<Value>);

    /// Keeps what `path` holds and then writes `intended` to it. Refuses once the run is over.
    fn write(&self, path: &Path, intended: &[u8], write: Write<'_>) -> Result<bool, ToolError>;

    /// The run finished, and its changes stand.
    fn keep(&self);

    /// Takes back everything the run changed and refuses any later write of it.
    fn undo(&self, reason: UndoReason) -> UndoReport;
}

/// Opens a journal for each run.
pub trait JournalBook: std::fmt::Debug + Send + Sync {
    fn open(&self, run: RunIdentity) -> Arc<dyn RunJournal>;
}

/// Whether the effect of a tool lies outside the files it writes, so that it cannot be taken back.
pub fn acts_outside_files(tool: &str) -> bool {
    matches!(
        tool,
        "build_project"
            | "computer_click"
            | "computer_drag"
            | "computer_key"
            | "computer_open_app"
            | "computer_open_url"
            | "computer_type"
            | "deploy_project"
    )
}

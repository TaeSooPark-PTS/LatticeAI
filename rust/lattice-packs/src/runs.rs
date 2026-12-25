//! Runs of packs: progress, cancellation and results that wait to be collected.

use std::collections::{BTreeMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use lattice_plugin_api::types::{
    EffectRequest, EvidenceRef, LogLevel, PackError, PackResult, Proposal, TrustLabel,
};
use serde::Serialize;
use serde_json::Value;

use crate::services::Caller;
use crate::{lock, now_ms};

/// Messages and partial results that one run keeps. Older ones are dropped.
const MOST_KEPT: usize = 200;
/// Finished runs that stay available.
const MOST_FINISHED: usize = 50;

/// An unguessable name.
pub(crate) fn random_id() -> PackResult<String> {
    let mut bytes = [0; 16];
    getrandom::fill(&mut bytes).map_err(|error| PackError::internal(error.to_string()))?;
    Ok(bytes.iter().fold(String::new(), |mut text, byte| {
        text.push(char::from_digit(u32::from(byte >> 4), 16).unwrap_or('0'));
        text.push(char::from_digit(u32::from(byte & 15), 16).unwrap_or('0'));
        text
    }))
}

/// A file that a run made. It lies in the folder of the run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SavedFile {
    pub name: String,
    pub media_type: String,
    pub size: u64,
    pub sha256: String,
    #[serde(skip)]
    pub path: PathBuf,
}

/// Everything a finished run produced.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Finished {
    pub output: Value,
    pub files: Vec<SavedFile>,
    pub proposals: Vec<Proposal>,
    pub effects: Vec<EffectRequest>,
    pub evidence: Vec<EvidenceRef>,
    /// The strictest of everything that the run read.
    #[serde(skip)]
    pub label: TrustLabel,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum State {
    Running,
    Done { result: Box<Finished> },
    Failed { error: PackError },
}

#[derive(Debug, Clone, Default, Serialize)]
struct Told {
    permille: u32,
    message: String,
    log: VecDeque<(LogLevel, String)>,
    events: VecDeque<(String, Value)>,
}

/// One run of one action.
#[derive(Debug)]
pub struct Run {
    pub id: String,
    pub pack: String,
    pub action: String,
    pub caller: Caller,
    pub started_at_ms: u64,
    pub folder: PathBuf,
    cancelled: AtomicBool,
    told: Mutex<Told>,
    state: Mutex<State>,
}

/// What a screen shows about a run.
#[derive(Debug, Clone, Serialize)]
pub struct RunView {
    pub id: String,
    pub pack: String,
    pub action: String,
    pub started_at_ms: u64,
    pub permille: u32,
    pub message: String,
    pub log: Vec<(LogLevel, String)>,
    pub events: Vec<(String, Value)>,
    #[serde(flatten)]
    pub state: State,
}

impl Run {
    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::Release);
    }

    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::Acquire)
    }

    pub fn is_running(&self) -> bool {
        matches!(*lock(&self.state), State::Running)
    }

    pub fn view(&self) -> RunView {
        let told = lock(&self.told).clone();
        RunView {
            id: self.id.clone(),
            pack: self.pack.clone(),
            action: self.action.clone(),
            started_at_ms: self.started_at_ms,
            permille: told.permille,
            message: told.message,
            log: told.log.into(),
            events: told.events.into(),
            state: lock(&self.state).clone(),
        }
    }

    /// A result file by its place in the list.
    pub fn file(&self, index: usize) -> Option<SavedFile> {
        match &*lock(&self.state) {
            State::Done { result } => result.files.get(index).cloned(),
            _ => None,
        }
    }

    /// The result files, and nothing while the run has none.
    pub fn files(&self) -> Vec<SavedFile> {
        match &*lock(&self.state) {
            State::Done { result } => result.files.clone(),
            _ => Vec::new(),
        }
    }

    /// The label of everything that the finished run read.
    pub fn label(&self) -> Option<TrustLabel> {
        match &*lock(&self.state) {
            State::Done { result } => Some(result.label.clone()),
            _ => None,
        }
    }

    pub(crate) fn progress(&self, permille: u32, message: &str) {
        let mut told = lock(&self.told);
        told.permille = permille.min(1_000);
        told.message = short(message);
    }

    pub(crate) fn log(&self, level: LogLevel, message: &str) {
        keep(&mut lock(&self.told).log, (level, short(message)));
    }

    pub(crate) fn event(&self, topic: &str, payload: &Value) {
        keep(
            &mut lock(&self.told).events,
            (short(topic), payload.clone()),
        );
    }

    pub(crate) fn finish(&self, result: PackResult<Finished>) {
        *lock(&self.state) = match result {
            Ok(result) => State::Done {
                result: Box::new(result),
            },
            Err(error) => State::Failed { error },
        };
    }
}

fn short(text: &str) -> String {
    text.chars().take(2_000).collect()
}

fn keep<T>(kept: &mut VecDeque<T>, item: T) {
    if kept.len() == MOST_KEPT {
        kept.pop_front();
    }
    kept.push_back(item);
}

/// The runs of this process.
#[derive(Debug)]
pub struct Runs {
    root: PathBuf,
    all: Mutex<BTreeMap<String, Arc<Run>>>,
}

impl Runs {
    /// Empties the folder: results of an earlier process belong to nobody.
    pub fn open(root: &Path) -> std::io::Result<Self> {
        if root.exists() {
            std::fs::remove_dir_all(root)?;
        }
        std::fs::create_dir_all(root)?;
        Ok(Self {
            root: root.to_path_buf(),
            all: Mutex::default(),
        })
    }

    pub(crate) fn start(&self, pack: &str, action: &str, caller: &Caller) -> PackResult<Arc<Run>> {
        let id = random_id()?;
        let folder = self.root.join(&id);
        std::fs::create_dir(&folder).map_err(|error| PackError::internal(error.to_string()))?;
        let run = Arc::new(Run {
            id: id.clone(),
            pack: pack.into(),
            action: action.into(),
            caller: caller.clone(),
            started_at_ms: now_ms(),
            folder,
            cancelled: AtomicBool::new(false),
            told: Mutex::default(),
            state: Mutex::new(State::Running),
        });
        let mut all = lock(&self.all);
        all.insert(id, Arc::clone(&run));
        let mut finished: Vec<Arc<Run>> = all
            .values()
            .filter(|run| !run.is_running())
            .cloned()
            .collect();
        finished.sort_by_key(|run| run.started_at_ms);
        let extra = finished.len().saturating_sub(MOST_FINISHED);
        for old in finished.iter().take(extra) {
            all.remove(&old.id);
            forget(&old.folder);
        }
        Ok(run)
    }

    /// A run of this person.
    pub fn find(&self, caller: &Caller, id: &str) -> Option<Arc<Run>> {
        lock(&self.all)
            .get(id)
            .filter(|run| run.caller == *caller)
            .cloned()
    }

    /// Runs of this person, newest first.
    pub fn list(&self, caller: &Caller) -> Vec<Arc<Run>> {
        let mut runs: Vec<_> = lock(&self.all)
            .values()
            .filter(|run| run.caller == *caller)
            .cloned()
            .collect();
        runs.sort_by_key(|run| std::cmp::Reverse(run.started_at_ms));
        runs
    }

    /// Drops a finished run with its files.
    pub(crate) fn remove(&self, run: &Run) {
        lock(&self.all).remove(&run.id);
        forget(&run.folder);
    }

    /// Stops the runs of a pack, for example before it is removed.
    pub(crate) fn cancel_pack(&self, pack: &str) {
        for run in lock(&self.all).values().filter(|run| run.pack == pack) {
            run.cancel();
        }
    }
}

fn forget(folder: &Path) {
    if let Err(error) = std::fs::remove_dir_all(folder) {
        tracing::warn!("results of a pack stay in {}: {error}", folder.display());
    }
}

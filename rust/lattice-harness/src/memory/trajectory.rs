use std::collections::{BTreeMap, HashMap, VecDeque};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use lattice_harness_api::eval::{TrajectoryRecord, TrajectorySink};
use lattice_harness_api::ids::RunId;
use lattice_harness_api::{HarnessError, HarnessResult};
use serde_json::Value;

use crate::memory::schema::io_error;
use crate::memory::text::redact_secrets;

pub const TRAJECTORY_DIR: &str = "trajectories";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrajectorySinkConfig {
    pub data_dir: PathBuf,
    pub capacity: usize,
    pub reorder_window: usize,
    pub idle_flush_ms: u64,
    pub flush_timeout_ms: u64,
}

impl TrajectorySinkConfig {
    pub fn new(data_dir: impl Into<PathBuf>) -> Self {
        Self {
            data_dir: data_dir.into(),
            capacity: 4096,
            reorder_window: 1024,
            idle_flush_ms: 50,
            flush_timeout_ms: 10_000,
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct TrajectorySinkStats {
    pub accepted: u64,
    pub written: u64,
    pub dropped: u64,
    pub rejected: u64,
    pub write_errors: u64,
}

#[derive(Default)]
struct State {
    queue: VecDeque<TrajectoryRecord>,
    stats: TrajectorySinkStats,
    paused: bool,
    shutdown: bool,
    flush_requested: u64,
    flush_completed: u64,
    last_error: Option<String>,
    errors_reported: u64,
}

struct Shared {
    state: Mutex<State>,
    wake: Condvar,
    done: Condvar,
    capacity: usize,
}

fn lock(shared: &Shared) -> MutexGuard<'_, State> {
    shared
        .state
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

pub fn trajectory_dir(data_dir: &Path) -> PathBuf {
    data_dir.join(TRAJECTORY_DIR)
}

pub fn file_name_for(run_id: &RunId) -> String {
    let mut name: String = run_id
        .as_str()
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.') {
                c
            } else {
                '_'
            }
        })
        .collect();
    if name.is_empty() || name.chars().all(|c| c == '.') {
        name = format!("run_{}", name.len());
    }
    format!("{name}.jsonl")
}

pub fn trajectory_path(data_dir: &Path, run_id: &RunId) -> PathBuf {
    trajectory_dir(data_dir).join(file_name_for(run_id))
}

pub fn read_trajectory(path: &Path) -> HarnessResult<Vec<TrajectoryRecord>> {
    let text = lattice_vault::files::read_to_string(path).map_err(io_error)?;
    let mut records = Vec::new();
    for (index, line) in text.lines().enumerate() {
        if line.trim().is_empty() {
            continue;
        }
        let record: TrajectoryRecord =
            serde_json::from_str(line).map_err(|error| HarnessError::Storage {
                detail: format!("{} line {}: {error}", path.display(), index + 1),
            })?;
        records.push(record);
    }
    Ok(records)
}

fn redact_value(value: &mut Value) {
    match value {
        Value::String(text) => {
            let redacted = redact_secrets(text);
            if &redacted != text {
                text.replace_range(.., &redacted);
            }
        }
        Value::Array(items) => items.iter_mut().for_each(redact_value),
        Value::Object(map) => map.values_mut().for_each(redact_value),
        _ => {}
    }
}

fn encode(record: &TrajectoryRecord) -> Result<String, String> {
    let mut value = serde_json::to_value(record).map_err(|error| error.to_string())?;
    redact_value(&mut value);
    serde_json::to_string(&value).map_err(|error| error.to_string())
}

#[derive(Default)]
struct RunCursor {
    last_written: Option<u64>,
    pending: BTreeMap<u64, TrajectoryRecord>,
}

impl RunCursor {
    fn load(path: &Path) -> Self {
        let last_written = lattice_vault::files::read(path).ok().and_then(|text| {
            text.split(|byte| *byte == b'\n')
                .filter_map(|line| serde_json::from_slice::<TrajectoryRecord>(line).ok())
                .map(|record| record.sequence)
                .max()
        });
        Self {
            last_written,
            pending: BTreeMap::new(),
        }
    }

    fn take_ready(&mut self, force: bool, window: usize) -> Vec<TrajectoryRecord> {
        let mut ready = Vec::new();
        let drain_all = force || self.pending.len() > window;
        while let Some(sequence) = self.pending.keys().next().copied() {
            let expected = self.last_written.map_or(0, |last| last.saturating_add(1));
            if !drain_all && sequence != expected {
                break;
            }
            if let Some(record) = self.pending.remove(&sequence) {
                self.last_written = Some(sequence);
                ready.push(record);
            }
        }
        ready
    }
}

#[derive(Default)]
struct BatchOutcome {
    written: u64,
    rejected: u64,
    errors: u64,
    last_error: Option<String>,
}

struct Writer {
    dir: PathBuf,
    runs: HashMap<RunId, RunCursor>,
    reorder_window: usize,
}

impl Writer {
    fn has_pending(&self) -> bool {
        self.runs.values().any(|cursor| !cursor.pending.is_empty())
    }

    fn write(&mut self, batch: Vec<TrajectoryRecord>, force: bool) -> BatchOutcome {
        let mut outcome = BatchOutcome::default();
        for record in batch {
            let dir = &self.dir;
            let cursor = self
                .runs
                .entry(record.run_id.clone())
                .or_insert_with(|| RunCursor::load(&dir.join(file_name_for(&record.run_id))));
            let stale = cursor
                .last_written
                .is_some_and(|last| record.sequence <= last);
            if stale || cursor.pending.contains_key(&record.sequence) {
                outcome.rejected += 1;
                continue;
            }
            cursor.pending.insert(record.sequence, record);
        }
        let window = self.reorder_window;
        let mut ready: Vec<(RunId, Vec<TrajectoryRecord>)> = self
            .runs
            .iter_mut()
            .map(|(run_id, cursor)| (run_id.clone(), cursor.take_ready(force, window)))
            .filter(|(_, records)| !records.is_empty())
            .collect();
        ready.sort_by(|left, right| left.0.cmp(&right.0));
        for (run_id, records) in ready {
            let count = records.len() as u64;
            match self.append(&run_id, &records) {
                Ok(()) => outcome.written += count,
                Err(error) => {
                    outcome.errors += count;
                    outcome.last_error = Some(error);
                }
            }
        }
        outcome
    }

    fn append(&self, run_id: &RunId, records: &[TrajectoryRecord]) -> Result<(), String> {
        let mut buffer = String::new();
        for record in records {
            buffer.push_str(&encode(record)?);
            buffer.push('\n');
        }
        fs::create_dir_all(&self.dir).map_err(|error| error.to_string())?;
        let path = self.dir.join(file_name_for(run_id));
        let stored = lattice_vault::files::lines_to_store(&path, &buffer)
            .map_err(|error| error.to_string())?;
        let mut file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&path)
            .map_err(|error| error.to_string())?;
        file.write_all(stored.as_bytes())
            .and_then(|()| file.flush())
            .map_err(|error| error.to_string())
    }
}

fn run_writer(shared: Arc<Shared>, mut writer: Writer, idle: Duration) {
    loop {
        let has_pending = writer.has_pending();
        let mut state = lock(&shared);
        let mut idle_flush = false;
        loop {
            let flush_due = state.flush_requested > state.flush_completed;
            let drainable = !state.paused || flush_due || state.shutdown;
            if drainable && (!state.queue.is_empty() || flush_due || state.shutdown) {
                break;
            }
            let (next, wait) = shared
                .wake
                .wait_timeout(state, idle)
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            state = next;
            if wait.timed_out() && has_pending && !state.paused {
                idle_flush = true;
                break;
            }
        }
        let flush_due = state.flush_requested > state.flush_completed;
        let ticket = state.flush_requested;
        let shutdown = state.shutdown;
        let batch: Vec<TrajectoryRecord> = state.queue.drain(..).collect();
        drop(state);
        let outcome = writer.write(batch, idle_flush || flush_due || shutdown);
        let mut state = lock(&shared);
        state.stats.written += outcome.written;
        state.stats.rejected += outcome.rejected;
        state.stats.write_errors += outcome.errors;
        if outcome.last_error.is_some() {
            state.last_error = outcome.last_error;
        }
        if flush_due {
            state.flush_completed = ticket;
        }
        let finished = shutdown && state.queue.is_empty();
        drop(state);
        shared.done.notify_all();
        if finished {
            break;
        }
    }
}

pub struct JsonlTrajectorySink {
    shared: Arc<Shared>,
    worker: Mutex<Option<JoinHandle<()>>>,
    data_dir: PathBuf,
    flush_timeout: Duration,
}

impl JsonlTrajectorySink {
    pub fn start(config: TrajectorySinkConfig) -> HarnessResult<Self> {
        let dir = trajectory_dir(&config.data_dir);
        fs::create_dir_all(&dir).map_err(io_error)?;
        let shared = Arc::new(Shared {
            state: Mutex::new(State::default()),
            wake: Condvar::new(),
            done: Condvar::new(),
            capacity: config.capacity.max(1),
        });
        let writer = Writer {
            dir,
            runs: HashMap::new(),
            reorder_window: config.reorder_window,
        };
        let idle = Duration::from_millis(config.idle_flush_ms.max(1));
        let thread_shared = Arc::clone(&shared);
        let handle = std::thread::Builder::new()
            .name("lattice-trajectory-writer".to_string())
            .spawn(move || run_writer(thread_shared, writer, idle))
            .map_err(io_error)?;
        Ok(Self {
            shared,
            worker: Mutex::new(Some(handle)),
            data_dir: config.data_dir,
            flush_timeout: Duration::from_millis(config.flush_timeout_ms.max(1)),
        })
    }

    pub fn path_for(&self, run_id: &RunId) -> PathBuf {
        trajectory_path(&self.data_dir, run_id)
    }

    pub fn stats(&self) -> TrajectorySinkStats {
        lock(&self.shared).stats
    }

    pub fn pause(&self) {
        lock(&self.shared).paused = true;
    }

    pub fn resume(&self) {
        lock(&self.shared).paused = false;
        self.shared.wake.notify_all();
    }

    pub fn flush(&self) -> HarnessResult<()> {
        let mut state = lock(&self.shared);
        if state.shutdown {
            return self.report_errors(state);
        }
        state.flush_requested += 1;
        let ticket = state.flush_requested;
        self.shared.wake.notify_all();
        let deadline = Instant::now() + self.flush_timeout;
        while state.flush_completed < ticket {
            let now = Instant::now();
            if now >= deadline {
                return Err(HarnessError::Timeout {
                    operation: "trajectory flush".to_string(),
                    millis: u64::try_from(self.flush_timeout.as_millis()).unwrap_or(u64::MAX),
                });
            }
            let (next, _) = self
                .shared
                .done
                .wait_timeout(state, deadline - now)
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            state = next;
        }
        self.report_errors(state)
    }

    fn report_errors(&self, mut state: MutexGuard<'_, State>) -> HarnessResult<()> {
        if state.stats.write_errors > state.errors_reported {
            state.errors_reported = state.stats.write_errors;
            return Err(HarnessError::Storage {
                detail: state
                    .last_error
                    .clone()
                    .unwrap_or_else(|| "trajectory write failed".to_string()),
            });
        }
        Ok(())
    }

    pub fn close(&self) -> HarnessResult<TrajectorySinkStats> {
        {
            let mut state = lock(&self.shared);
            state.shutdown = true;
        }
        self.shared.wake.notify_all();
        let handle = self
            .worker
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .take();
        if let Some(handle) = handle {
            handle
                .join()
                .map_err(|_| HarnessError::internal("trajectory writer thread panicked"))?;
        }
        let state = lock(&self.shared);
        let stats = state.stats;
        self.report_errors(state).map(|()| stats)
    }
}

impl TrajectorySink for JsonlTrajectorySink {
    fn record(&self, record: TrajectoryRecord) {
        let mut state = lock(&self.shared);
        if state.shutdown {
            state.stats.dropped += 1;
            return;
        }
        if state.queue.len() >= self.shared.capacity {
            state.queue.pop_front();
            state.stats.dropped += 1;
        }
        state.queue.push_back(record);
        state.stats.accepted += 1;
        drop(state);
        self.shared.wake.notify_one();
    }
}

impl Drop for JsonlTrajectorySink {
    fn drop(&mut self) {
        let _ = self.close();
    }
}

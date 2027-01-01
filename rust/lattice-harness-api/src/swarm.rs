//! Shared v16.3 Local Swarm contracts with zero I/O.

use serde::{Deserialize, Serialize};

use crate::adapter::{AdapterId, AdapterSelection, ExecutionTarget};

/// Default maximum number of concurrently executing Swarm workers.
pub const DEFAULT_MAX_WORKERS: u8 = 4;

/// Default maximum number of attempts per Swarm task before failing.
pub const DEFAULT_MAX_ATTEMPTS: u8 = 2;

/// Default per-task timeout in milliseconds (5 minutes).
pub const DEFAULT_TASK_TIMEOUT_MS: u64 = 300_000;

fn default_max_workers() -> u8 {
    DEFAULT_MAX_WORKERS
}

fn default_max_attempts() -> u8 {
    DEFAULT_MAX_ATTEMPTS
}

fn default_task_timeout_ms() -> u64 {
    DEFAULT_TASK_TIMEOUT_MS
}

/// Complete specification submitted to plan or launch a Local Swarm run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SwarmSpec {
    pub team: Vec<TeammateSpec>,
    pub tasks: Vec<SwarmTask>,
    #[serde(default)]
    pub policy: SwarmPolicy,
}

/// One local model choice with worker count and optional add-on selection.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TeammateSpec {
    pub teammate_id: String,
    pub model_id: String,
    pub engine: String,
    pub count: u8,
    #[serde(default)]
    pub adapters: AdapterSelection,
}

impl TeammateSpec {
    /// Projects this teammate into the canonical `ExecutionTarget` shared with the adapter runtime.
    pub fn execution_target(&self) -> ExecutionTarget {
        ExecutionTarget::with_adapters(
            self.model_id.clone(),
            self.engine.clone(),
            self.adapters.clone(),
        )
    }
}

/// One prompt task with optional DAG dependencies and teammate assignment.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SwarmTask {
    pub task_id: String,
    pub title: String,
    pub prompt: String,
    #[serde(default)]
    pub depends_on: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub teammate_id: Option<String>,
}

/// Execution limits for a Local Swarm run.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct SwarmPolicy {
    #[serde(default = "default_max_workers")]
    pub max_workers: u8,
    #[serde(default = "default_max_attempts")]
    pub max_attempts: u8,
    #[serde(default = "default_task_timeout_ms")]
    pub task_timeout_ms: u64,
}

impl Default for SwarmPolicy {
    fn default() -> Self {
        Self {
            max_workers: DEFAULT_MAX_WORKERS,
            max_attempts: DEFAULT_MAX_ATTEMPTS,
            task_timeout_ms: DEFAULT_TASK_TIMEOUT_MS,
        }
    }
}

/// Lifecycle state of an individual Swarm task.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TaskState {
    Queued,
    WaitingModel,
    Running,
    Succeeded,
    Failed,
    Cancelled,
    Blocked,
}

/// Engine-level concurrency mode reported on the live RAM gauge.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Parallelism {
    Slots { count: u16 },
    Serial,
    ServerManaged,
}

/// Budget admission verdict returned by `POST /agents/api/swarm/plan`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Admission {
    Fits,
    Waves { waves: u16 },
    TooLarge { need_bytes: u64, budget_bytes: u64 },
    UnknownSize,
}

/// Structured Swarm task or admission failure reason.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "code", rename_all = "snake_case")]
pub enum SwarmError {
    ModelTooLarge { need_bytes: u64, budget_bytes: u64 },
    LoadFailed { detail: String },
    LoadPreempted,
    ModelUnloaded,
    EngineLost,
    TimedOut,
    NotLocal,
    DependencyFailed { task_id: String },
    AdapterUnavailable { adapter: AdapterId, reason: String },
}

impl SwarmError {
    /// Returns `true` when the scheduler may automatically retry this failure up to `max_attempts`.
    pub const fn is_retryable(&self) -> bool {
        matches!(self, Self::EngineLost | Self::TimedOut)
    }

    /// Returns the task state entered when this error occurs after any automatic action.
    pub const fn resulting_state(&self) -> TaskState {
        match self {
            Self::LoadPreempted => TaskState::Queued,
            Self::EngineLost | Self::TimedOut => TaskState::Failed,
            Self::ModelTooLarge { .. }
            | Self::LoadFailed { .. }
            | Self::ModelUnloaded
            | Self::NotLocal
            | Self::DependencyFailed { .. }
            | Self::AdapterUnavailable { .. } => TaskState::Blocked,
        }
    }
}

/// Memory footprint, lease count, and effective concurrency for one local model.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GaugeModel {
    pub model_id: String,
    pub weight_bytes: Option<u64>,
    pub context_bytes: Option<u64>,
    pub adapter_bytes: Option<u64>,
    pub resident: bool,
    pub leases: u16,
    pub requested_workers: u8,
    pub effective_workers: u8,
    pub parallelism: Parallelism,
}

/// Live local memory residency and planned budget snapshot.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RamGauge {
    pub budget_bytes: u64,
    pub used_bytes: u64,
    pub planned_bytes: u64,
    pub available_bytes: Option<u64>,
    pub models: Vec<GaugeModel>,
}

/// Server-sent event emitted on `GET /agents/api/swarm/runs/{run_id}/events`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum SwarmEvent {
    TaskChanged {
        seq: u64,
        task_id: String,
        state: TaskState,
        attempt: u8,
        error: Option<SwarmError>,
    },
    TaskOutput {
        seq: u64,
        task_id: String,
        attempt: u8,
        chunk: String,
    },
    Gauge {
        seq: u64,
        gauge: RamGauge,
    },
    RunFinished {
        seq: u64,
        succeeded: u16,
        failed: u16,
        cancelled: u16,
    },
}

impl SwarmEvent {
    /// Returns the per-run monotonic sequence number for gap detection.
    pub const fn seq(&self) -> u64 {
        match self {
            Self::TaskChanged { seq, .. }
            | Self::TaskOutput { seq, .. }
            | Self::Gauge { seq, .. }
            | Self::RunFinished { seq, .. } => *seq,
        }
    }
}

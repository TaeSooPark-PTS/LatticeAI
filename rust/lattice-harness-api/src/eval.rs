use serde::{Deserialize, Serialize};

use crate::computer::ComputerStepReport;
use crate::ids::{ModelId, RunId};
use crate::modality::Modality;
use crate::model::{RoutingDecision, TokenUsage, ToolCallingMode};
use crate::tool::{BreakerAction, ToolStatus, Verdict};
use crate::{BoxFuture, HarnessResult};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RunStatus {
    Succeeded,
    Failed,
    NeedsReview,
    Aborted,
    Cancelled,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum TrajectoryEvent {
    RunStarted {
        task: String,
    },
    Routed {
        decision: RoutingDecision,
    },
    PromptAssembled {
        prefix_hash: String,
        total_tokens: u32,
        stable_prefix_messages: usize,
        dropped_history_messages: usize,
    },
    ModelCall {
        model: ModelId,
        mode: ToolCallingMode,
        usage: TokenUsage,
        latency_ms: u64,
        repairs: Vec<String>,
        parsed: bool,
    },
    ToolCall {
        tool: String,
        status: ToolStatus,
        duration_ms: u64,
        truncated: bool,
        wave: u32,
    },
    PolicyDecision {
        action: String,
        decision: String,
        rule: String,
    },
    Breaker {
        signature: String,
        failures: u32,
        action: BreakerAction,
    },
    Verification {
        verdict: Verdict,
        reasons: Vec<String>,
    },
    Compaction {
        tokens_before: u32,
        tokens_after: u32,
    },
    ComputerStep {
        report: ComputerStepReport,
    },
    ModalityCall {
        modality: Modality,
        model: String,
        provider: String,
        latency_ms: u64,
        verdict: Verdict,
        reasons: Vec<String>,
    },
    RunFinished {
        status: RunStatus,
        steps: u32,
        cost_usd: f64,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TrajectoryRecord {
    pub run_id: RunId,
    pub sequence: u64,
    pub at_ms: u64,
    pub event: TrajectoryEvent,
}

pub trait TrajectorySink: Send + Sync {
    fn record(&self, record: TrajectoryRecord);
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "metric", rename_all = "snake_case")]
pub enum EvalMetric {
    RagRecallAtK { k: u32 },
    ToolCallAccuracy,
    CodeExecPassRate,
    ComputerUseSuccessRate,
    CostPerSuccess,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct MetricValue {
    pub metric: EvalMetric,
    pub value: f64,
    pub samples: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Comparison {
    AtLeast,
    AtMost,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct GateThreshold {
    pub metric: EvalMetric,
    pub comparison: Comparison,
    pub threshold: f64,
    pub min_samples: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GateOutcome {
    pub threshold: GateThreshold,
    pub observed: Option<MetricValue>,
    pub passed: bool,
    pub reason: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EvalGateReport {
    pub passed: bool,
    pub outcomes: Vec<GateOutcome>,
}

pub trait EvalRunner: Send + Sync {
    fn run<'a>(&'a self, suite: &'a str) -> BoxFuture<'a, HarnessResult<Vec<MetricValue>>>;
}

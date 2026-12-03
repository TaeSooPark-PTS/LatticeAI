use std::sync::Arc;

use lattice_harness_api::context::{ContextCompactor, TokenCounter};
use lattice_harness_api::eval::{RunStatus, TrajectorySink};
use lattice_harness_api::ids::{ModelId, RunId, SessionId};
use lattice_harness_api::memory::MemoryStore;
use lattice_harness_api::model::{ChatMessage, ModelRouter, SlotManager, TaskKind, TokenUsage};
use lattice_harness_api::retrieval::{CodeGraph, Retriever};
use lattice_harness_api::security::{ApprovalBroker, AutonomyMode, PolicyEngine, ProcessRole};
use lattice_harness_api::tool::{
    OutputSpool, ToolRegistry, ToolReport, VerificationReport, Verifier,
};

use crate::breaker::BreakerConfig;
use crate::context::HeuristicTokenCounter;
use crate::scheduler::SchedulerConfig;

#[derive(Debug, Clone, PartialEq)]
pub struct OrchestratorConfig {
    pub max_steps: u32,
    pub max_tool_calls_per_step: usize,
    pub tool_search_limit: usize,
    pub retrieval_top_k: usize,
    pub memory_top_k: usize,
    pub repo_map_tokens: u32,
    pub reserved_output: u32,
    pub generation_timeout_ms: u64,
    pub escalation_step: u32,
    pub verify: bool,
    pub allow_cloud: bool,
    pub autonomy: AutonomyMode,
    pub actor: ProcessRole,
    pub system_prompt: String,
    pub breaker: BreakerConfig,
    pub scheduler: SchedulerConfig,
}

impl Default for OrchestratorConfig {
    fn default() -> Self {
        Self {
            max_steps: 24,
            max_tool_calls_per_step: 8,
            tool_search_limit: 8,
            retrieval_top_k: 8,
            memory_top_k: 6,
            repo_map_tokens: 1024,
            reserved_output: 1024,
            generation_timeout_ms: 120_000,
            escalation_step: 2,
            verify: true,
            allow_cloud: false,
            autonomy: AutonomyMode::Strict,
            actor: ProcessRole::Orchestrator,
            system_prompt: "You are a local-first assistant. Use the available tools to complete the task, \
                            ground every claim in tool results, and say so plainly when something cannot be done."
                .to_string(),
            breaker: BreakerConfig::default(),
            scheduler: SchedulerConfig::default(),
        }
    }
}

#[derive(Clone)]
pub struct OrchestratorDeps {
    pub router: Arc<dyn ModelRouter>,
    pub tools: Arc<dyn ToolRegistry>,
    pub policy: Arc<dyn PolicyEngine>,
    pub counter: Arc<dyn TokenCounter>,
    pub approvals: Option<Arc<dyn ApprovalBroker>>,
    pub retriever: Option<Arc<dyn Retriever>>,
    pub code_graph: Option<Arc<dyn CodeGraph>>,
    pub memory: Option<Arc<dyn MemoryStore>>,
    pub verifier: Option<Arc<dyn Verifier>>,
    pub compactor: Option<Arc<dyn ContextCompactor>>,
    pub slots: Option<Arc<dyn SlotManager>>,
    pub spool: Option<Arc<dyn OutputSpool>>,
    pub trajectory: Option<Arc<dyn TrajectorySink>>,
}

impl OrchestratorDeps {
    pub fn new(
        router: Arc<dyn ModelRouter>,
        tools: Arc<dyn ToolRegistry>,
        policy: Arc<dyn PolicyEngine>,
    ) -> Self {
        Self {
            router,
            tools,
            policy,
            counter: Arc::new(HeuristicTokenCounter),
            approvals: None,
            retriever: None,
            code_graph: None,
            memory: None,
            verifier: None,
            compactor: None,
            slots: None,
            spool: None,
            trajectory: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct TaskRequest {
    pub run_id: RunId,
    pub session: Option<SessionId>,
    pub task: String,
    pub task_kind: TaskKind,
    pub workspace_root: Option<String>,
    pub workspace_id: Option<String>,
    pub viewer: Option<String>,
    pub history: Vec<ChatMessage>,
    pub focus_files: Vec<String>,
    pub sensitive: bool,
}

impl TaskRequest {
    pub fn new(run_id: RunId, task: impl Into<String>) -> Self {
        Self {
            run_id,
            session: None,
            task: task.into(),
            task_kind: TaskKind::Execute,
            workspace_root: None,
            workspace_id: None,
            viewer: None,
            history: Vec::new(),
            focus_files: Vec::new(),
            sensitive: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct RunOutcome {
    pub run_id: RunId,
    pub status: RunStatus,
    pub answer: String,
    pub steps: u32,
    pub model_calls: u32,
    pub tool_reports: Vec<ToolReport>,
    pub usage: TokenUsage,
    pub cost_usd: f64,
    pub models_used: Vec<ModelId>,
    pub verification: Option<VerificationReport>,
    pub stop_reason: Option<String>,
    pub duration_ms: u64,
}

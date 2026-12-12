use std::collections::BTreeMap;
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::ids::{HandleId, NodeId, RunId, ToolCallId};
use crate::model::ToolSpec;
use crate::security::{ProcessRole, RiskLevel};
use crate::{BoxFuture, HarnessError, HarnessResult};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SideEffect {
    None,
    WorkspaceWrite,
    ExternalWrite,
    ProcessExec,
    UiInput,
    NetworkRead,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ToolDescriptor {
    pub name: String,
    pub summary: String,
    pub parameters: Value,
    pub risk: RiskLevel,
    pub side_effect: SideEffect,
    pub idempotent: bool,
    pub parallel_safe: bool,
    pub timeout_ms: u64,
    pub max_output_tokens: u32,
    pub owner: ProcessRole,
    pub tags: Vec<String>,
}

impl ToolDescriptor {
    pub fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: self.name.clone(),
            description: self.summary.clone(),
            parameters: self.parameters.clone(),
        }
    }

    pub fn is_read_only(&self) -> bool {
        self.side_effect.is_read_only()
            && matches!(self.risk, RiskLevel::ReadOnly | RiskLevel::External)
    }

    pub fn projection(&self, surface: ToolSurface) -> SurfaceProjection {
        SurfaceProjection {
            surface,
            name: self.name.clone(),
            read_only: self.is_read_only(),
            side_effect: self.side_effect,
            requires_approval: matches!(
                self.risk,
                RiskLevel::Mutation | RiskLevel::Destructive | RiskLevel::Exec
            ) || self.side_effect == SideEffect::ExternalWrite,
            open_world: self.side_effect.is_open_world(),
        }
    }
}

impl SideEffect {
    pub fn is_read_only(self) -> bool {
        matches!(self, SideEffect::None | SideEffect::NetworkRead)
    }

    pub fn is_open_world(self) -> bool {
        matches!(self, SideEffect::NetworkRead | SideEffect::ExternalWrite)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolSurface {
    AgentLoop,
    Harness,
    Mcp,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SurfaceProjection {
    pub surface: ToolSurface,
    pub name: String,
    pub read_only: bool,
    pub side_effect: SideEffect,
    pub requires_approval: bool,
    pub open_world: bool,
}

impl SurfaceProjection {
    pub fn mcp_annotations(&self) -> Value {
        serde_json::json!({
            "readOnlyHint": self.read_only,
            "destructiveHint": !self.read_only,
            "idempotentHint": self.read_only,
            "openWorldHint": self.open_world,
        })
    }

    pub fn grants_more_than(&self, other: &SurfaceProjection) -> bool {
        (other.read_only && !self.read_only) || (other.requires_approval && !self.requires_approval)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ToolInvocation {
    pub call_id: ToolCallId,
    pub tool: String,
    pub arguments: Value,
    pub run_id: RunId,
    pub node_id: Option<NodeId>,
    pub workspace_root: Option<String>,
    pub deadline_ms: u64,
    pub attempt: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OutputHandle {
    pub id: HandleId,
    pub path: String,
    pub bytes: u64,
    pub sha256: String,
    pub media_type: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ToolOutput {
    pub call_id: ToolCallId,
    pub content: String,
    pub structured: Option<Value>,
    pub handles: Vec<OutputHandle>,
    pub truncated: bool,
    pub original_bytes: u64,
    pub duration_ms: u64,
}

impl ToolOutput {
    pub fn text(call_id: ToolCallId, content: impl Into<String>) -> Self {
        let content = content.into();
        let original_bytes = content.len() as u64;
        Self {
            call_id,
            content,
            structured: None,
            handles: Vec::new(),
            truncated: false,
            original_bytes,
            duration_ms: 0,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolStatus {
    Ok,
    Failed,
    Denied,
    TimedOut,
    Skipped,
    Cancelled,
    Staged,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct FailureSignature {
    pub scope: String,
    pub digest: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BreakerAction {
    Continue,
    SwitchStrategy,
    Escalate,
    Abort,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ToolReport {
    pub invocation: ToolInvocation,
    pub status: ToolStatus,
    pub output: Option<ToolOutput>,
    pub error: Option<HarnessError>,
    pub signature: Option<FailureSignature>,
}

impl ToolReport {
    pub fn is_ok(&self) -> bool {
        self.status == ToolStatus::Ok
    }

    pub fn observation(&self) -> String {
        match (&self.output, &self.error) {
            (Some(output), _) if self.status == ToolStatus::Ok => output.content.clone(),
            (_, Some(error)) => format!("ERROR: {error}"),
            (Some(output), None) => output.content.clone(),
            (None, None) => format!("ERROR: tool ended with status {:?}", self.status),
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResourceClaim {
    pub reads: Vec<String>,
    pub writes: Vec<String>,
}

pub trait Tool: Send + Sync {
    fn descriptor(&self) -> ToolDescriptor;
    fn claims(&self, arguments: &Value) -> ResourceClaim;
    fn invoke<'a>(&'a self, invocation: ToolInvocation)
        -> BoxFuture<'a, HarnessResult<ToolOutput>>;
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ToolMatch {
    pub descriptor: ToolDescriptor,
    pub score: f32,
}

pub trait ToolRegistry: Send + Sync {
    fn pinned(&self) -> Vec<ToolDescriptor>;
    fn search<'a>(
        &'a self,
        query: &'a str,
        limit: usize,
    ) -> BoxFuture<'a, HarnessResult<Vec<ToolMatch>>>;
    fn resolve(&self, name: &str) -> Option<Arc<dyn Tool>>;
}

pub trait OutputSpool: Send + Sync {
    fn persist<'a>(
        &'a self,
        run_id: &'a RunId,
        call_id: &'a ToolCallId,
        content: &'a str,
    ) -> BoxFuture<'a, HarnessResult<OutputHandle>>;
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "from", rename_all = "snake_case")]
pub enum ArgBinding {
    Literal { value: Value },
    Node { node: NodeId, pointer: String },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DagNode {
    pub id: NodeId,
    pub call_id: ToolCallId,
    pub tool: String,
    pub arguments: Value,
    pub bindings: BTreeMap<String, ArgBinding>,
    pub depends_on: Vec<NodeId>,
    pub optional: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ToolDag {
    pub nodes: Vec<DagNode>,
    pub workspace_root: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NodeReport {
    pub node: NodeId,
    pub wave: u32,
    pub report: ToolReport,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DagReport {
    pub nodes: Vec<NodeReport>,
    pub waves: u32,
    pub wall_ms: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Verdict {
    Pass,
    Fail,
    NeedsReview,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VerificationRequest {
    pub run_id: RunId,
    pub goal: String,
    pub claim: String,
    pub evidence: Vec<String>,
    pub artifacts: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct VerificationReport {
    pub verdict: Verdict,
    pub reasons: Vec<String>,
    pub checked: Vec<String>,
    pub confidence: f32,
}

pub trait Verifier: Send + Sync {
    fn verify<'a>(
        &'a self,
        request: VerificationRequest,
    ) -> BoxFuture<'a, HarnessResult<VerificationReport>>;
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SubAgentBrief {
    pub parent_run: RunId,
    pub objective: String,
    pub tool_allowlist: Vec<String>,
    pub token_budget: u32,
    pub step_budget: u32,
    pub workspace_root: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SubAgentReport {
    pub summary: String,
    pub handles: Vec<OutputHandle>,
    pub tokens_used: u64,
    pub steps: u32,
    pub success: bool,
}

pub trait SubAgentSpawner: Send + Sync {
    fn spawn<'a>(&'a self, brief: SubAgentBrief) -> BoxFuture<'a, HarnessResult<SubAgentReport>>;
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BranchSpec {
    pub run_id: RunId,
    pub base_root: String,
    pub candidates: u32,
    pub label: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BranchHandle {
    pub id: String,
    pub path: String,
    pub base_root: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BranchScore {
    pub branch: BranchHandle,
    pub score: f32,
    pub passed: bool,
    pub notes: String,
}

pub trait WorkspaceBrancher: Send + Sync {
    fn fork<'a>(&'a self, spec: BranchSpec) -> BoxFuture<'a, HarnessResult<Vec<BranchHandle>>>;
    fn adopt<'a>(&'a self, winner: &'a BranchHandle) -> BoxFuture<'a, HarnessResult<()>>;
    fn discard<'a>(&'a self, branches: Vec<BranchHandle>) -> BoxFuture<'a, HarnessResult<()>>;
}

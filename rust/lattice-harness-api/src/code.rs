use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::ids::{RunId, SnapshotId};
use crate::sandbox::{SandboxIsolation, SandboxViolation};
use crate::security::NetworkPolicy;
use crate::tool::OutputHandle;
use crate::{BoxFuture, HarnessResult};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Patch {
    SearchReplace {
        path: String,
        search: String,
        replace: String,
        expected_occurrences: u32,
    },
    UnifiedDiff {
        diff: String,
    },
    CreateFile {
        path: String,
        content: String,
    },
    DeleteFile {
        path: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PatchSet {
    pub run_id: RunId,
    pub root: String,
    pub description: String,
    pub patches: Vec<Patch>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PatchOutcome {
    pub snapshot: SnapshotId,
    pub files_changed: Vec<String>,
    pub hunks_applied: u32,
}

pub trait PatchApplier: Send + Sync {
    fn snapshot<'a>(
        &'a self,
        run_id: &'a RunId,
        root: &'a str,
        paths: Vec<String>,
    ) -> BoxFuture<'a, HarnessResult<SnapshotId>>;
    fn apply<'a>(&'a self, set: PatchSet) -> BoxFuture<'a, HarnessResult<PatchOutcome>>;
    fn rollback<'a>(&'a self, snapshot: &'a SnapshotId) -> BoxFuture<'a, HarnessResult<()>>;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Severity {
    Error,
    Warning,
    Info,
    Hint,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GateKind {
    Syntax,
    Lint,
    TypeCheck,
    Lsp,
    Policy,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Diagnostic {
    pub gate: GateKind,
    pub severity: Severity,
    pub file: String,
    pub line: u32,
    pub column: u32,
    pub code: String,
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GateReport {
    pub passed: bool,
    pub diagnostics: Vec<Diagnostic>,
    pub gates_run: Vec<GateKind>,
    pub skipped: Vec<String>,
    pub duration_ms: u64,
}

pub trait StaticGate: Send + Sync {
    fn check<'a>(
        &'a self,
        root: &'a str,
        files: Vec<String>,
    ) -> BoxFuture<'a, HarnessResult<GateReport>>;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResourceLimits {
    pub cpu_seconds: u32,
    pub memory_mb: u32,
    pub wall_ms: u64,
    pub max_processes: u32,
    pub max_output_bytes: u64,
    pub max_file_bytes: u64,
}

impl Default for ResourceLimits {
    fn default() -> Self {
        Self {
            cpu_seconds: 30,
            memory_mb: 2048,
            wall_ms: 60_000,
            max_processes: 32,
            max_output_bytes: 1_048_576,
            max_file_bytes: 67_108_864,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SandboxKind {
    Seatbelt,
    Virtualization,
    Container,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SandboxProfile {
    pub kind: SandboxKind,
    pub read_roots: Vec<String>,
    pub write_roots: Vec<String>,
    pub network: NetworkPolicy,
    pub limits: ResourceLimits,
    pub env: BTreeMap<String, String>,
    pub allow_subprocess: bool,
}

impl SandboxProfile {
    pub fn workspace_default(workspace_root: impl Into<String>) -> Self {
        let root = workspace_root.into();
        Self {
            kind: SandboxKind::Seatbelt,
            read_roots: vec![root.clone()],
            write_roots: vec![root],
            network: NetworkPolicy::DenyAll,
            limits: ResourceLimits::default(),
            env: BTreeMap::new(),
            allow_subprocess: true,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExecRequest {
    pub run_id: RunId,
    pub program: String,
    pub args: Vec<String>,
    pub cwd: String,
    pub stdin: Option<String>,
    pub profile: SandboxProfile,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StackFrame {
    pub file: String,
    pub line: u32,
    pub function: String,
    pub in_workspace: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExecFailure {
    pub language: String,
    pub error_type: String,
    pub message: String,
    pub frames: Vec<StackFrame>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExecResult {
    pub exit_code: i32,
    pub signal: Option<i32>,
    pub stdout: String,
    pub stderr: String,
    pub stdout_handle: Option<OutputHandle>,
    pub stderr_handle: Option<OutputHandle>,
    pub timed_out: bool,
    pub memory_exceeded: bool,
    pub wall_ms: u64,
    pub failure: Option<ExecFailure>,
    pub sandbox_violations: Vec<String>,
    #[serde(default)]
    pub isolation: SandboxIsolation,
    #[serde(default)]
    pub diagnostics: Vec<SandboxViolation>,
}

impl ExecResult {
    pub fn succeeded(&self) -> bool {
        self.exit_code == 0 && !self.timed_out && !self.memory_exceeded
    }
}

pub trait SandboxExecutor: Send + Sync {
    fn execute<'a>(&'a self, request: ExecRequest) -> BoxFuture<'a, HarnessResult<ExecResult>>;

    fn isolation(&self, _profile: &SandboxProfile) -> SandboxIsolation {
        SandboxIsolation::default()
    }
}

pub trait StackTraceExtractor: Send + Sync {
    fn extract(&self, stderr: &str, workspace_root: &str) -> Option<ExecFailure>;
}

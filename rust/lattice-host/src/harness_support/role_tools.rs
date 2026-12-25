use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Arc;
use std::time::Duration;

use lattice_agent::tools::authorize::check_organization;
use lattice_agent::tools::CallScope;
use lattice_base::runtime::now_ms;
use lattice_harness_api::computer::{ComputerStep, ComputerStepReport, InputEvent, PostCondition};
use lattice_harness_api::security::{AutonomyMode, ProcessRole, RiskLevel};
use lattice_harness_api::tool::{
    ResourceClaim, SideEffect, Tool, ToolDescriptor, ToolInvocation, ToolOutput,
};
use lattice_harness_api::{BoxFuture, HarnessError, HarnessResult};
use lattice_ipc::IpcClient;
use serde_json::{json, Value};

use crate::harness_support::native::render_value;

pub const SANDBOX_EXEC: &str = "sandbox_exec";
pub const APPLY_PATCH: &str = "apply_patch";
pub const COMPUTER_STEP: &str = "computer_step";

pub const METHOD_SANDBOX_EXEC: &str = "sandbox.exec";
pub const METHOD_PATCH_APPLY: &str = "patch.apply";
pub const METHOD_COMPUTER_STEP: &str = "computer.step";

const EXEC_TIMEOUT_MS: u64 = 120_000;
const PATCH_TIMEOUT_MS: u64 = 90_000;
const STEP_TIMEOUT_MS: u64 = 30_000;

pub fn autonomy_label(autonomy: AutonomyMode) -> &'static str {
    match autonomy {
        AutonomyMode::Strict => "strict",
        AutonomyMode::Trusted => "trusted",
        AutonomyMode::Bypass => "bypass",
    }
}

fn remaining(invocation: &ToolInvocation, fallback_ms: u64) -> Duration {
    let now = now_ms();
    let millis = if invocation.deadline_ms > now {
        invocation.deadline_ms - now
    } else {
        fallback_ms
    };
    Duration::from_millis(millis.max(1))
}

fn string_list(value: Option<&Value>) -> Vec<String> {
    value
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .map(|item| match item {
                    Value::String(text) => text.clone(),
                    other => other.to_string(),
                })
                .collect()
        })
        .unwrap_or_default()
}

fn output(invocation: &ToolInvocation, value: Value) -> ToolOutput {
    let mut output = ToolOutput::text(invocation.call_id.clone(), render_value(&value));
    output.structured = Some(value);
    output
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RoleToolKind {
    SandboxExec,
    ApplyPatch,
    ComputerStep,
}

pub struct RoleTool {
    kind: RoleToolKind,
    client: Arc<IpcClient>,
    workspace_root: String,
    autonomy: AutonomyMode,
    scope: CallScope,
    role: String,
    steps: AtomicU32,
}

impl RoleTool {
    pub fn new(
        kind: RoleToolKind,
        client: Arc<IpcClient>,
        workspace_root: impl Into<String>,
        autonomy: AutonomyMode,
    ) -> Self {
        Self {
            kind,
            client,
            workspace_root: workspace_root.into(),
            autonomy,
            scope: CallScope::default(),
            role: "user".into(),
            steps: AtomicU32::new(0),
        }
    }

    /// Names the person for whom this tool works.
    pub fn on_behalf_of(mut self, scope: CallScope, role: Option<String>) -> Self {
        self.scope = scope;
        if let Some(role) = role {
            self.role = role;
        }
        self
    }

    pub fn name(kind: RoleToolKind) -> &'static str {
        match kind {
            RoleToolKind::SandboxExec => SANDBOX_EXEC,
            RoleToolKind::ApplyPatch => APPLY_PATCH,
            RoleToolKind::ComputerStep => COMPUTER_STEP,
        }
    }

    fn root_for(&self, invocation: &ToolInvocation) -> String {
        invocation
            .workspace_root
            .clone()
            .unwrap_or_else(|| self.workspace_root.clone())
    }

    fn request(&self, invocation: &ToolInvocation) -> HarnessResult<(&'static str, u64, Value)> {
        let args = &invocation.arguments;
        let root = self.root_for(invocation);
        let autonomy = autonomy_label(self.autonomy);
        match self.kind {
            RoleToolKind::SandboxExec => {
                let program = args
                    .get("program")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|program| !program.is_empty())
                    .ok_or_else(|| HarnessError::invalid("sandbox_exec needs a program"))?;
                Ok((
                    METHOD_SANDBOX_EXEC,
                    EXEC_TIMEOUT_MS,
                    json!({
                        "run_id": invocation.run_id,
                        "program": program,
                        "args": string_list(args.get("args")),
                        "cwd": args.get("cwd").and_then(Value::as_str).unwrap_or("."),
                        "stdin": args.get("stdin").and_then(Value::as_str),
                        "workspace_root": root,
                        "autonomy": autonomy,
                    }),
                ))
            }
            RoleToolKind::ApplyPatch => {
                let patches = args
                    .get("patches")
                    .filter(|patches| patches.as_array().is_some_and(|items| !items.is_empty()))
                    .cloned()
                    .ok_or_else(|| HarnessError::invalid("apply_patch needs at least one patch"))?;
                Ok((
                    METHOD_PATCH_APPLY,
                    PATCH_TIMEOUT_MS,
                    json!({
                        "patch_set": {
                            "run_id": invocation.run_id,
                            "root": root,
                            "description": args.get("description").and_then(Value::as_str).unwrap_or(""),
                            "patches": patches,
                        },
                        "autonomy": autonomy,
                    }),
                ))
            }
            RoleToolKind::ComputerStep => {
                let event: InputEvent =
                    serde_json::from_value(args.get("event").cloned().unwrap_or(Value::Null))
                        .map_err(|error| {
                            HarnessError::invalid(format!("computer_step event: {error}"))
                        })?;
                let post: PostCondition = match args.get("post") {
                    Some(post) if !post.is_null() => {
                        serde_json::from_value(post.clone()).map_err(|error| {
                            HarnessError::invalid(format!("computer_step post: {error}"))
                        })?
                    }
                    _ => PostCondition::Unchecked,
                };
                let step = ComputerStep {
                    index: self.steps.fetch_add(1, Ordering::SeqCst),
                    intent: args
                        .get("intent")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_string(),
                    event,
                    post,
                    timeout_ms: args
                        .get("timeout_ms")
                        .and_then(Value::as_u64)
                        .unwrap_or(2_000),
                };
                Ok((
                    METHOD_COMPUTER_STEP,
                    STEP_TIMEOUT_MS,
                    json!({"run_id": invocation.run_id, "step": step, "autonomy": autonomy}),
                ))
            }
        }
    }

    fn interpret(&self, invocation: &ToolInvocation, reply: Value) -> HarnessResult<ToolOutput> {
        match self.kind {
            RoleToolKind::ComputerStep => {
                let report: ComputerStepReport = serde_json::from_value(reply.clone())
                    .map_err(|error| HarnessError::ipc(format!("computer step reply: {error}")))?;
                if let Some(blocked) = &report.blocked {
                    return Err(HarnessError::denied(COMPUTER_STEP, blocked.clone()));
                }
                Ok(output(invocation, reply))
            }
            RoleToolKind::ApplyPatch => {
                if reply.get("applied") == Some(&Value::Bool(true)) {
                    Ok(output(invocation, reply))
                } else {
                    Err(HarnessError::tool(
                        APPLY_PATCH,
                        format!("patch rolled back: {}", render_value(&reply)),
                        false,
                    ))
                }
            }
            RoleToolKind::SandboxExec => Ok(output(invocation, reply)),
        }
    }
}

impl Tool for RoleTool {
    fn descriptor(&self) -> ToolDescriptor {
        let (summary, parameters, risk, side_effect, owner) = match self.kind {
            RoleToolKind::SandboxExec => (
                "Run a program inside the platform sandbox (Seatbelt, bubblewrap+seccomp, or Job Object+AppContainer; no network, workspace-only writes).",
                json!({"type": "object", "properties": {
                    "program": {"type": "string"},
                    "args": {"type": "array", "items": {"type": "string"}},
                    "cwd": {"type": "string"},
                    "stdin": {"type": "string"}
                }, "required": ["program"]}),
                RiskLevel::Exec,
                SideEffect::ProcessExec,
                ProcessRole::CodeSandboxWorker,
            ),
            RoleToolKind::ApplyPatch => (
                "Apply a patch set with a snapshot, a static gate, and rollback on failure.",
                json!({"type": "object", "properties": {
                    "description": {"type": "string"},
                    "patches": {"type": "array", "items": {"type": "object"}}
                }, "required": ["patches"]}),
                RiskLevel::Mutation,
                SideEffect::WorkspaceWrite,
                ProcessRole::CodeSandboxWorker,
            ),
            RoleToolKind::ComputerStep => (
                "Perform one verified desktop input step (kill switch, secure-field and app guards).",
                json!({"type": "object", "properties": {
                    "intent": {"type": "string"},
                    "event": {"type": "object"},
                    "post": {"type": "object"},
                    "timeout_ms": {"type": "integer"}
                }, "required": ["event"]}),
                RiskLevel::External,
                SideEffect::UiInput,
                ProcessRole::ComputerUseAgent,
            ),
        };
        ToolDescriptor {
            name: Self::name(self.kind).to_string(),
            summary: summary.to_string(),
            parameters,
            risk,
            side_effect,
            idempotent: false,
            parallel_safe: false,
            timeout_ms: match self.kind {
                RoleToolKind::SandboxExec => EXEC_TIMEOUT_MS,
                RoleToolKind::ApplyPatch => PATCH_TIMEOUT_MS,
                RoleToolKind::ComputerStep => STEP_TIMEOUT_MS,
            },
            max_output_tokens: 2_048,
            owner,
            tags: vec!["harness".to_string()],
        }
    }

    fn claims(&self, arguments: &Value) -> ResourceClaim {
        let mut claim = ResourceClaim::default();
        match self.kind {
            RoleToolKind::ApplyPatch => {
                for patch in arguments
                    .get("patches")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                {
                    if let Some(path) = patch.get("path").and_then(Value::as_str) {
                        claim
                            .writes
                            .push(format!("{}/{}", self.workspace_root, path));
                    }
                }
                if claim.writes.is_empty() {
                    claim.writes.push(self.workspace_root.clone());
                }
            }
            RoleToolKind::SandboxExec => claim.writes.push(self.workspace_root.clone()),
            RoleToolKind::ComputerStep => claim.writes.push("desktop".to_string()),
        }
        claim
    }

    fn invoke<'a>(
        &'a self,
        invocation: ToolInvocation,
    ) -> BoxFuture<'a, HarnessResult<ToolOutput>> {
        Box::pin(async move {
            let name = Self::name(self.kind);
            check_organization(name, &self.scope, &self.role)
                .await
                .map_err(|error| HarnessError::denied(name, error.message))?;
            let (method, fallback, payload) = self.request(&invocation)?;
            let reply = self
                .client
                .request(
                    method,
                    Some(invocation.run_id.clone()),
                    remaining(&invocation, fallback),
                    payload,
                )
                .await?;
            self.interpret(&invocation, reply)
        })
    }
}

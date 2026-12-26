use std::collections::BTreeSet;
use std::fmt;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::ids::{ModelId, RunId};
use crate::{BoxFuture, HarnessError, HarnessResult};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProcessRole {
    Ui,
    Orchestrator,
    RagMemoryWorker,
    CodeSandboxWorker,
    ComputerUseAgent,
    ModelBackend,
}

impl ProcessRole {
    pub const ALL: [ProcessRole; 6] = [
        ProcessRole::Ui,
        ProcessRole::Orchestrator,
        ProcessRole::RagMemoryWorker,
        ProcessRole::CodeSandboxWorker,
        ProcessRole::ComputerUseAgent,
        ProcessRole::ModelBackend,
    ];

    pub fn slug(self) -> &'static str {
        match self {
            ProcessRole::Ui => "ui",
            ProcessRole::Orchestrator => "orchestrator",
            ProcessRole::RagMemoryWorker => "rag_memory_worker",
            ProcessRole::CodeSandboxWorker => "code_sandbox_worker",
            ProcessRole::ComputerUseAgent => "computer_use_agent",
            ProcessRole::ModelBackend => "model_backend",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Capability {
    ModelInference,
    CloudEgress,
    KnowledgeRead,
    KnowledgeWrite,
    MemoryRead,
    MemoryWrite,
    WorkspaceRead,
    WorkspaceWrite,
    CodeExecute,
    NetworkFetch,
    UiInspect,
    ScreenCapture,
    InputInject,
    SecretRead,
    ProcessSpawn,
    IpcServe,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TccPermission {
    Accessibility,
    ScreenRecording,
    InputMonitoring,
    AutomationAppleEvents,
    FullDiskAccess,
    Microphone,
    Camera,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "mode", rename_all = "snake_case")]
pub enum NetworkPolicy {
    DenyAll,
    LoopbackOnly,
    Allowlist { hosts: Vec<String> },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PrivilegeManifest {
    pub role: ProcessRole,
    pub capabilities: BTreeSet<Capability>,
    pub tcc: BTreeSet<TccPermission>,
    pub may_call: BTreeSet<ProcessRole>,
    pub network: NetworkPolicy,
    pub fs_read_roots: Vec<String>,
    pub fs_write_roots: Vec<String>,
}

impl PrivilegeManifest {
    pub fn allows(&self, capability: Capability) -> bool {
        self.capabilities.contains(&capability)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SensitiveSurface {
    SecureTextField,
    KeychainItem,
    PasswordManagerWindow,
    CredentialFile,
    SystemPrivacySettings,
    AuthenticationDialog,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RiskLevel {
    ReadOnly,
    Additive,
    Mutation,
    Exec,
    External,
    Destructive,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AutonomyMode {
    Strict,
    Trusted,
    Bypass,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct SecretRef {
    pub service: String,
    pub account: String,
}

#[derive(Clone, PartialEq, Eq)]
pub struct SecretValue(String);

impl SecretValue {
    pub fn new(value: impl Into<String>) -> Self {
        Self(value.into())
    }

    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for SecretValue {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("SecretValue(***)")
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ActionKind {
    ToolCall {
        tool: String,
        risk: RiskLevel,
    },
    FileRead {
        path: String,
    },
    FileWrite {
        path: String,
        creates: bool,
    },
    Execute {
        program: String,
        args: Vec<String>,
        network: bool,
    },
    NetworkConnect {
        host: String,
        port: u16,
    },
    UiInspect {
        app_bundle_id: String,
    },
    ScreenCapture {
        app_bundle_id: String,
        full_screen: bool,
    },
    InputInject {
        app_bundle_id: String,
        target: Option<SensitiveSurface>,
        text_len: usize,
    },
    SecretAccess {
        secret: SecretRef,
    },
    ModelEgress {
        model: ModelId,
        cloud: bool,
        contains_sensitive: bool,
    },
    IpcCall {
        target: ProcessRole,
        method: String,
    },
    LocalInference {
        model: String,
        modality: crate::modality::Modality,
    },
}

impl ActionKind {
    pub fn label(&self) -> &'static str {
        match self {
            ActionKind::ToolCall { .. } => "tool_call",
            ActionKind::FileRead { .. } => "file_read",
            ActionKind::FileWrite { .. } => "file_write",
            ActionKind::Execute { .. } => "execute",
            ActionKind::NetworkConnect { .. } => "network_connect",
            ActionKind::UiInspect { .. } => "ui_inspect",
            ActionKind::ScreenCapture { .. } => "screen_capture",
            ActionKind::InputInject { .. } => "input_inject",
            ActionKind::SecretAccess { .. } => "secret_access",
            ActionKind::ModelEgress { .. } => "model_egress",
            ActionKind::IpcCall { .. } => "ipc_call",
            ActionKind::LocalInference { .. } => "local_inference",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ActionRequest {
    pub actor: ProcessRole,
    pub run_id: Option<RunId>,
    pub autonomy: AutonomyMode,
    pub kind: ActionKind,
    pub context: Value,
}

impl ActionRequest {
    pub fn new(actor: ProcessRole, autonomy: AutonomyMode, kind: ActionKind) -> Self {
        Self {
            actor,
            run_id: None,
            autonomy,
            kind,
            context: Value::Null,
        }
    }

    pub fn for_run(mut self, run_id: RunId) -> Self {
        self.run_id = Some(run_id);
        self
    }

    pub fn with_context(mut self, context: Value) -> Self {
        self.context = context;
        self
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "decision", rename_all = "snake_case")]
pub enum PolicyDecision {
    Allow,
    Deny { rule: String, reason: String },
    RequireApproval { rule: String, reason: String },
}

impl PolicyDecision {
    pub fn is_allowed(&self) -> bool {
        matches!(self, PolicyDecision::Allow)
    }

    pub fn label(&self) -> &'static str {
        match self {
            PolicyDecision::Allow => "allow",
            PolicyDecision::Deny { .. } => "deny",
            PolicyDecision::RequireApproval { .. } => "require_approval",
        }
    }
}

pub trait PolicyEngine: Send + Sync {
    fn evaluate(&self, request: &ActionRequest) -> PolicyDecision;
    fn manifest(&self, role: ProcessRole) -> Option<PrivilegeManifest>;
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "outcome", rename_all = "snake_case")]
pub enum ApprovalOutcome {
    Approved,
    Rejected { reason: String },
    Staged { proposal_id: String },
}

pub trait ApprovalBroker: Send + Sync {
    fn request<'a>(
        &'a self,
        request: &'a ActionRequest,
        reason: &'a str,
    ) -> BoxFuture<'a, HarnessResult<ApprovalOutcome>>;
}

pub trait SecretStore: Send + Sync {
    fn get<'a>(
        &'a self,
        requester: ProcessRole,
        secret: &'a SecretRef,
    ) -> BoxFuture<'a, HarnessResult<SecretValue>>;
    fn put<'a>(
        &'a self,
        requester: ProcessRole,
        secret: &'a SecretRef,
        value: SecretValue,
    ) -> BoxFuture<'a, HarnessResult<()>>;
    fn delete<'a>(
        &'a self,
        requester: ProcessRole,
        secret: &'a SecretRef,
    ) -> BoxFuture<'a, HarnessResult<()>>;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct IpcPeer {
    pub pid: u32,
    pub uid: u32,
    pub role: ProcessRole,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct IpcEnvelope {
    pub version: u32,
    #[serde(default)]
    pub minor: u32,
    pub sequence: u64,
    pub sender: ProcessRole,
    pub target: ProcessRole,
    pub method: String,
    pub run_id: Option<RunId>,
    pub deadline_ms: u64,
    pub payload: Value,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct IpcReply {
    pub sequence: u64,
    pub result: Result<Value, HarnessError>,
}

pub trait IpcTransport: Send + Sync {
    fn call<'a>(&'a self, envelope: IpcEnvelope) -> BoxFuture<'a, HarnessResult<IpcReply>>;
}

pub trait IpcHandler: Send + Sync {
    fn handle<'a>(
        &'a self,
        peer: IpcPeer,
        envelope: IpcEnvelope,
    ) -> BoxFuture<'a, HarnessResult<Value>>;
}

pub trait PeerAuthenticator: Send + Sync {
    fn authenticate(&self, pid: u32, uid: u32, claimed: ProcessRole) -> HarnessResult<IpcPeer>;
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AuditEvent {
    pub at_ms: u64,
    pub actor: ProcessRole,
    pub run_id: Option<RunId>,
    pub action: String,
    pub decision: String,
    pub detail: Value,
}

pub trait AuditSink: Send + Sync {
    /// Records without waiting. An implementation may drop the event under load if it counts it.
    fn record(&self, event: AuditEvent);
    /// Returns `Ok` only once the event is stored. On an error the audited action must not run.
    fn record_before_action(&self, event: AuditEvent) -> HarnessResult<()>;
}

use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, OnceLock};

use lattice_computer::ControlClient;
use lattice_control_core::action::DataSource;
use lattice_harness::computer::{ActingFor, ComputerUseDriver};
use lattice_harness::memory::SqliteMemoryStore;
use lattice_harness::runtime::TrajectoryRecorder;
use lattice_harness::sandbox::GovernedSandbox;
use lattice_harness_api::code::{
    ExecRequest, Patch, PatchApplier, PatchSet, SandboxExecutor, SandboxProfile, StaticGate,
};
use lattice_harness_api::computer::{ComputerStep, KillSwitch};
use lattice_harness_api::ids::RunId;
use lattice_harness_api::memory::{MemoryQuery, MemoryRecord, MemoryStore};
use lattice_harness_api::retrieval::{CodeGraph, RetrievalQuery, Retriever};
use lattice_harness_api::security::{
    ActionKind, ActionRequest, AutonomyMode, IpcEnvelope, IpcHandler, IpcPeer, PolicyDecision,
    PolicyEngine, ProcessRole,
};
use lattice_harness_api::{BoxFuture, HarnessError, HarnessResult};
use lattice_rag::TreeSitterCodeGraph;
use lattice_sandbox::{
    platform_executor, FsPatchApplier, PlatformExecutor, SandboxConfig, TreeSitterGate,
};
use serde::de::DeserializeOwned;
use serde_json::{json, Value};

use crate::gateway::harness::retrieval_models::RetrievalModels;

pub const RAG_MEMORY_METHODS: [&str; 3] = ["memory.recall", "memory.remember", "rag.retrieve"];
pub const SANDBOX_METHODS: [&str; 2] = ["sandbox.exec", "patch.apply"];
pub const COMPUTER_METHODS: [&str; 2] = ["computer.step", "computer.tcc"];

fn field<T: DeserializeOwned>(payload: &Value, key: &str) -> HarnessResult<T> {
    serde_json::from_value(payload.get(key).cloned().unwrap_or(Value::Null))
        .map_err(|error| HarnessError::invalid(format!("{key}: {error}")))
}

fn whole<T: DeserializeOwned>(payload: &Value) -> HarnessResult<T> {
    serde_json::from_value(payload.clone())
        .map_err(|error| HarnessError::invalid(format!("payload: {error}")))
}

fn encode<T: serde::Serialize>(value: &T) -> HarnessResult<Value> {
    serde_json::to_value(value).map_err(|error| HarnessError::internal(format!("encode: {error}")))
}

fn autonomy_of(payload: &Value) -> AutonomyMode {
    match payload.get("autonomy").and_then(Value::as_str) {
        Some("trusted") => AutonomyMode::Trusted,
        Some("bypass") => AutonomyMode::Bypass,
        _ => AutonomyMode::Strict,
    }
}

fn run_of(envelope: &IpcEnvelope) -> RunId {
    envelope
        .run_id
        .clone()
        .or_else(|| {
            envelope
                .payload
                .get("run_id")
                .and_then(Value::as_str)
                .map(RunId::new)
        })
        .unwrap_or_else(|| RunId::new("ipc"))
}

fn unknown(method: &str) -> HarnessError {
    HarnessError::not_found(format!("ipc method {method}"))
}

pub fn lexical_join(root: &Path, relative: &str) -> HarnessResult<PathBuf> {
    let mut joined = root.to_path_buf();
    for component in Path::new(relative).components() {
        match component {
            Component::Normal(part) => joined.push(part),
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                return Err(HarnessError::denied(
                    "path",
                    format!("{relative} leaves the workspace"),
                ));
            }
        }
    }
    Ok(joined)
}

fn within(root: &Path, candidate: &Path) -> bool {
    candidate.starts_with(root)
}

pub struct RagMemoryRoleHandler {
    data_dir: PathBuf,
    code_graph: Arc<TreeSitterCodeGraph>,
    retrieval: Arc<RetrievalModels>,
    memory: OnceLock<Option<Arc<SqliteMemoryStore>>>,
}

impl RagMemoryRoleHandler {
    pub fn new(data_dir: &Path, workspace_root: &Path, retrieval: Arc<RetrievalModels>) -> Self {
        Self {
            data_dir: data_dir.to_path_buf(),
            code_graph: Arc::new(TreeSitterCodeGraph::new(workspace_root)),
            retrieval,
            memory: OnceLock::new(),
        }
    }

    fn memory(&self) -> HarnessResult<Arc<SqliteMemoryStore>> {
        self.memory
            .get_or_init(|| {
                SqliteMemoryStore::open_in(&self.data_dir)
                    .ok()
                    .map(Arc::new)
            })
            .clone()
            .ok_or_else(|| HarnessError::not_found("memory store"))
    }
}

impl IpcHandler for RagMemoryRoleHandler {
    fn handle<'a>(
        &'a self,
        _peer: IpcPeer,
        envelope: IpcEnvelope,
    ) -> BoxFuture<'a, HarnessResult<Value>> {
        Box::pin(async move {
            match envelope.method.as_str() {
                "memory.recall" => {
                    let query: MemoryQuery = whole(&envelope.payload)?;
                    encode(&self.memory()?.recall(query).await?)
                }
                "memory.remember" => {
                    let record: MemoryRecord = whole(&envelope.payload)?;
                    encode(&self.memory()?.remember(record).await?)
                }
                "rag.retrieve" => {
                    let query: RetrievalQuery = whole(&envelope.payload)?;
                    let models = self.retrieval.text().await;
                    let graph: Arc<dyn CodeGraph> = self.code_graph.clone();
                    let retriever = models.retriever(&self.data_dir, Some(graph));
                    encode(&retriever.retrieve(query).await?)
                }
                other => Err(unknown(other)),
            }
        })
    }
}

pub struct SandboxRoleHandler {
    workspace_root: PathBuf,
    policy: Arc<dyn PolicyEngine>,
    executor: GovernedSandbox<PlatformExecutor>,
    applier: FsPatchApplier,
    gate: TreeSitterGate,
}

impl SandboxRoleHandler {
    pub fn new(data_dir: &Path, workspace_root: &Path, policy: Arc<dyn PolicyEngine>) -> Self {
        let config = SandboxConfig::new(data_dir);
        Self {
            workspace_root: workspace_root.to_path_buf(),
            policy,
            executor: GovernedSandbox::new(platform_executor(config.clone())),
            applier: FsPatchApplier::new(&config),
            gate: TreeSitterGate::new(config),
        }
    }

    fn root(&self, requested: Option<&str>) -> HarnessResult<PathBuf> {
        let root = requested
            .map(PathBuf::from)
            .unwrap_or_else(|| self.workspace_root.clone());
        if within(&self.workspace_root, &root) {
            Ok(root)
        } else {
            Err(HarnessError::denied(
                "sandbox",
                format!("{} is outside the harness workspace", root.display()),
            ))
        }
    }

    fn decide(&self, request: ActionRequest, action: &str) -> HarnessResult<()> {
        match self.policy.evaluate(&request) {
            PolicyDecision::Allow => Ok(()),
            PolicyDecision::Deny { rule, reason } => {
                Err(HarnessError::denied(action, format!("{rule}: {reason}")))
            }
            PolicyDecision::RequireApproval { reason, .. } => Err(HarnessError::ApprovalRequired {
                action: action.to_string(),
                reason,
            }),
        }
    }

    async fn exec(&self, envelope: &IpcEnvelope) -> HarnessResult<Value> {
        let payload = &envelope.payload;
        let program: String = field(payload, "program")?;
        let args: Vec<String> = field(payload, "args").unwrap_or_default();
        let root = self.root(payload.get("workspace_root").and_then(Value::as_str))?;
        let cwd = lexical_join(
            &root,
            payload.get("cwd").and_then(Value::as_str).unwrap_or("."),
        )?;
        let run_id = run_of(envelope);
        self.decide(
            ActionRequest::new(
                ProcessRole::CodeSandboxWorker,
                autonomy_of(payload),
                ActionKind::Execute {
                    program: program.clone(),
                    args: args.clone(),
                    network: false,
                },
            )
            .for_run(run_id.clone()),
            "sandbox_exec",
        )?;
        let root_text = root.to_string_lossy().into_owned();
        let result = self
            .executor
            .execute(ExecRequest {
                run_id,
                program,
                args,
                cwd: cwd.to_string_lossy().into_owned(),
                stdin: payload
                    .get("stdin")
                    .and_then(Value::as_str)
                    .map(str::to_string),
                profile: SandboxProfile::workspace_default(root_text),
            })
            .await?;
        encode(&result)
    }

    async fn apply(&self, envelope: &IpcEnvelope) -> HarnessResult<Value> {
        let mut set: PatchSet = field(&envelope.payload, "patch_set")?;
        let root = self.root(Some(&set.root))?;
        set.root = root.to_string_lossy().into_owned();
        for patch in &set.patches {
            let (path, creates) = match patch {
                Patch::SearchReplace { path, .. } => (Some(path.as_str()), false),
                Patch::CreateFile { path, .. } => (Some(path.as_str()), true),
                Patch::DeleteFile { path } => (Some(path.as_str()), false),
                Patch::UnifiedDiff { .. } => (None, false),
            };
            let target = match path {
                Some(path) => lexical_join(&root, path)?,
                None => root.clone(),
            };
            let request = ActionRequest::new(
                ProcessRole::CodeSandboxWorker,
                autonomy_of(&envelope.payload),
                ActionKind::FileWrite {
                    path: target.to_string_lossy().into_owned(),
                    creates,
                },
            )
            .for_run(set.run_id.clone());
            if let PolicyDecision::Deny { rule, reason } = self.policy.evaluate(&request) {
                return Err(HarnessError::denied(
                    "apply_patch",
                    format!("{rule}: {reason}"),
                ));
            }
        }
        let outcome = self.applier.apply(set.clone()).await?;
        let gate = self
            .gate
            .check(&set.root, outcome.files_changed.clone())
            .await?;
        if gate.passed {
            return Ok(
                json!({"applied": true, "rolled_back": false, "outcome": outcome, "gate": gate}),
            );
        }
        self.applier.rollback(&outcome.snapshot).await?;
        Ok(json!({"applied": false, "rolled_back": true, "outcome": outcome, "gate": gate}))
    }
}

impl IpcHandler for SandboxRoleHandler {
    fn handle<'a>(
        &'a self,
        _peer: IpcPeer,
        envelope: IpcEnvelope,
    ) -> BoxFuture<'a, HarnessResult<Value>> {
        Box::pin(async move {
            match envelope.method.as_str() {
                "sandbox.exec" => self.exec(&envelope).await,
                "patch.apply" => self.apply(&envelope).await,
                other => Err(unknown(other)),
            }
        })
    }
}

pub struct ComputerRoleHandler {
    data_dir: PathBuf,
    policy: Arc<dyn PolicyEngine>,
    control: Arc<ControlClient>,
}

impl ComputerRoleHandler {
    pub fn new(
        data_dir: &Path,
        policy: Arc<dyn PolicyEngine>,
        control: Arc<ControlClient>,
    ) -> Self {
        Self {
            data_dir: data_dir.to_path_buf(),
            policy,
            control,
        }
    }

    /// A run cannot show that the user typed what it wants to do, so its text
    /// counts as evidence and never as the user's own word.
    fn acting_for(run: &RunId) -> ActingFor {
        ActingFor {
            principal: "local".into(),
            workspace: "local".into(),
            session: run.to_string(),
            policy_epoch: lattice_harness::model_gateway::InferenceGovernor::policy_epoch(),
            source: DataSource::Evidence {
                id: run.to_string(),
            },
            picture: None,
        }
    }

    async fn step(&self, envelope: &IpcEnvelope) -> HarnessResult<Value> {
        let kill_switch = self.control.switch();
        if kill_switch.engaged() {
            return Err(HarnessError::denied("computer.step", "kill switch engaged"));
        }
        let step: ComputerStep = field(&envelope.payload, "step")?;
        if matches!(
            step.post,
            lattice_harness_api::computer::PostCondition::Unchecked
        ) {
            return Err(HarnessError::denied(
                "computer.step",
                "a verifiable postcondition is required",
            ));
        }
        let run = run_of(envelope);
        let trajectory = lattice_harness::memory::JsonlTrajectorySink::start(
            lattice_harness::memory::TrajectorySinkConfig::new(&self.data_dir),
        )?;
        let driver = ComputerUseDriver::new(
            self.control.clone(),
            Arc::clone(&self.policy),
            Arc::new(kill_switch.clone()),
            Arc::new(TrajectoryRecorder::new(
                run.clone(),
                Some(Arc::new(trajectory)),
            )),
            autonomy_of(&envelope.payload),
            Self::acting_for(&run),
        );
        encode(&driver.execute_step(step).await)
    }
}

impl IpcHandler for ComputerRoleHandler {
    fn handle<'a>(
        &'a self,
        _peer: IpcPeer,
        envelope: IpcEnvelope,
    ) -> BoxFuture<'a, HarnessResult<Value>> {
        Box::pin(async move {
            match envelope.method.as_str() {
                "computer.step" => self.step(&envelope).await,
                "computer.tcc" => encode(&lattice_computer::tcc_report()),
                other => Err(unknown(other)),
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn relative_paths_cannot_leave_the_workspace() {
        let root = Path::new("/w");
        assert_eq!(
            lexical_join(root, "./src/a.rs").unwrap(),
            PathBuf::from("/w/src/a.rs")
        );
        assert!(lexical_join(root, "../etc").is_err());
        assert!(lexical_join(root, "/etc").is_err());
        assert!(within(root, Path::new("/w/x")));
        assert!(!within(root, Path::new("/wx")));
    }
}

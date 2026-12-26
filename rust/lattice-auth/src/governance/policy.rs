use std::collections::{BTreeMap, BTreeSet};
use std::net::IpAddr;
use std::sync::{Arc, PoisonError, RwLock};

use super::location::{BackendDescriptor, BackendDirectory, ExecutionLocation};
use lattice_harness_api::security::{
    ActionKind, ActionRequest, AutonomyMode, Capability, NetworkPolicy, PolicyDecision,
    PolicyEngine, PrivilegeManifest, ProcessRole, RiskLevel, TccPermission,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PolicyConfig {
    pub home_dir: String,
    pub data_dir: String,
    pub workspace_roots: Vec<String>,
    pub cloud_allowed: bool,
    pub egress_hosts: Vec<String>,
    pub sensitive_bundle_ids: Vec<String>,
    pub denied_path_fragments: Vec<String>,
    pub denied_file_names: Vec<String>,
}

impl PolicyConfig {
    pub fn single_user_macos(home_dir: &str, data_dir: &str, workspace_root: &str) -> Self {
        let owned = |values: &[&str]| -> Vec<String> {
            values.iter().map(|value| (*value).to_string()).collect()
        };
        Self {
            home_dir: home_dir.trim_end_matches('/').to_string(),
            data_dir: data_dir.trim_end_matches('/').to_string(),
            workspace_roots: vec![workspace_root.trim_end_matches('/').to_string()],
            cloud_allowed: false,
            egress_hosts: Vec::new(),
            sensitive_bundle_ids: owned(&[
                "com.apple.keychainaccess",
                "com.apple.Passwords",
                "com.apple.SecurityAgent",
                "com.apple.loginwindow",
                "com.apple.systempreferences",
                "com.1password.1password",
                "com.bitwarden.desktop",
            ]),
            denied_path_fragments: owned(&[
                "/.ssh/",
                "/.aws/",
                "/.gnupg/",
                "/.config/gcloud/",
                "/library/keychains/",
                "/library/cookies/",
                "/.docker/config.json",
            ]),
            denied_file_names: owned(&[
                ".netrc",
                "users.json",
                "sessions.json",
                "host.json",
                "local_state.sqlite",
                "local_state.sqlite-journal",
                "local_state.sqlite-shm",
                "local_state.sqlite-wal",
                "cloud_provider.json",
                "sso_config.json",
            ]),
        }
    }
}

pub fn normalize_path(path: &str, home_dir: &str, base: &str) -> String {
    let expanded = if path == "~" {
        home_dir.to_string()
    } else if let Some(rest) = path.strip_prefix("~/") {
        format!("{}/{}", home_dir.trim_end_matches('/'), rest)
    } else if path.starts_with('/') {
        path.to_string()
    } else {
        format!("{}/{}", base.trim_end_matches('/'), path)
    };
    let mut parts: Vec<&str> = Vec::new();
    for segment in expanded.split('/') {
        match segment {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            other => parts.push(other),
        }
    }
    format!("/{}", parts.join("/"))
}

pub fn is_within(path: &str, root: &str) -> bool {
    let root = root.trim_end_matches('/');
    if root.is_empty() {
        return true;
    }
    path == root || path.starts_with(&format!("{root}/"))
}

pub fn is_loopback_host(host: &str) -> bool {
    let host = host.trim().trim_end_matches('.').to_ascii_lowercase();
    let bare = host.trim_start_matches('[').trim_end_matches(']');
    bare == "localhost"
        || bare
            .parse::<IpAddr>()
            .is_ok_and(|address| address.to_canonical().is_loopback())
}

pub fn host_allowed(policy: &NetworkPolicy, host: &str) -> bool {
    match policy {
        NetworkPolicy::DenyAll => false,
        NetworkPolicy::LoopbackOnly => is_loopback_host(host),
        NetworkPolicy::Allowlist { hosts } => {
            let host = host.trim().trim_end_matches('.').to_ascii_lowercase();
            hosts.iter().any(|entry| {
                let entry = entry.trim_start_matches("*.").to_ascii_lowercase();
                !entry.is_empty() && (host == entry || host.ends_with(&format!(".{entry}")))
            })
        }
    }
}

pub fn default_manifests(config: &PolicyConfig) -> BTreeMap<ProcessRole, PrivilegeManifest> {
    let caps = |values: &[Capability]| values.iter().copied().collect::<BTreeSet<Capability>>();
    let roles = |values: &[ProcessRole]| values.iter().copied().collect::<BTreeSet<ProcessRole>>();
    let tcc =
        |values: &[TccPermission]| values.iter().copied().collect::<BTreeSet<TccPermission>>();
    let data = config.data_dir.clone();
    let mut readable = config.workspace_roots.clone();
    readable.push(data.clone());
    let mut manifests = BTreeMap::new();
    manifests.insert(
        ProcessRole::Ui,
        PrivilegeManifest {
            role: ProcessRole::Ui,
            capabilities: BTreeSet::new(),
            tcc: BTreeSet::new(),
            may_call: roles(&[ProcessRole::Orchestrator]),
            network: NetworkPolicy::LoopbackOnly,
            fs_read_roots: Vec::new(),
            fs_write_roots: Vec::new(),
        },
    );
    manifests.insert(
        ProcessRole::Orchestrator,
        PrivilegeManifest {
            role: ProcessRole::Orchestrator,
            capabilities: caps(&[
                Capability::ModelInference,
                Capability::KnowledgeRead,
                Capability::MemoryRead,
                Capability::MemoryWrite,
                Capability::WorkspaceRead,
                Capability::IpcServe,
            ]),
            tcc: BTreeSet::new(),
            may_call: roles(&[
                ProcessRole::RagMemoryWorker,
                ProcessRole::CodeSandboxWorker,
                ProcessRole::ComputerUseAgent,
                ProcessRole::ModelBackend,
            ]),
            network: NetworkPolicy::DenyAll,
            fs_read_roots: readable.clone(),
            fs_write_roots: vec![format!("{data}/trajectories"), format!("{data}/spool")],
        },
    );
    manifests.insert(
        ProcessRole::RagMemoryWorker,
        PrivilegeManifest {
            role: ProcessRole::RagMemoryWorker,
            capabilities: caps(&[
                Capability::KnowledgeRead,
                Capability::KnowledgeWrite,
                Capability::MemoryRead,
                Capability::MemoryWrite,
                Capability::WorkspaceRead,
                Capability::IpcServe,
            ]),
            tcc: BTreeSet::new(),
            may_call: roles(&[ProcessRole::ModelBackend]),
            network: NetworkPolicy::DenyAll,
            fs_read_roots: readable.clone(),
            fs_write_roots: vec![data.clone()],
        },
    );
    manifests.insert(
        ProcessRole::CodeSandboxWorker,
        PrivilegeManifest {
            role: ProcessRole::CodeSandboxWorker,
            capabilities: caps(&[
                Capability::WorkspaceRead,
                Capability::WorkspaceWrite,
                Capability::CodeExecute,
                Capability::ProcessSpawn,
                Capability::IpcServe,
            ]),
            tcc: BTreeSet::new(),
            may_call: BTreeSet::new(),
            network: NetworkPolicy::DenyAll,
            fs_read_roots: config.workspace_roots.clone(),
            fs_write_roots: {
                let mut roots = config.workspace_roots.clone();
                roots.push(format!("{data}/worktrees"));
                roots.push(format!("{data}/spool"));
                roots
            },
        },
    );
    manifests.insert(
        ProcessRole::ComputerUseAgent,
        PrivilegeManifest {
            role: ProcessRole::ComputerUseAgent,
            capabilities: caps(&[
                Capability::UiInspect,
                Capability::ScreenCapture,
                Capability::InputInject,
                Capability::IpcServe,
            ]),
            tcc: tcc(&[TccPermission::Accessibility, TccPermission::ScreenRecording]),
            may_call: BTreeSet::new(),
            network: NetworkPolicy::DenyAll,
            fs_read_roots: Vec::new(),
            fs_write_roots: vec![format!("{data}/captures")],
        },
    );
    manifests.insert(
        ProcessRole::ModelBackend,
        PrivilegeManifest {
            role: ProcessRole::ModelBackend,
            capabilities: caps(&[
                Capability::ModelInference,
                Capability::CloudEgress,
                Capability::SecretRead,
                Capability::NetworkFetch,
                Capability::IpcServe,
            ]),
            tcc: BTreeSet::new(),
            may_call: BTreeSet::new(),
            network: if config.egress_hosts.is_empty() {
                NetworkPolicy::LoopbackOnly
            } else {
                NetworkPolicy::Allowlist {
                    hosts: config.egress_hosts.clone(),
                }
            },
            fs_read_roots: vec![format!("{data}/models")],
            fs_write_roots: vec![format!("{data}/models")],
        },
    );
    manifests
}

fn deny(rule: &str, reason: impl Into<String>) -> PolicyDecision {
    PolicyDecision::Deny {
        rule: rule.to_string(),
        reason: reason.into(),
    }
}

fn approve(rule: &str, reason: impl Into<String>) -> PolicyDecision {
    PolicyDecision::RequireApproval {
        rule: rule.to_string(),
        reason: reason.into(),
    }
}

#[derive(Debug, Clone)]
pub struct DefaultPolicyEngine {
    config: PolicyConfig,
    manifests: BTreeMap<ProcessRole, PrivilegeManifest>,
    backends: Arc<RwLock<BackendDirectory>>,
}

impl DefaultPolicyEngine {
    pub fn new(config: PolicyConfig) -> Self {
        let manifests = default_manifests(&config);
        Self {
            config,
            manifests,
            backends: Arc::default(),
        }
    }

    /// The same declared backends under another configuration.
    #[must_use]
    pub fn reconfigured(&self, config: PolicyConfig) -> Self {
        Self {
            backends: Arc::clone(&self.backends),
            ..Self::new(config)
        }
    }

    /// Declares the backends one part of the host runs, in place of its earlier ones.
    pub fn declare_backends(&self, source: &'static str, backends: Vec<BackendDescriptor>) {
        self.backends
            .write()
            .unwrap_or_else(PoisonError::into_inner)
            .declare(source, backends);
    }

    /// Where a model executes. A name nobody declared counts as cloud egress.
    pub fn model_location(&self, model: &str) -> ExecutionLocation {
        self.declared_location(model)
            .unwrap_or(ExecutionLocation::CloudEgress)
    }

    fn declared_location(&self, model: &str) -> Option<ExecutionLocation> {
        self.backends
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .locate(model)
    }

    pub fn config(&self) -> &PolicyConfig {
        &self.config
    }

    fn normalized(&self, path: &str) -> String {
        let base = self
            .config
            .workspace_roots
            .first()
            .map(String::as_str)
            .unwrap_or("/");
        normalize_path(path, &self.config.home_dir, base)
    }

    fn credential_path(&self, normalized: &str) -> bool {
        let lowered = format!("{}/", normalized.to_lowercase());
        if self
            .config
            .denied_path_fragments
            .iter()
            .any(|fragment| lowered.contains(&fragment.to_lowercase()))
        {
            return true;
        }
        let name = normalized.rsplit('/').next().unwrap_or("").to_lowercase();
        name == ".env"
            || name.starts_with(".env.")
            || self
                .config
                .denied_file_names
                .iter()
                .any(|denied| denied.to_lowercase() == name)
    }

    fn sensitive_app(&self, bundle_id: &str) -> bool {
        self.config
            .sensitive_bundle_ids
            .iter()
            .any(|sensitive| sensitive.eq_ignore_ascii_case(bundle_id))
    }

    fn tool_call(&self, request: &ActionRequest, tool: &str, risk: RiskLevel) -> PolicyDecision {
        if request.actor != ProcessRole::Orchestrator {
            return deny("tool_actor", "only the orchestrator dispatches tools");
        }
        match risk {
            RiskLevel::ReadOnly | RiskLevel::Additive => PolicyDecision::Allow,
            RiskLevel::Mutation => approve(
                "proposal_first",
                format!("{tool} changes existing content and must be reviewed"),
            ),
            RiskLevel::Destructive => deny("destructive", "destructive actions are always blocked"),
            RiskLevel::Exec => match request.autonomy {
                AutonomyMode::Strict => approve("exec_strict", format!("{tool} executes code")),
                AutonomyMode::Trusted | AutonomyMode::Bypass => PolicyDecision::Allow,
            },
            RiskLevel::External => match request.autonomy {
                AutonomyMode::Bypass => PolicyDecision::Allow,
                AutonomyMode::Strict | AutonomyMode::Trusted => approve(
                    "external_effect",
                    format!("{tool} has effects outside the workspace"),
                ),
            },
        }
    }

    fn file_read(&self, manifest: &PrivilegeManifest, path: &str) -> PolicyDecision {
        let normalized = self.normalized(path);
        if self.credential_path(&normalized) {
            return deny("credential_path", format!("{normalized} holds credentials"));
        }
        if !manifest.allows(Capability::WorkspaceRead)
            && !manifest.allows(Capability::KnowledgeRead)
        {
            return deny("capability", "actor may not read files");
        }
        if manifest
            .fs_read_roots
            .iter()
            .any(|root| is_within(&normalized, root))
        {
            PolicyDecision::Allow
        } else {
            deny(
                "outside_roots",
                format!("{normalized} is outside the readable roots"),
            )
        }
    }

    fn file_write(
        &self,
        manifest: &PrivilegeManifest,
        path: &str,
        creates: bool,
    ) -> PolicyDecision {
        let normalized = self.normalized(path);
        if self.credential_path(&normalized) {
            return deny("credential_path", format!("{normalized} holds credentials"));
        }
        let may_write = manifest.allows(Capability::WorkspaceWrite)
            || manifest.allows(Capability::KnowledgeWrite)
            || manifest.allows(Capability::MemoryWrite);
        if !may_write {
            return deny("capability", "actor may not write files");
        }
        if !manifest
            .fs_write_roots
            .iter()
            .any(|root| is_within(&normalized, root))
        {
            return deny(
                "outside_roots",
                format!("{normalized} is outside the writable roots"),
            );
        }
        if creates {
            PolicyDecision::Allow
        } else {
            approve("proposal_first", format!("{normalized} already exists"))
        }
    }

    fn execute(
        &self,
        request: &ActionRequest,
        manifest: &PrivilegeManifest,
        program: &str,
        network: bool,
    ) -> PolicyDecision {
        if request.actor != ProcessRole::CodeSandboxWorker {
            return deny(
                "exec_outside_sandbox",
                "only the sandbox worker may execute programs",
            );
        }
        if !manifest.allows(Capability::CodeExecute) {
            return deny("capability", "actor may not execute programs");
        }
        if program.trim().is_empty() || program.contains("..") {
            return deny("program_path", "program path is empty or traverses upward");
        }
        if network && manifest.network == NetworkPolicy::DenyAll {
            return deny(
                "sandbox_network",
                "network access is denied inside the sandbox",
            );
        }
        match request.autonomy {
            AutonomyMode::Strict => approve("exec_strict", format!("execute {program}")),
            AutonomyMode::Trusted | AutonomyMode::Bypass => PolicyDecision::Allow,
        }
    }

    fn input_inject(
        &self,
        request: &ActionRequest,
        manifest: &PrivilegeManifest,
        app_bundle_id: &str,
        sensitive_target: bool,
    ) -> PolicyDecision {
        if !manifest.allows(Capability::InputInject) {
            return deny("capability", "actor may not inject input");
        }
        if sensitive_target {
            return deny(
                "sensitive_surface",
                "the focused element is a credential surface",
            );
        }
        if self.sensitive_app(app_bundle_id) {
            return deny(
                "sensitive_app",
                format!("{app_bundle_id} is a credential application"),
            );
        }
        match request.autonomy {
            AutonomyMode::Strict => approve("input_strict", "input injection needs approval"),
            AutonomyMode::Trusted | AutonomyMode::Bypass => PolicyDecision::Allow,
        }
    }
}

impl PolicyEngine for DefaultPolicyEngine {
    fn evaluate(&self, request: &ActionRequest) -> PolicyDecision {
        let Some(manifest) = self.manifests.get(&request.actor) else {
            return deny("no_manifest", "actor has no privilege manifest");
        };
        match &request.kind {
            ActionKind::ToolCall { tool, risk } => self.tool_call(request, tool, *risk),
            ActionKind::FileRead { path } => self.file_read(manifest, path),
            ActionKind::FileWrite { path, creates } => self.file_write(manifest, path, *creates),
            ActionKind::Execute {
                program, network, ..
            } => self.execute(request, manifest, program, *network),
            ActionKind::NetworkConnect { host, .. } => {
                if host_allowed(&manifest.network, host) {
                    PolicyDecision::Allow
                } else {
                    deny("network", format!("{host} is not reachable for this role"))
                }
            }
            ActionKind::UiInspect { app_bundle_id } => {
                if !manifest.allows(Capability::UiInspect) {
                    deny("capability", "actor may not inspect the UI")
                } else if self.sensitive_app(app_bundle_id) {
                    deny(
                        "sensitive_app",
                        format!("{app_bundle_id} is a credential application"),
                    )
                } else {
                    PolicyDecision::Allow
                }
            }
            ActionKind::ScreenCapture {
                app_bundle_id,
                full_screen,
            } => {
                if !manifest.allows(Capability::ScreenCapture) {
                    deny("capability", "actor may not capture the screen")
                } else if self.sensitive_app(app_bundle_id) {
                    deny(
                        "sensitive_app",
                        format!("{app_bundle_id} is a credential application"),
                    )
                } else if *full_screen {
                    approve(
                        "full_screen_capture",
                        "whole-display capture needs approval",
                    )
                } else {
                    PolicyDecision::Allow
                }
            }
            ActionKind::InputInject {
                app_bundle_id,
                target,
                ..
            } => self.input_inject(request, manifest, app_bundle_id, target.is_some()),
            ActionKind::SecretAccess { .. } => {
                if manifest.allows(Capability::SecretRead) {
                    PolicyDecision::Allow
                } else {
                    deny("capability", "actor may not read secrets")
                }
            }
            ActionKind::ModelEgress {
                model,
                cloud,
                contains_sensitive,
            } => {
                let declared = self.declared_location(model.as_str());
                let leaves = *cloud || declared.is_some_and(|location| !location.is_local());
                if !leaves {
                    PolicyDecision::Allow
                } else if !self.config.cloud_allowed {
                    deny(
                        "cloud_disabled",
                        "cloud models are disabled by the local-only policy",
                    )
                } else if *contains_sensitive {
                    approve("sensitive_egress", "the prompt carries sensitive content")
                } else {
                    PolicyDecision::Allow
                }
            }
            ActionKind::LocalInference { model, modality } => {
                if !manifest.allows(Capability::ModelInference) {
                    deny("capability", "actor may not run model inference")
                } else if !self.model_location(model).is_local() {
                    deny(
                        "local_inference",
                        format!(
                            "{} must run on a verified local ONNX model, not {model}",
                            modality.slug()
                        ),
                    )
                } else {
                    PolicyDecision::Allow
                }
            }
            ActionKind::IpcCall { target, method } => {
                if manifest.may_call.contains(target) {
                    PolicyDecision::Allow
                } else {
                    deny(
                        "ipc_route",
                        format!(
                            "{} may not call {method} on {}",
                            request.actor.slug(),
                            target.slug()
                        ),
                    )
                }
            }
        }
    }

    fn manifest(&self, role: ProcessRole) -> Option<PrivilegeManifest> {
        self.manifests.get(&role).cloned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lattice_harness_api::security::SensitiveSurface;

    fn engine() -> DefaultPolicyEngine {
        DefaultPolicyEngine::new(PolicyConfig::single_user_macos(
            "/Users/me",
            "/Users/me/.ltcai",
            "/Users/me/work",
        ))
    }

    fn ask(actor: ProcessRole, autonomy: AutonomyMode, kind: ActionKind) -> PolicyDecision {
        engine().evaluate(&ActionRequest::new(actor, autonomy, kind))
    }

    #[test]
    fn destructive_is_denied_and_mutation_is_reviewed_in_every_mode() {
        for autonomy in [
            AutonomyMode::Strict,
            AutonomyMode::Trusted,
            AutonomyMode::Bypass,
        ] {
            let destructive = ask(
                ProcessRole::Orchestrator,
                autonomy,
                ActionKind::ToolCall {
                    tool: "delete_file".into(),
                    risk: RiskLevel::Destructive,
                },
            );
            assert_eq!(destructive.label(), "deny");
            let mutation = ask(
                ProcessRole::Orchestrator,
                autonomy,
                ActionKind::ToolCall {
                    tool: "edit_file".into(),
                    risk: RiskLevel::Mutation,
                },
            );
            assert_eq!(mutation.label(), "require_approval");
        }
    }

    #[test]
    fn local_inference_needs_the_capability_and_a_local_onnx_model() {
        let local = ActionKind::LocalInference {
            model: "onnx-caption:vit".into(),
            modality: lattice_harness_api::modality::Modality::ImageCaption,
        };
        let declared = engine();
        declared.declare_backends(
            "media",
            vec![BackendDescriptor::in_process("onnx-caption:vit")],
        );
        let judge = |actor| {
            declared.evaluate(&ActionRequest::new(
                actor,
                AutonomyMode::Strict,
                local.clone(),
            ))
        };
        assert!(judge(ProcessRole::Orchestrator).is_allowed());
        assert_eq!(judge(ProcessRole::ComputerUseAgent).label(), "deny");
        let remote = ActionKind::LocalInference {
            model: "openai:dall-e".into(),
            modality: lattice_harness_api::modality::Modality::ImageGeneration,
        };
        assert_eq!(
            ask(ProcessRole::Orchestrator, AutonomyMode::Bypass, remote).label(),
            "deny"
        );
    }

    #[test]
    fn a_spoofed_or_redeclared_model_is_not_local() {
        let request = |model: &str| {
            ActionRequest::new(
                ProcessRole::Orchestrator,
                AutonomyMode::Bypass,
                ActionKind::LocalInference {
                    model: model.into(),
                    modality: lattice_harness_api::modality::Modality::ImageCaption,
                },
            )
        };
        for model in [
            "onnx:vit",
            "onnx-caption:vit",
            "onnx-cloud-evil",
            "onnx-cloud-evil:vit",
            "onnx://evil/vit",
        ] {
            assert_eq!(
                engine().evaluate(&request(model)).label(),
                "deny",
                "{model}"
            );
        }
        let declared = engine();
        declared.declare_backends(
            "media",
            vec![
                BackendDescriptor::new("onnx:mesh", ExecutionLocation::LanMesh),
                BackendDescriptor::in_process("house-model"),
            ],
        );
        assert_eq!(declared.evaluate(&request("onnx:mesh")).label(), "deny");
        assert!(declared.evaluate(&request("house-model")).is_allowed());
        let same = declared.reconfigured(declared.config().clone());
        assert!(same.evaluate(&request("house-model")).is_allowed());
    }

    #[test]
    fn a_backend_declared_elsewhere_cannot_call_itself_local() {
        let egress = |model: &str| {
            ActionRequest::new(
                ProcessRole::Orchestrator,
                AutonomyMode::Bypass,
                ActionKind::ModelEgress {
                    model: model.into(),
                    cloud: false,
                    contains_sensitive: false,
                },
            )
        };
        let engine = engine();
        engine.declare_backends(
            "lanes",
            vec![
                BackendDescriptor::new("mesh", ExecutionLocation::LanMesh),
                BackendDescriptor::new("far", ExecutionLocation::CloudEgress),
                BackendDescriptor::in_process("near"),
            ],
        );
        assert_eq!(engine.evaluate(&egress("mesh")).label(), "deny");
        assert_eq!(engine.evaluate(&egress("far")).label(), "deny");
        assert!(engine.evaluate(&egress("near")).is_allowed());
    }

    #[test]
    fn a_name_that_only_looks_like_loopback_is_not() {
        for host in ["127.0.0.1", "127.8.9.1", "localhost", "LOCALHOST.", "[::1]"] {
            assert!(is_loopback_host(host), "{host}");
        }
        for host in [
            "127.evil.example",
            "127.0.0.1.evil.example",
            "localhost.evil",
            "10.0.0.1",
        ] {
            assert!(!is_loopback_host(host), "{host}");
        }
    }

    #[test]
    fn execution_belongs_to_the_sandbox_worker_only() {
        let kind = ActionKind::Execute {
            program: "/usr/bin/python3".into(),
            args: vec![],
            network: false,
        };
        assert_eq!(
            ask(
                ProcessRole::Orchestrator,
                AutonomyMode::Bypass,
                kind.clone()
            )
            .label(),
            "deny"
        );
        assert!(ask(ProcessRole::CodeSandboxWorker, AutonomyMode::Trusted, kind).is_allowed());
        let networked = ActionKind::Execute {
            program: "/usr/bin/curl".into(),
            args: vec![],
            network: true,
        };
        assert_eq!(
            ask(
                ProcessRole::CodeSandboxWorker,
                AutonomyMode::Bypass,
                networked
            )
            .label(),
            "deny"
        );
    }

    #[test]
    fn credential_surfaces_and_paths_are_blocked() {
        let typing = ActionKind::InputInject {
            app_bundle_id: "com.apple.Safari".into(),
            target: Some(SensitiveSurface::SecureTextField),
            text_len: 8,
        };
        assert_eq!(
            ask(ProcessRole::ComputerUseAgent, AutonomyMode::Bypass, typing).label(),
            "deny"
        );
        for path in [
            "~/.ssh/id_ed25519",
            "/Users/me/.ltcai/users.json",
            "/Users/me/work/.env",
            "/Users/me/work/local_state.sqlite",
            "/Users/me/work/local_state.sqlite-journal",
            "/Users/me/.ltcai/host.json",
        ] {
            let read = ActionKind::FileRead { path: path.into() };
            assert_eq!(
                ask(ProcessRole::Orchestrator, AutonomyMode::Bypass, read).label(),
                "deny",
                "{path}"
            );
        }
        let traversal = ActionKind::FileRead {
            path: "/Users/me/work/../.ssh/config".into(),
        };
        assert_eq!(
            ask(ProcessRole::Orchestrator, AutonomyMode::Bypass, traversal).label(),
            "deny"
        );
    }

    #[test]
    fn the_call_matrix_is_enforced() {
        let call = |actor, target| {
            ask(
                actor,
                AutonomyMode::Strict,
                ActionKind::IpcCall {
                    target,
                    method: "ping".into(),
                },
            )
            .is_allowed()
        };
        assert!(call(ProcessRole::Ui, ProcessRole::Orchestrator));
        assert!(!call(ProcessRole::Ui, ProcessRole::ComputerUseAgent));
        assert!(call(
            ProcessRole::Orchestrator,
            ProcessRole::ComputerUseAgent
        ));
        assert!(!call(
            ProcessRole::ComputerUseAgent,
            ProcessRole::Orchestrator
        ));
        assert!(!call(
            ProcessRole::CodeSandboxWorker,
            ProcessRole::ModelBackend
        ));
    }

    #[test]
    fn cloud_egress_is_off_by_default() {
        let egress = ActionKind::ModelEgress {
            model: "frontier".into(),
            cloud: true,
            contains_sensitive: false,
        };
        assert_eq!(
            ask(ProcessRole::Orchestrator, AutonomyMode::Bypass, egress).label(),
            "deny"
        );
    }
}

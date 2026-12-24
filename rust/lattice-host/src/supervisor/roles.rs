use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use lattice_base::runtime::lock;
use lattice_control_core::AtomicKillSwitch;
use lattice_harness_api::security::{AuditSink, IpcHandler, PolicyEngine, ProcessRole};
use lattice_ipc::{IpcServer, IpcServerConfig, IpcServerHandle, JsonlAuditSink};
use lattice_ipc_proto::current_uid;
use lattice_ipc_proto::{socket_path, IpcGuard, RouteTable, UidPeerAuthenticator, SOCKET_DIR_MODE};

use crate::gateway::harness::retrieval_models::RetrievalModels;

use super::role_handlers::{
    ComputerRoleHandler, RagMemoryRoleHandler, SandboxRoleHandler, COMPUTER_METHODS,
    RAG_MEMORY_METHODS, SANDBOX_METHODS,
};

pub const HARNESS_ROLES: [ProcessRole; 3] = [
    ProcessRole::RagMemoryWorker,
    ProcessRole::CodeSandboxWorker,
    ProcessRole::ComputerUseAgent,
];

pub const AUDIT_DIR: &str = "audit";

/// Methods that change the machine. They are refused when their audit event cannot be stored.
pub const RECORDED_METHODS: [&str; 3] = ["sandbox.exec", "patch.apply", "computer.step"];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RoleServerState {
    pub role: ProcessRole,
    pub socket: PathBuf,
    pub running: bool,
    pub error: Option<String>,
}

pub fn prepare_socket_dir(data_dir: &Path) -> std::io::Result<PathBuf> {
    let dir = socket_path(data_dir, ProcessRole::Orchestrator)
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_else(|| data_dir.join("ipc"));
    lattice_ipc_proto::fsutil::ensure_private_dir(&dir, SOCKET_DIR_MODE, current_uid())
        .map_err(std::io::Error::other)?;
    Ok(dir)
}

pub fn bootstrap_socket_dir_from_env() -> Option<std::io::Result<PathBuf>> {
    if !crate::worker_gateway::settings::GatewaySettings::current().harness_enabled() {
        return None;
    }
    let config = lattice_base::store::RuntimeConfig::from_env();
    Some(prepare_socket_dir(config.data_dir()))
}

pub fn methods_for(role: ProcessRole) -> &'static [&'static str] {
    match role {
        ProcessRole::RagMemoryWorker => &RAG_MEMORY_METHODS,
        ProcessRole::CodeSandboxWorker => &SANDBOX_METHODS,
        ProcessRole::ComputerUseAgent => &COMPUTER_METHODS,
        _ => &[],
    }
}

pub fn routes_for(role: ProcessRole) -> RouteTable {
    methods_for(role)
        .iter()
        .fold(RouteTable::new(), |routes, method| {
            if RECORDED_METHODS.contains(method) {
                routes.allow_recorded(method, ProcessRole::Orchestrator)
            } else {
                routes.allow(method, ProcessRole::Orchestrator)
            }
        })
}

pub struct RoleServers {
    data_dir: PathBuf,
    workspace_root: PathBuf,
    policy: Arc<dyn PolicyEngine>,
    kill_switch: AtomicKillSwitch,
    retrieval: Arc<RetrievalModels>,
    authenticator: Arc<UidPeerAuthenticator>,
    handles: tokio::sync::Mutex<BTreeMap<ProcessRole, IpcServerHandle>>,
    errors: Mutex<BTreeMap<ProcessRole, String>>,
}

impl RoleServers {
    pub fn new(
        data_dir: &Path,
        workspace_root: &Path,
        policy: Arc<dyn PolicyEngine>,
        kill_switch: AtomicKillSwitch,
        retrieval: Arc<RetrievalModels>,
    ) -> Self {
        let authenticator = Arc::new(UidPeerAuthenticator::new(current_uid()));
        authenticator.register(std::process::id(), ProcessRole::Orchestrator);
        Self {
            data_dir: data_dir.to_path_buf(),
            workspace_root: workspace_root.to_path_buf(),
            policy,
            kill_switch,
            retrieval,
            authenticator,
            handles: tokio::sync::Mutex::new(BTreeMap::new()),
            errors: Mutex::new(BTreeMap::new()),
        }
    }

    fn handler_for(&self, role: ProcessRole) -> Option<Arc<dyn IpcHandler>> {
        match role {
            ProcessRole::RagMemoryWorker => Some(Arc::new(RagMemoryRoleHandler::new(
                &self.data_dir,
                &self.workspace_root,
                Arc::clone(&self.retrieval),
            ))),
            ProcessRole::CodeSandboxWorker => Some(Arc::new(SandboxRoleHandler::new(
                &self.data_dir,
                &self.workspace_root,
                Arc::clone(&self.policy),
            ))),
            ProcessRole::ComputerUseAgent => Some(Arc::new(ComputerRoleHandler::new(
                &self.data_dir,
                Arc::clone(&self.policy),
                self.kill_switch.clone(),
            ))),
            _ => None,
        }
    }

    pub async fn start(&self) -> Vec<String> {
        let mut failures = Vec::new();
        if let Err(error) = prepare_socket_dir(&self.data_dir) {
            failures.push(format!("socket directory: {error}"));
            return failures;
        }
        let audit: Option<Arc<dyn AuditSink>> =
            JsonlAuditSink::open(&self.data_dir.join(AUDIT_DIR))
                .map(|sink| Arc::new(sink) as Arc<dyn AuditSink>)
                .map_err(|error| failures.push(format!("audit sink: {error}")))
                .ok();
        let mut handles = self.handles.lock().await;
        for role in HARNESS_ROLES {
            if handles.get(&role).is_some_and(IpcServerHandle::is_running) {
                continue;
            }
            let Some(handler) = self.handler_for(role) else {
                continue;
            };
            let guard = Arc::new(IpcGuard::new(
                role,
                current_uid(),
                Arc::clone(&self.policy),
                routes_for(role),
            ));
            let mut server = IpcServer::new(
                IpcServerConfig::new(&self.data_dir, role),
                guard,
                self.authenticator.clone(),
                handler,
            );
            if let Some(audit) = &audit {
                server = server.with_audit(Arc::clone(audit));
            }
            match server.start().await {
                Ok(handle) => {
                    lock(&self.errors).remove(&role);
                    handles.insert(role, handle);
                }
                Err(error) => {
                    let message = format!("{}: {error}", role.slug());
                    lock(&self.errors).insert(role, error.to_string());
                    failures.push(message);
                }
            }
        }
        failures
    }

    pub async fn shutdown(&self) {
        let drained: Vec<IpcServerHandle> = {
            let mut handles = self.handles.lock().await;
            std::mem::take(&mut *handles).into_values().collect()
        };
        for handle in drained {
            let _ = handle.shutdown().await;
        }
    }

    pub async fn snapshot(&self) -> Vec<RoleServerState> {
        let handles = self.handles.lock().await;
        let errors = lock(&self.errors).clone();
        HARNESS_ROLES
            .iter()
            .map(|role| RoleServerState {
                role: *role,
                socket: socket_path(&self.data_dir, *role),
                running: handles.get(role).is_some_and(IpcServerHandle::is_running),
                error: errors.get(role).cloned(),
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_socket_directory_is_private_and_every_role_has_routes() {
        let dir = tempfile::tempdir().expect("tempdir");
        let ipc = prepare_socket_dir(dir.path()).expect("prepare");
        assert!(ipc.is_dir());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&ipc).expect("meta").permissions().mode() & 0o777;
            assert_eq!(mode, SOCKET_DIR_MODE);
        }
        for role in HARNESS_ROLES {
            for method in methods_for(role) {
                assert!(routes_for(role).permits(method, ProcessRole::Orchestrator));
                assert!(!routes_for(role).permits(method, ProcessRole::Ui));
            }
        }
        assert!(methods_for(ProcessRole::Ui).is_empty());
        for method in RECORDED_METHODS {
            assert!(HARNESS_ROLES
                .into_iter()
                .any(|role| routes_for(role).requires_record(method)));
        }
        assert!(!routes_for(ProcessRole::RagMemoryWorker).requires_record("rag.retrieve"));
    }
}

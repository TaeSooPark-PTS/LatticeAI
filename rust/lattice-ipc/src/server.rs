use std::collections::BTreeMap;
use std::fs;
use std::os::unix::fs::{FileTypeExt, MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use lattice_harness::ipc::{
    read_frame, socket_path, write_frame, IpcGuard, SOCKET_DIR_MODE, SOCKET_MODE,
};
use lattice_harness::runtime::{lock, now_ms};
use lattice_harness_api::security::{
    AuditEvent, AuditSink, IpcEnvelope, IpcHandler, IpcReply, PeerAuthenticator, ProcessRole,
};
use lattice_harness_api::{ErrorClass, HarnessError, HarnessResult};
use serde_json::{json, Value};
use tokio::net::{UnixListener, UnixStream};
use tokio::sync::watch;
use tokio::task::{JoinHandle, JoinSet};

use crate::fsutil::{ensure_private_dir, storage};

#[derive(Debug, Clone)]
pub struct IpcServerConfig {
    pub socket_path: PathBuf,
    pub role: ProcessRole,
    pub expected_uid: u32,
}

impl IpcServerConfig {
    pub fn new(data_dir: &Path, role: ProcessRole) -> Self {
        Self {
            socket_path: socket_path(data_dir, role),
            role,
            expected_uid: crate::current_uid(),
        }
    }

    pub fn at_path(socket_path: impl Into<PathBuf>, role: ProcessRole) -> Self {
        Self {
            socket_path: socket_path.into(),
            role,
            expected_uid: crate::current_uid(),
        }
    }

    pub fn with_expected_uid(mut self, uid: u32) -> Self {
        self.expected_uid = uid;
        self
    }
}

pub struct IpcServer {
    config: IpcServerConfig,
    guard: Arc<IpcGuard>,
    authenticator: Arc<dyn PeerAuthenticator>,
    handler: Arc<dyn IpcHandler>,
    audit: Option<Arc<dyn AuditSink>>,
}

struct Shared {
    role: ProcessRole,
    expected_uid: u32,
    guard: Arc<IpcGuard>,
    authenticator: Arc<dyn PeerAuthenticator>,
    handler: Arc<dyn IpcHandler>,
    audit: Option<Arc<dyn AuditSink>>,
    live: Mutex<BTreeMap<u32, usize>>,
}

pub struct IpcServerHandle {
    path: PathBuf,
    stop: watch::Sender<bool>,
    task: Option<JoinHandle<()>>,
}

impl IpcServer {
    pub fn new(
        config: IpcServerConfig,
        guard: Arc<IpcGuard>,
        authenticator: Arc<dyn PeerAuthenticator>,
        handler: Arc<dyn IpcHandler>,
    ) -> Self {
        Self {
            config,
            guard,
            authenticator,
            handler,
            audit: None,
        }
    }

    pub fn with_audit(mut self, audit: Arc<dyn AuditSink>) -> Self {
        self.audit = Some(audit);
        self
    }

    pub async fn start(self) -> HarnessResult<IpcServerHandle> {
        let path = self.config.socket_path.clone();
        let own_uid = crate::current_uid();
        let parent = path
            .parent()
            .ok_or_else(|| HarnessError::invalid("socket path has no parent directory"))?;
        ensure_private_dir(parent, SOCKET_DIR_MODE, own_uid)?;
        clear_stale_socket(&path, own_uid)?;
        let listener = UnixListener::bind(&path)
            .map_err(|error| storage(&format!("bind {}", path.display()), error))?;
        fs::set_permissions(&path, fs::Permissions::from_mode(SOCKET_MODE))
            .map_err(|error| storage(&format!("chmod {}", path.display()), error))?;
        let inode = fs::symlink_metadata(&path)
            .map(|metadata| (metadata.dev(), metadata.ino()))
            .map_err(|error| storage(&format!("inspect {}", path.display()), error))?;
        let shared = Arc::new(Shared {
            role: self.config.role,
            expected_uid: self.config.expected_uid,
            guard: self.guard,
            authenticator: self.authenticator,
            handler: self.handler,
            audit: self.audit,
            live: Mutex::new(BTreeMap::new()),
        });
        let (stop, stopped) = watch::channel(false);
        let task = tokio::spawn(accept_loop(listener, shared, stopped, path.clone(), inode));
        Ok(IpcServerHandle {
            path,
            stop,
            task: Some(task),
        })
    }
}

impl IpcServerHandle {
    pub fn socket_path(&self) -> &Path {
        &self.path
    }

    pub fn is_running(&self) -> bool {
        self.task.as_ref().is_some_and(|task| !task.is_finished())
    }

    pub async fn shutdown(mut self) -> HarnessResult<()> {
        let _ = self.stop.send(true);
        if let Some(task) = self.task.take() {
            task.await
                .map_err(|error| HarnessError::internal(format!("ipc server task: {error}")))?;
        }
        Ok(())
    }
}

impl Drop for IpcServerHandle {
    fn drop(&mut self) {
        let _ = self.stop.send(true);
    }
}

fn clear_stale_socket(path: &Path, own_uid: u32) -> HarnessResult<()> {
    let metadata = match fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(storage(&format!("inspect {}", path.display()), error)),
    };
    if !metadata.file_type().is_socket() {
        return Err(HarnessError::invalid(format!(
            "{} exists and is not a socket",
            path.display()
        )));
    }
    if metadata.uid() != own_uid {
        return Err(HarnessError::denied(
            "ipc",
            format!("{} is owned by another user", path.display()),
        ));
    }
    if std::os::unix::net::UnixStream::connect(path).is_ok() {
        return Err(HarnessError::invalid(format!(
            "{} is already served by a live process",
            path.display()
        )));
    }
    fs::remove_file(path).map_err(|error| storage(&format!("unlink {}", path.display()), error))
}

async fn accept_loop(
    listener: UnixListener,
    shared: Arc<Shared>,
    mut stopped: watch::Receiver<bool>,
    path: PathBuf,
    inode: (u64, u64),
) {
    let mut connections = JoinSet::new();
    loop {
        tokio::select! {
            changed = stopped.changed() => {
                if changed.is_err() || *stopped.borrow() {
                    break;
                }
            }
            accepted = listener.accept() => {
                match accepted {
                    Ok((stream, _)) => {
                        connections.spawn(serve_connection(shared.clone(), stream));
                    }
                    Err(error) => {
                        shared.audit_event(None, "ipc_accept", "error", json!({"error": error.to_string()}));
                        tokio::time::sleep(Duration::from_millis(50)).await;
                    }
                }
            }
            Some(_) = connections.join_next(), if !connections.is_empty() => {}
        }
    }
    connections.abort_all();
    while connections.join_next().await.is_some() {}
    drop(listener);
    let still_ours = fs::symlink_metadata(&path)
        .map(|metadata| (metadata.dev(), metadata.ino()) == inode)
        .unwrap_or(false);
    if still_ours {
        let _ = fs::remove_file(&path);
    }
}

async fn serve_connection(shared: Arc<Shared>, mut stream: UnixStream) {
    let credentials = match stream.peer_cred() {
        Ok(credentials) => credentials,
        Err(error) => {
            shared.audit_event(
                None,
                "ipc_connect",
                "deny",
                json!({"error": error.to_string()}),
            );
            return;
        }
    };
    let uid = credentials.uid();
    if uid != shared.expected_uid {
        shared.audit_event(
            None,
            "ipc_connect",
            "deny",
            json!({"reason": "uid mismatch", "uid": uid}),
        );
        return;
    }
    let Some(pid) = credentials
        .pid()
        .and_then(|pid| u32::try_from(pid).ok())
        .filter(|pid| *pid > 0)
    else {
        shared.audit_event(
            None,
            "ipc_connect",
            "deny",
            json!({"reason": "peer pid unavailable"}),
        );
        return;
    };
    shared.enter(pid);
    let (mut reader, mut writer) = stream.split();
    loop {
        let envelope: IpcEnvelope = match read_frame(&mut reader).await {
            Ok(Some(envelope)) => envelope,
            Ok(None) => break,
            Err(error) => {
                shared.audit_event(
                    None,
                    "ipc_frame",
                    "deny",
                    json!({"pid": pid, "error": error.to_string()}),
                );
                break;
            }
        };
        let sequence = envelope.sequence;
        let (result, close) = shared.dispatch(pid, uid, envelope).await;
        let reply = IpcReply { sequence, result };
        if write_frame(&mut writer, &reply).await.is_err() || close {
            break;
        }
    }
    shared.leave(pid);
}

impl Shared {
    fn enter(&self, pid: u32) {
        let mut live = lock(&self.live);
        let next = live.get(&pid).copied().unwrap_or(0) + 1;
        live.insert(pid, next);
    }

    fn leave(&self, pid: u32) {
        let mut live = lock(&self.live);
        let remaining = live.get(&pid).copied().unwrap_or(1).saturating_sub(1);
        if remaining == 0 {
            live.remove(&pid);
            self.guard.forget_peer(pid);
        } else {
            live.insert(pid, remaining);
        }
    }

    fn audit_event(&self, actor: Option<ProcessRole>, action: &str, decision: &str, detail: Value) {
        if let Some(audit) = &self.audit {
            audit.record(AuditEvent {
                at_ms: now_ms(),
                actor: actor.unwrap_or(self.role),
                run_id: None,
                action: action.to_string(),
                decision: decision.to_string(),
                detail,
            });
        }
    }

    async fn dispatch(
        &self,
        pid: u32,
        uid: u32,
        envelope: IpcEnvelope,
    ) -> (Result<Value, HarnessError>, bool) {
        let detail = json!({
            "pid": pid,
            "sender": envelope.sender,
            "target": envelope.target,
            "method": envelope.method,
            "sequence": envelope.sequence,
        });
        let peer = match self.authenticator.authenticate(pid, uid, envelope.sender) {
            Ok(peer) => peer,
            Err(error) => {
                self.audit_event(
                    Some(envelope.sender),
                    "ipc_call",
                    "deny",
                    with_error(detail, &error),
                );
                return (Err(error), true);
            }
        };
        let now = now_ms();
        if let Err(error) = self.guard.admit(&peer, &envelope, now) {
            let close = error.class() == ErrorClass::Policy;
            self.audit_event(
                Some(peer.role),
                "ipc_call",
                "deny",
                with_error(detail, &error),
            );
            return (Err(error), close);
        }
        self.audit_event(Some(peer.role), "ipc_call", "allow", detail);
        let method = envelope.method.clone();
        let deadline = envelope.deadline_ms;
        let handled = self.handler.handle(peer, envelope);
        if deadline == 0 {
            return (handled.await, false);
        }
        let budget = deadline.saturating_sub(now);
        match tokio::time::timeout(Duration::from_millis(budget), handled).await {
            Ok(result) => (result, false),
            Err(_) => (
                Err(HarnessError::Timeout {
                    operation: format!("ipc {method}"),
                    millis: budget,
                }),
                false,
            ),
        }
    }
}

fn with_error(mut detail: Value, error: &HarnessError) -> Value {
    if let Some(object) = detail.as_object_mut() {
        object.insert("error".into(), json!(error.to_string()));
    }
    detail
}

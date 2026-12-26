use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use lattice_base::runtime::{lock, now_ms};
use lattice_harness_api::security::{
    AuditEvent, AuditSink, IpcEnvelope, IpcHandler, IpcReply, PeerAuthenticator, ProcessRole,
};
use lattice_harness_api::{ErrorClass, HarnessError, HarnessResult};
use lattice_ipc_proto::{read_frame, socket_path, write_frame, IpcGuard};
use serde_json::{json, Value};
use tokio::sync::watch;
use tokio::task::{JoinHandle, JoinSet};

use crate::transport::{credentials, Listener, Stream};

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
            expected_uid: lattice_ipc_proto::current_uid(),
        }
    }

    pub fn at_path(socket_path: impl Into<PathBuf>, role: ProcessRole) -> Self {
        Self {
            socket_path: socket_path.into(),
            role,
            expected_uid: lattice_ipc_proto::current_uid(),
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
        let listener = Listener::bind(&path, lattice_ipc_proto::current_uid())?;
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
        let task = lattice_base::resource::tasks::spawn_service(
            "ipc.accept",
            lattice_base::resource::WorkClass::Interactive,
            accept_loop(listener, shared, stopped),
        );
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

async fn accept_loop(
    mut listener: Listener,
    shared: Arc<Shared>,
    mut stopped: watch::Receiver<bool>,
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
                    Ok(stream) => {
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
}

async fn serve_connection(shared: Arc<Shared>, stream: Stream) {
    let (pid, uid) = match credentials(&stream) {
        Ok(identity) => identity,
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
    if uid != shared.expected_uid {
        shared.audit_event(
            None,
            "ipc_connect",
            "deny",
            json!({"reason": "uid mismatch", "uid": uid}),
        );
        return;
    }
    shared.enter(pid);
    let (mut reader, mut writer) = tokio::io::split(stream);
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

fn call_event(actor: ProcessRole, action: &str, decision: &str, detail: Value) -> AuditEvent {
    AuditEvent {
        at_ms: now_ms(),
        actor,
        run_id: None,
        action: action.to_string(),
        decision: decision.to_string(),
        detail,
    }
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
            audit.record(call_event(
                actor.unwrap_or(self.role),
                action,
                decision,
                detail,
            ));
        }
    }

    async fn store_allowed_call(&self, actor: ProcessRole, detail: Value) -> HarnessResult<()> {
        let audit = self
            .audit
            .clone()
            .ok_or_else(|| HarnessError::denied("ipc", "the audit log is not available"))?;
        let event = call_event(actor, "ipc_call", "allow", detail);
        tokio::task::spawn_blocking(move || audit.record_before_action(event))
            .await
            .map_err(|error| HarnessError::internal(format!("audit write: {error}")))?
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
        if self.guard.requires_record(&envelope.method) {
            if let Err(error) = self.store_allowed_call(peer.role, detail).await {
                return (Err(error), false);
            }
        } else {
            self.audit_event(Some(peer.role), "ipc_call", "allow", detail);
        }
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

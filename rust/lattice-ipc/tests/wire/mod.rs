#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

#[path = "../common/mod.rs"]
mod common;

#[cfg(windows)]
use crate as lattice_ipc;
#[cfg(windows)]
use crate::transport::{connect as connect_stream, Stream};
use common::policy;
use lattice_harness_api::contract::IPC;
use lattice_harness_api::security::{
    AuditEvent, AuditSink, IpcEnvelope, IpcHandler, IpcPeer, IpcReply, IpcTransport, ProcessRole,
};
use lattice_harness_api::{BoxFuture, HarnessError, HarnessResult, API_VERSION};
use lattice_ipc::{IpcClient, IpcServer, IpcServerConfig, IpcServerHandle};
use lattice_ipc_proto::current_uid;
use lattice_ipc_proto::{
    read_frame, socket_path, write_frame, IpcGuard, RouteTable, UidPeerAuthenticator,
    MAX_FRAME_BYTES,
};
use serde_json::{json, Value};
use tokio::io::AsyncWriteExt;
#[cfg(unix)]
type Stream = tokio::net::UnixStream;

#[cfg(unix)]
async fn connect_stream(path: &Path) -> std::io::Result<Stream> {
    Stream::connect(path).await
}

#[derive(Default)]
struct CollectingAudit {
    events: Mutex<Vec<AuditEvent>>,
    full: AtomicBool,
}

impl CollectingAudit {
    fn events(&self) -> Vec<AuditEvent> {
        self.events
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }
}

impl AuditSink for CollectingAudit {
    fn record(&self, event: AuditEvent) {
        self.events
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .push(event);
    }

    fn record_before_action(&self, event: AuditEvent) -> HarnessResult<()> {
        if self.full.load(Ordering::SeqCst) {
            return Err(HarnessError::Storage {
                detail: "full".into(),
            });
        }
        self.record(event);
        Ok(())
    }
}

struct EchoHandler;

impl IpcHandler for EchoHandler {
    fn handle<'a>(
        &'a self,
        peer: IpcPeer,
        envelope: IpcEnvelope,
    ) -> BoxFuture<'a, HarnessResult<Value>> {
        Box::pin(async move {
            if envelope.method == "run.slow" {
                tokio::time::sleep(Duration::from_millis(2_000)).await;
            }
            Ok(json!({
                "echo": envelope.payload,
                "role": peer.role,
                "pid": peer.pid,
                "sequence": envelope.sequence,
            }))
        })
    }
}

fn short_tempdir() -> tempfile::TempDir {
    let mut builder = tempfile::Builder::new();
    builder.prefix("lipc");
    #[cfg(unix)]
    let fixture = builder.tempdir_in("/tmp");
    #[cfg(windows)]
    let fixture = builder.tempdir();
    fixture.expect("tempdir")
}

async fn start(
    root: &Path,
    expected_uid: Option<u32>,
    audit: Option<Arc<CollectingAudit>>,
) -> IpcServerHandle {
    let guard = Arc::new(IpcGuard::new(
        ProcessRole::Orchestrator,
        current_uid(),
        policy(root),
        RouteTable::new()
            .allow("run.start", ProcessRole::Ui)
            .allow("run.slow", ProcessRole::Ui)
            .allow_recorded("run.act", ProcessRole::Ui),
    ));
    let authenticator = Arc::new(UidPeerAuthenticator::new(current_uid()));
    authenticator.register(std::process::id(), ProcessRole::Ui);
    let mut config = IpcServerConfig::new(root, ProcessRole::Orchestrator);
    if let Some(uid) = expected_uid {
        config = config.with_expected_uid(uid);
    }
    let mut server = IpcServer::new(config, guard, authenticator, Arc::new(EchoHandler));
    if let Some(audit) = audit {
        server = server.with_audit(audit);
    }
    server.start().await.expect("server starts")
}

fn raw_envelope(sequence: u64, sender: ProcessRole) -> IpcEnvelope {
    IpcEnvelope {
        version: API_VERSION,
        minor: IPC.current.minor,
        sequence,
        sender,
        target: ProcessRole::Orchestrator,
        method: "run.start".into(),
        run_id: None,
        deadline_ms: 0,
        payload: json!({"n": sequence}),
    }
}

async fn exchange(stream: &mut Stream, envelope: &IpcEnvelope) -> Option<IpcReply> {
    write_frame(stream, envelope).await.expect("write");
    read_frame(stream).await.expect("read")
}

async fn closed(stream: &mut Stream) -> bool {
    let next: HarnessResult<Option<IpcReply>> = read_frame(stream).await;
    matches!(next, Ok(None) | Err(_))
}

#[tokio::test]
async fn round_trip_over_a_temp_dir_socket() {
    let root = short_tempdir();
    let server = start(root.path(), None, None).await;
    let path = socket_path(root.path(), ProcessRole::Orchestrator);
    assert_eq!(server.socket_path(), path.as_path());
    #[cfg(unix)]
    {
        let socket_mode = std::fs::metadata(&path)
            .expect("socket")
            .permissions()
            .mode()
            & 0o777;
        let dir_mode = std::fs::metadata(path.parent().expect("dir"))
            .expect("dir")
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(socket_mode, 0o600);
        assert_eq!(dir_mode, 0o700);
    }
    #[cfg(windows)]
    assert!(!path.exists());

    let client = IpcClient::new(root.path(), ProcessRole::Ui, ProcessRole::Orchestrator);
    let first = client
        .request(
            "run.start",
            None,
            Duration::from_secs(5),
            json!({"goal": "a"}),
        )
        .await
        .expect("first call");
    let first_sequence = client.last_sequence();
    let second = client
        .request(
            "run.start",
            None,
            Duration::from_secs(5),
            json!({"goal": "b"}),
        )
        .await
        .expect("second call");
    assert_eq!(first["echo"], json!({"goal": "a"}));
    assert_eq!(second["echo"], json!({"goal": "b"}));
    assert_eq!(first["role"], json!("ui"));
    assert_eq!(first["pid"], json!(std::process::id()));
    assert!(client.last_sequence() > first_sequence);
    assert!(second["sequence"].as_u64() > first["sequence"].as_u64());

    let reconnect = IpcClient::new(root.path(), ProcessRole::Ui, ProcessRole::Orchestrator);
    reconnect
        .request("run.start", None, Duration::from_secs(5), json!({}))
        .await
        .expect("second client");

    server.shutdown().await.expect("shutdown");
    assert!(!path.exists());
}

#[tokio::test]
async fn replayed_sequence_is_rejected_and_the_connection_closed() {
    let root = short_tempdir();
    let server = start(root.path(), None, None).await;
    let mut stream = connect_stream(server.socket_path()).await.expect("connect");
    let accepted = exchange(
        &mut stream,
        &raw_envelope(1_000_000_000_000, ProcessRole::Ui),
    )
    .await
    .expect("reply");
    assert!(accepted.result.is_ok());
    let replayed = exchange(
        &mut stream,
        &raw_envelope(1_000_000_000_000, ProcessRole::Ui),
    )
    .await
    .expect("reply");
    assert!(matches!(
        replayed.result,
        Err(HarnessError::PolicyDenied { .. })
    ));
    assert!(closed(&mut stream).await);
    server.shutdown().await.expect("shutdown");
}

#[tokio::test]
async fn wrong_role_sender_is_rejected() {
    let root = short_tempdir();
    let audit = Arc::new(CollectingAudit::default());
    let server = start(root.path(), None, Some(audit.clone())).await;
    let mut stream = connect_stream(server.socket_path()).await.expect("connect");
    let reply = exchange(&mut stream, &raw_envelope(1, ProcessRole::ModelBackend))
        .await
        .expect("reply");
    assert!(matches!(
        reply.result,
        Err(HarnessError::PolicyDenied { .. })
    ));
    assert!(closed(&mut stream).await);
    assert!(audit
        .events()
        .iter()
        .any(|event| event.decision == "deny" && event.actor == ProcessRole::ModelBackend));

    let client = IpcClient::new(
        root.path(),
        ProcessRole::ModelBackend,
        ProcessRole::Orchestrator,
    );
    let denied = client
        .request("run.start", None, Duration::from_secs(5), json!({}))
        .await;
    assert!(matches!(denied, Err(HarnessError::PolicyDenied { .. })));
    server.shutdown().await.expect("shutdown");
}

#[tokio::test]
async fn an_action_runs_only_after_its_audit_event_is_stored() {
    let act = |root: std::path::PathBuf| async move {
        IpcClient::new(&root, ProcessRole::Ui, ProcessRole::Orchestrator)
            .request("run.act", None, Duration::from_secs(5), json!({}))
            .await
    };
    let root = short_tempdir();
    let audit = Arc::new(CollectingAudit::default());
    let server = start(root.path(), None, Some(audit.clone())).await;
    assert!(act(root.path().to_path_buf()).await.is_ok());
    assert_eq!(audit.events().len(), 1);
    audit.full.store(true, Ordering::SeqCst);
    assert!(matches!(
        act(root.path().to_path_buf()).await,
        Err(HarnessError::Storage { .. })
    ));
    assert_eq!(audit.events().len(), 1);
    server.shutdown().await.expect("shutdown");

    let root = short_tempdir();
    let unaudited = start(root.path(), None, None).await;
    assert!(matches!(
        act(root.path().to_path_buf()).await,
        Err(HarnessError::PolicyDenied { .. })
    ));
    unaudited.shutdown().await.expect("shutdown");
}

#[tokio::test]
async fn oversize_frame_closes_the_connection() {
    let root = short_tempdir();
    let server = start(root.path(), None, None).await;
    let mut stream = connect_stream(server.socket_path()).await.expect("connect");
    let header = ((MAX_FRAME_BYTES + 1) as u32).to_be_bytes();
    stream.write_all(&header).await.expect("header");
    stream.flush().await.expect("flush");
    assert!(closed(&mut stream).await);
    server.shutdown().await.expect("shutdown");
}

#[tokio::test]
async fn uid_mismatch_closes_before_any_frame_is_read() {
    let root = short_tempdir();
    let audit = Arc::new(CollectingAudit::default());
    let server = start(
        root.path(),
        Some(current_uid().wrapping_add(1)),
        Some(audit.clone()),
    )
    .await;
    let mut stream = connect_stream(server.socket_path()).await.expect("connect");
    assert!(closed(&mut stream).await);
    let client = IpcClient::new(root.path(), ProcessRole::Ui, ProcessRole::Orchestrator);
    let failed = client
        .request("run.start", None, Duration::from_secs(5), json!({}))
        .await;
    assert!(matches!(failed, Err(HarnessError::Ipc { .. })));
    let events = audit.events();
    assert!(events.iter().all(|event| event.action == "ipc_connect"));
    assert!(events
        .iter()
        .any(|event| event.detail["reason"] == json!("uid mismatch")));
    server.shutdown().await.expect("shutdown");
}

#[tokio::test]
async fn deadlines_are_enforced_by_client_and_server() {
    let root = short_tempdir();
    let server = start(root.path(), None, None).await;
    let client = IpcClient::new(root.path(), ProcessRole::Ui, ProcessRole::Orchestrator);
    let slow = client
        .request("run.slow", None, Duration::from_millis(150), json!({}))
        .await;
    assert!(matches!(slow, Err(HarnessError::Timeout { .. })));
    let mut expired = client.envelope("run.start", None, Duration::from_millis(0), json!({}));
    expired.deadline_ms = 1;
    assert!(matches!(
        client.call(expired).await,
        Err(HarnessError::Timeout { .. })
    ));
    let after = client
        .request(
            "run.start",
            None,
            Duration::from_secs(5),
            json!({"ok": true}),
        )
        .await
        .expect("client recovers after a timeout");
    assert_eq!(after["echo"], json!({"ok": true}));
    server.shutdown().await.expect("shutdown");
}

#[tokio::test]
async fn client_refuses_envelopes_for_another_route() {
    let root = short_tempdir();
    let client = IpcClient::new(root.path(), ProcessRole::Ui, ProcessRole::Orchestrator);
    let mut envelope = client.envelope("run.start", None, Duration::from_secs(1), json!({}));
    envelope.sender = ProcessRole::Orchestrator;
    assert!(matches!(
        client.call(envelope).await,
        Err(HarnessError::InvalidInput { .. })
    ));
    let missing = client
        .request("run.start", None, Duration::from_secs(1), json!({}))
        .await;
    assert!(matches!(missing, Err(HarnessError::Ipc { .. })));
}

#[cfg(unix)]
#[tokio::test]
async fn stale_sockets_are_replaced_but_live_or_foreign_files_are_not() {
    let root = short_tempdir();
    let path = socket_path(root.path(), ProcessRole::Orchestrator);
    std::fs::create_dir_all(path.parent().expect("dir")).expect("dir");
    drop(std::os::unix::net::UnixListener::bind(&path).expect("stale"));
    assert!(path.exists());
    let server = start(root.path(), None, None).await;

    let guard = Arc::new(IpcGuard::new(
        ProcessRole::Orchestrator,
        current_uid(),
        policy(root.path()),
        RouteTable::new(),
    ));
    let second = IpcServer::new(
        IpcServerConfig::new(root.path(), ProcessRole::Orchestrator),
        guard.clone(),
        Arc::new(UidPeerAuthenticator::new(current_uid())),
        Arc::new(EchoHandler),
    )
    .start()
    .await;
    assert!(second.is_err());
    assert!(server.is_running());
    server.shutdown().await.expect("shutdown");

    std::fs::write(&path, b"not a socket").expect("file");
    let blocked = IpcServer::new(
        IpcServerConfig::new(root.path(), ProcessRole::Orchestrator),
        guard,
        Arc::new(UidPeerAuthenticator::new(current_uid())),
        Arc::new(EchoHandler),
    )
    .start()
    .await;
    assert!(matches!(blocked, Err(HarnessError::InvalidInput { .. })));
    assert!(path.exists());
}

#[cfg(windows)]
#[tokio::test]
async fn process_local_endpoint_cannot_be_rebound_until_shutdown() {
    let root = short_tempdir();
    let path = socket_path(root.path(), ProcessRole::Orchestrator);
    let server = start(root.path(), None, None).await;
    assert!(!path.exists());
    let guard = Arc::new(IpcGuard::new(
        ProcessRole::Orchestrator,
        current_uid(),
        policy(root.path()),
        RouteTable::new(),
    ));
    let second = IpcServer::new(
        IpcServerConfig::new(root.path(), ProcessRole::Orchestrator),
        guard,
        Arc::new(UidPeerAuthenticator::new(current_uid())),
        Arc::new(EchoHandler),
    )
    .start()
    .await;
    assert!(matches!(second, Err(HarnessError::InvalidInput { .. })));
    assert!(server.is_running());
    server.shutdown().await.expect("shutdown");
    assert!(connect_stream(&path).await.is_err());
    start(root.path(), None, None)
        .await
        .shutdown()
        .await
        .expect("restart");
}

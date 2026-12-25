pub mod engine;
pub mod fsutil;

use std::collections::{BTreeMap, BTreeSet};

/// Returns the effective Unix UID of the current process for IPC peer authentication.
#[cfg(unix)]
pub fn current_uid() -> u32 {
    // SAFETY: `libc::getuid` is an infallible, thread-safe POSIX syscall with no preconditions.
    unsafe { libc::getuid() }
}

#[cfg(windows)]
pub fn current_uid() -> u32 {
    std::process::id()
}
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use lattice_harness_api::contract::{Version, IPC};
use lattice_harness_api::security::{
    ActionKind, ActionRequest, AutonomyMode, IpcEnvelope, IpcPeer, PeerAuthenticator, PolicyEngine,
    ProcessRole,
};
use lattice_harness_api::{HarnessError, HarnessResult};
use serde::de::DeserializeOwned;
use serde::Serialize;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

pub const MAX_FRAME_BYTES: usize = 8 * 1024 * 1024;
pub const SOCKET_DIR_MODE: u32 = 0o700;
pub const SOCKET_MODE: u32 = 0o600;
pub const SOCKET_DIR_NAME: &str = "ipc";

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

pub fn socket_path(data_dir: &Path, role: ProcessRole) -> PathBuf {
    data_dir
        .join(SOCKET_DIR_NAME)
        .join(format!("{}.sock", role.slug()))
}

pub fn encode_frame<T: Serialize>(value: &T) -> HarnessResult<Vec<u8>> {
    let body = serde_json::to_vec(value)
        .map_err(|error| HarnessError::ipc(format!("encode failed: {error}")))?;
    if body.len() > MAX_FRAME_BYTES {
        return Err(HarnessError::ipc(format!(
            "frame of {} bytes exceeds the {MAX_FRAME_BYTES} byte limit",
            body.len()
        )));
    }
    let mut frame = Vec::with_capacity(body.len() + 4);
    frame.extend_from_slice(&(body.len() as u32).to_be_bytes());
    frame.extend_from_slice(&body);
    Ok(frame)
}

pub fn decode_frame<T: DeserializeOwned>(bytes: &[u8]) -> HarnessResult<Option<(T, usize)>> {
    if bytes.len() < 4 {
        return Ok(None);
    }
    let length = u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]) as usize;
    if length > MAX_FRAME_BYTES {
        return Err(HarnessError::ipc(format!(
            "frame of {length} bytes exceeds the {MAX_FRAME_BYTES} byte limit"
        )));
    }
    if bytes.len() < 4 + length {
        return Ok(None);
    }
    let value = serde_json::from_slice(&bytes[4..4 + length])
        .map_err(|error| HarnessError::ipc(format!("decode failed: {error}")))?;
    Ok(Some((value, 4 + length)))
}

pub async fn write_frame<W, T>(writer: &mut W, value: &T) -> HarnessResult<()>
where
    W: AsyncWrite + Unpin,
    T: Serialize,
{
    let frame = encode_frame(value)?;
    writer
        .write_all(&frame)
        .await
        .map_err(|error| HarnessError::ipc(format!("write failed: {error}")))?;
    writer
        .flush()
        .await
        .map_err(|error| HarnessError::ipc(format!("flush failed: {error}")))
}

pub async fn read_frame<R, T>(reader: &mut R) -> HarnessResult<Option<T>>
where
    R: AsyncRead + Unpin,
    T: DeserializeOwned,
{
    let mut header = [0u8; 4];
    match reader.read_exact(&mut header).await {
        Ok(_) => {}
        Err(error) if error.kind() == std::io::ErrorKind::UnexpectedEof => return Ok(None),
        Err(error) => return Err(HarnessError::ipc(format!("read failed: {error}"))),
    }
    let length = u32::from_be_bytes(header) as usize;
    if length > MAX_FRAME_BYTES {
        return Err(HarnessError::ipc(format!(
            "frame of {length} bytes exceeds the {MAX_FRAME_BYTES} byte limit"
        )));
    }
    let mut body = vec![0u8; length];
    reader
        .read_exact(&mut body)
        .await
        .map_err(|error| HarnessError::ipc(format!("read failed: {error}")))?;
    serde_json::from_slice(&body)
        .map(Some)
        .map_err(|error| HarnessError::ipc(format!("decode failed: {error}")))
}

#[derive(Debug, Clone, Default)]
pub struct RouteTable {
    routes: BTreeMap<String, BTreeSet<ProcessRole>>,
    recorded: BTreeSet<String>,
}

impl RouteTable {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn allow(mut self, method: &str, caller: ProcessRole) -> Self {
        self.routes
            .entry(method.to_string())
            .or_default()
            .insert(caller);
        self
    }

    /// Allows a method that acts on the machine: a call runs only after its audit event is stored.
    pub fn allow_recorded(mut self, method: &str, caller: ProcessRole) -> Self {
        self.recorded.insert(method.to_string());
        self.allow(method, caller)
    }

    pub fn requires_record(&self, method: &str) -> bool {
        self.recorded.contains(method)
    }

    pub fn permits(&self, method: &str, caller: ProcessRole) -> bool {
        self.routes
            .get(method)
            .is_some_and(|callers| callers.contains(&caller))
    }
}

pub struct IpcGuard {
    own_role: ProcessRole,
    own_uid: u32,
    policy: Arc<dyn PolicyEngine>,
    routes: RouteTable,
    sequences: Mutex<BTreeMap<u32, u64>>,
}

impl IpcGuard {
    pub fn new(
        own_role: ProcessRole,
        own_uid: u32,
        policy: Arc<dyn PolicyEngine>,
        routes: RouteTable,
    ) -> Self {
        Self {
            own_role,
            own_uid,
            policy,
            routes,
            sequences: Mutex::new(BTreeMap::new()),
        }
    }

    pub fn admit(&self, peer: &IpcPeer, envelope: &IpcEnvelope, now_ms: u64) -> HarnessResult<()> {
        IPC.agree(Version::new(envelope.version, envelope.minor))
            .map_err(|mismatch| HarnessError::ipc(mismatch.to_string()))?;
        if peer.uid != self.own_uid {
            return Err(HarnessError::denied(
                "ipc",
                "peer runs under a different user",
            ));
        }
        if envelope.sender != peer.role {
            return Err(HarnessError::denied(
                "ipc",
                "sender does not match the authenticated role",
            ));
        }
        if envelope.target != self.own_role {
            return Err(HarnessError::denied(
                "ipc",
                "envelope is addressed to another role",
            ));
        }
        if !self.routes.permits(&envelope.method, peer.role) {
            return Err(HarnessError::denied(
                "ipc",
                format!("{} may not call {}", peer.role.slug(), envelope.method),
            ));
        }
        let request = ActionRequest {
            actor: peer.role,
            run_id: envelope.run_id.clone(),
            autonomy: AutonomyMode::Strict,
            kind: ActionKind::IpcCall {
                target: self.own_role,
                method: envelope.method.clone(),
            },
            context: serde_json::Value::Null,
        };
        if !self.policy.evaluate(&request).is_allowed() {
            return Err(HarnessError::denied(
                "ipc",
                "the call matrix forbids this route",
            ));
        }
        if envelope.deadline_ms != 0 && envelope.deadline_ms < now_ms {
            return Err(HarnessError::Timeout {
                operation: format!("ipc {}", envelope.method),
                millis: now_ms - envelope.deadline_ms,
            });
        }
        let mut sequences = lock(&self.sequences);
        if let Some(last) = sequences.get(&peer.pid) {
            if envelope.sequence <= *last {
                return Err(HarnessError::denied(
                    "ipc",
                    "sequence replayed or out of order",
                ));
            }
        }
        sequences.insert(peer.pid, envelope.sequence);
        Ok(())
    }

    pub fn requires_record(&self, method: &str) -> bool {
        self.routes.requires_record(method)
    }

    pub fn forget_peer(&self, pid: u32) {
        lock(&self.sequences).remove(&pid);
    }
}

pub struct UidPeerAuthenticator {
    own_uid: u32,
    registered: Mutex<BTreeMap<u32, ProcessRole>>,
}

impl UidPeerAuthenticator {
    pub fn new(own_uid: u32) -> Self {
        Self {
            own_uid,
            registered: Mutex::new(BTreeMap::new()),
        }
    }

    pub fn register(&self, pid: u32, role: ProcessRole) {
        lock(&self.registered).insert(pid, role);
    }

    pub fn unregister(&self, pid: u32) {
        lock(&self.registered).remove(&pid);
    }
}

impl PeerAuthenticator for UidPeerAuthenticator {
    fn authenticate(&self, pid: u32, uid: u32, claimed: ProcessRole) -> HarnessResult<IpcPeer> {
        if uid != self.own_uid {
            return Err(HarnessError::denied(
                "ipc",
                "peer runs under a different user",
            ));
        }
        match lock(&self.registered).get(&pid) {
            Some(role) if *role == claimed => Ok(IpcPeer {
                pid,
                uid,
                role: claimed,
            }),
            Some(_) => Err(HarnessError::denied(
                "ipc",
                "peer claims a role it was not started as",
            )),
            None => Err(HarnessError::denied(
                "ipc",
                "peer process is not supervised",
            )),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lattice_harness_api::security::{PolicyDecision, PrivilegeManifest};
    use lattice_harness_api::API_VERSION;
    use serde_json::json;

    struct AllowAllPolicy;

    impl PolicyEngine for AllowAllPolicy {
        fn evaluate(&self, _request: &ActionRequest) -> PolicyDecision {
            PolicyDecision::Allow
        }

        fn manifest(&self, _role: ProcessRole) -> Option<PrivilegeManifest> {
            None
        }
    }

    fn envelope(sequence: u64, sender: ProcessRole, method: &str) -> IpcEnvelope {
        IpcEnvelope {
            version: API_VERSION,
            minor: IPC.current.minor,
            sequence,
            sender,
            target: ProcessRole::Orchestrator,
            method: method.to_string(),
            run_id: None,
            deadline_ms: 0,
            payload: json!({"ok": true}),
        }
    }

    fn guard() -> IpcGuard {
        let policy: Arc<dyn PolicyEngine> = Arc::new(AllowAllPolicy);
        IpcGuard::new(
            ProcessRole::Orchestrator,
            501,
            policy,
            RouteTable::new().allow("run.start", ProcessRole::Ui),
        )
    }

    #[test]
    fn frames_round_trip_and_wait_for_more_bytes() {
        let sent = envelope(1, ProcessRole::Ui, "run.start");
        let frame = encode_frame(&sent).expect("encode");
        let partial: Option<(IpcEnvelope, usize)> =
            decode_frame(&frame[..frame.len() - 1]).expect("partial");
        assert!(partial.is_none());
        let (received, used): (IpcEnvelope, usize) =
            decode_frame(&frame).expect("decode").expect("complete");
        assert_eq!(received, sent);
        assert_eq!(used, frame.len());
    }

    #[test]
    fn admission_checks_uid_role_route_and_sequence() {
        let guard = guard();
        let peer = IpcPeer {
            pid: 42,
            uid: 501,
            role: ProcessRole::Ui,
        };
        assert!(guard
            .admit(&peer, &envelope(1, ProcessRole::Ui, "run.start"), 0)
            .is_ok());
        assert!(guard
            .admit(&peer, &envelope(1, ProcessRole::Ui, "run.start"), 0)
            .is_err());
        assert!(guard
            .admit(&peer, &envelope(2, ProcessRole::Ui, "secrets.get"), 0)
            .is_err());
        assert!(guard
            .admit(
                &peer,
                &envelope(3, ProcessRole::ModelBackend, "run.start"),
                0
            )
            .is_err());
        let stranger = IpcPeer {
            pid: 43,
            uid: 502,
            role: ProcessRole::Ui,
        };
        assert!(guard
            .admit(&stranger, &envelope(1, ProcessRole::Ui, "run.start"), 0)
            .is_err());
    }

    #[test]
    fn a_frame_of_16_0_0_is_admitted_and_so_is_one_with_later_additions() {
        const RELEASED: &str = r#"{"version":1,"sequence":7,"sender":"ui","target":"orchestrator","method":"run.start","run_id":null,"deadline_ms":0,"payload":{"ok":true}}"#;
        let peer = IpcPeer {
            pid: 42,
            uid: 501,
            role: ProcessRole::Ui,
        };
        let admit = |body: &str| {
            let mut frame = u32::try_from(body.len())
                .expect("short")
                .to_be_bytes()
                .to_vec();
            frame.extend_from_slice(body.as_bytes());
            let (envelope, _): (IpcEnvelope, usize) =
                decode_frame(&frame).expect("decode").expect("complete");
            guard().admit(&peer, &envelope, 0)
        };
        assert_eq!(admit(RELEASED), Ok(()));
        let later = RELEASED.replace(r#""version":1"#, r#""version":1,"minor":9,"added":[]"#);
        assert_eq!(admit(&later), Ok(()));
        let next = admit(&RELEASED.replace(r#""version":1"#, r#""version":2"#));
        assert!(next
            .expect_err("a newer protocol")
            .to_string()
            .contains("update Lattice AI"));
        assert!(admit(&RELEASED.replace(r#""version":1"#, r#""version":0"#)).is_err());
    }

    #[test]
    fn a_receiver_of_16_0_0_reads_what_this_build_sends() {
        #[derive(serde::Deserialize)]
        struct Released {
            version: u32,
            sequence: u64,
            method: String,
        }
        let frame = encode_frame(&envelope(3, ProcessRole::Ui, "run.start")).expect("encode");
        let (released, _): (Released, usize) =
            decode_frame(&frame).expect("decode").expect("complete");
        assert_eq!(
            (released.version, released.sequence, &*released.method),
            (1, 3, "run.start")
        );
    }

    #[test]
    fn only_supervised_pids_authenticate() {
        let auth = UidPeerAuthenticator::new(501);
        auth.register(7, ProcessRole::ComputerUseAgent);
        assert!(auth
            .authenticate(7, 501, ProcessRole::ComputerUseAgent)
            .is_ok());
        assert!(auth
            .authenticate(7, 501, ProcessRole::Orchestrator)
            .is_err());
        assert!(auth
            .authenticate(8, 501, ProcessRole::ComputerUseAgent)
            .is_err());
        assert!(auth
            .authenticate(7, 0, ProcessRole::ComputerUseAgent)
            .is_err());
    }

    #[tokio::test]
    async fn async_frames_round_trip_over_a_duplex_pipe() {
        let (mut left, mut right) = tokio::io::duplex(4096);
        let sent = envelope(9, ProcessRole::Ui, "run.start");
        write_frame(&mut left, &sent).await.expect("write");
        drop(left);
        let received: Option<IpcEnvelope> = read_frame(&mut right).await.expect("read");
        assert_eq!(received, Some(sent));
        let end: Option<IpcEnvelope> = read_frame(&mut right).await.expect("eof");
        assert!(end.is_none());
    }
}

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use lattice_harness::ipc::{read_frame, socket_path, write_frame};
use lattice_harness::runtime::now_ms;
use lattice_harness_api::ids::RunId;
use lattice_harness_api::security::{IpcEnvelope, IpcReply, IpcTransport, ProcessRole};
use lattice_harness_api::{BoxFuture, ErrorClass, HarnessError, HarnessResult, API_VERSION};
use serde_json::Value;
use tokio::net::UnixStream;
use tokio::sync::Mutex;

pub const DEFAULT_CALL_TIMEOUT_MS: u64 = 30_000;

static PROCESS_SEQUENCE: AtomicU64 = AtomicU64::new(0);

pub struct IpcClient {
    path: PathBuf,
    sender: ProcessRole,
    target: ProcessRole,
    default_timeout_ms: u64,
    connection: Mutex<Option<UnixStream>>,
    last_sequence: AtomicU64,
}

impl IpcClient {
    pub fn new(data_dir: &Path, sender: ProcessRole, target: ProcessRole) -> Self {
        Self::at_path(socket_path(data_dir, target), sender, target)
    }

    pub fn at_path(path: impl Into<PathBuf>, sender: ProcessRole, target: ProcessRole) -> Self {
        Self {
            path: path.into(),
            sender,
            target,
            default_timeout_ms: DEFAULT_CALL_TIMEOUT_MS,
            connection: Mutex::new(None),
            last_sequence: AtomicU64::new(0),
        }
    }

    pub fn with_default_timeout(mut self, timeout: Duration) -> Self {
        self.default_timeout_ms = u64::try_from(timeout.as_millis()).unwrap_or(u64::MAX);
        self
    }

    pub fn socket_path(&self) -> &Path {
        &self.path
    }

    pub fn last_sequence(&self) -> u64 {
        self.last_sequence.load(Ordering::SeqCst)
    }

    pub fn envelope(
        &self,
        method: &str,
        run_id: Option<RunId>,
        timeout: Duration,
        payload: Value,
    ) -> IpcEnvelope {
        let millis = u64::try_from(timeout.as_millis()).unwrap_or(u64::MAX);
        IpcEnvelope {
            version: API_VERSION,
            sequence: 0,
            sender: self.sender,
            target: self.target,
            method: method.to_string(),
            run_id,
            deadline_ms: now_ms().saturating_add(millis),
            payload,
        }
    }

    pub async fn request(
        &self,
        method: &str,
        run_id: Option<RunId>,
        timeout: Duration,
        payload: Value,
    ) -> HarnessResult<Value> {
        let envelope = self.envelope(method, run_id, timeout, payload);
        self.call(envelope).await?.result
    }

    pub async fn disconnect(&self) {
        self.connection.lock().await.take();
    }

    fn next_sequence(&self) -> u64 {
        let sequence = PROCESS_SEQUENCE.fetch_add(1, Ordering::SeqCst) + 1;
        self.last_sequence.fetch_max(sequence, Ordering::SeqCst);
        sequence
    }

    async fn exchange(&self, mut envelope: IpcEnvelope) -> HarnessResult<IpcReply> {
        let mut slot = self.connection.lock().await;
        let mut stream = match slot.take() {
            Some(stream) => stream,
            None => UnixStream::connect(&self.path).await.map_err(|error| {
                HarnessError::ipc(format!("connect {}: {error}", self.path.display()))
            })?,
        };
        let sequence = self.next_sequence();
        envelope.sequence = sequence;
        write_frame(&mut stream, &envelope).await?;
        let reply: IpcReply = read_frame(&mut stream)
            .await?
            .ok_or_else(|| HarnessError::ipc("server closed the connection"))?;
        if reply.sequence != sequence {
            return Err(HarnessError::ipc(format!(
                "reply sequence {} does not match request {sequence}",
                reply.sequence
            )));
        }
        let server_closes =
            matches!(&reply.result, Err(error) if error.class() == ErrorClass::Policy);
        if !server_closes {
            slot.replace(stream);
        }
        Ok(reply)
    }
}

impl IpcTransport for IpcClient {
    fn call<'a>(&'a self, envelope: IpcEnvelope) -> BoxFuture<'a, HarnessResult<IpcReply>> {
        Box::pin(async move {
            if envelope.sender != self.sender || envelope.target != self.target {
                return Err(HarnessError::invalid(format!(
                    "this client sends as {} to {}",
                    self.sender.slug(),
                    self.target.slug()
                )));
            }
            let now = now_ms();
            let budget = if envelope.deadline_ms == 0 {
                self.default_timeout_ms
            } else if envelope.deadline_ms <= now {
                return Err(HarnessError::Timeout {
                    operation: format!("ipc {}", envelope.method),
                    millis: 0,
                });
            } else {
                envelope.deadline_ms - now
            };
            let method = envelope.method.clone();
            match tokio::time::timeout(Duration::from_millis(budget), self.exchange(envelope)).await
            {
                Ok(result) => result,
                Err(_) => Err(HarnessError::Timeout {
                    operation: format!("ipc {method}"),
                    millis: budget,
                }),
            }
        })
    }
}

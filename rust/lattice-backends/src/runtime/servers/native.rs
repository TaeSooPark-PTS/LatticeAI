mod parity;
mod pool;
mod sequence;

use super::*;
use lattice_base::resource::{ConsumerClass, MemoryConsumer, MemoryLedger, PressureLevel};
use lattice_harness_api::{HarnessError, HarnessResult};
use lattice_ipc_proto::engine::{
    EngineClient, EngineCommand as Cmd, EngineReply as Reply, ENGINE_KV_TOKEN_BYTES_ENV,
    ENGINE_MODEL_ENV, ENGINE_SOCKET_ENV, ENGINE_TOKEN_ENV,
};
use lattice_model_manifest::{inspect_artifact, KvDtype, SwaCells};
use pool::{Held, Lease, Pool};
use std::sync::atomic::{AtomicU64, Ordering};
use tokio::net::UnixStream;
use tokio::sync::{mpsc, oneshot};

struct Resident(ConsumerClass, AtomicU64);

impl MemoryConsumer for Resident {
    fn name(&self) -> &'static str {
        match self.0 {
            ConsumerClass::KvCache => "lattice-engine.kv",
            _ => "lattice-engine.experts",
        }
    }
    fn class(&self) -> ConsumerClass {
        self.0
    }
    fn resident_bytes(&self) -> u64 {
        self.1.load(Ordering::Acquire)
    }
    fn reclaimable_bytes(&self) -> u64 {
        0
    }
    fn reclaim(&self, _: u64, _: PressureLevel) -> u64 {
        0
    }
}

struct Session {
    child: Child,
    client: EngineClient<UnixStream>,
    _dir: tempfile::TempDir,
    kv: Arc<Resident>,
    experts: Arc<Resident>,
    swa_window: u32,
}

/// Tokens the engine evaluates at once, which a sliding window has to hold on top of itself.
const UBATCH: u32 = 512;

/// Bytes one token takes in the cache the engine sets up for this model.
fn token_bytes(model: &Path, context: u32) -> Option<u64> {
    let arch = inspect_artifact(model, "").ok()?.arch;
    let window = SwaCells::Window { ubatch: UBATCH };
    let bytes = arch.kv_bytes(context, KvDtype::F16, KvDtype::F16, window);
    (bytes > 0).then(|| bytes.div_ceil(u64::from(context)))
}

fn ipc(error: impl ToString) -> HarnessError {
    HarnessError::ipc(error.to_string())
}

impl Session {
    async fn start(
        limits: Limits,
        binary: &Path,
        model: &Path,
        ledger: Option<&MemoryLedger>,
    ) -> HarnessResult<Self> {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::Builder::new()
            .prefix("ltc-")
            .permissions(std::fs::Permissions::from_mode(0o700))
            .tempdir_in("/tmp")
            .map_err(ipc)?;
        let socket = dir.path().join("engine.sock");
        let token = random_key().map_err(ipc)?;
        let confined = confine(binary, [""; 0], ChildReach::ThisMachine);
        let mut command = Command::from(confined);
        if let Some(bytes) = token_bytes(model, limits.context) {
            command.env(ENGINE_KV_TOKEN_BYTES_ENV, bytes.to_string());
        }
        let mut child = command
            .env(ENGINE_TOKEN_ENV, &token)
            .env(ENGINE_SOCKET_ENV, &socket)
            .env(ENGINE_MODEL_ENV, model)
            .env("LATTICEAI_ENGINE_CTX", limits.context.to_string())
            .env("LATTICEAI_ENGINE_MAX_SEQS", limits.slots.to_string())
            .env("LATTICEAI_ENGINE_SINGLE_CLIENT", "1")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .kill_on_drop(true)
            .spawn()
            .map_err(ipc)?;
        let stream = loop {
            if let Some(status) = child.try_wait().map_err(ipc)? {
                return Err(ipc(format!("lattice-engine exited: {status}")));
            }
            match UnixStream::connect(&socket).await {
                Ok(stream) => break stream,
                Err(e)
                    if matches!(
                        e.kind(),
                        std::io::ErrorKind::NotFound | std::io::ErrorKind::ConnectionRefused
                    ) =>
                {
                    tokio::time::sleep(Duration::from_millis(20)).await
                }
                Err(e) => return Err(ipc(e)),
            }
        };
        let mut client = EngineClient::connect(stream, token).await?;
        match client
            .call(Cmd::Tokenize {
                text: "ready".into(),
                add_special: true,
                parse_special: false,
            })
            .await?
        {
            Reply::Tokenized { tokens } if !tokens.is_empty() => (),
            Reply::Error { message } => return Err(ipc(message)),
            _ => return Err(ipc("native model unavailable")),
        }
        let register = |class| {
            let resident = Arc::new(Resident(class, AtomicU64::new(0)));
            if let Some(ledger) = ledger {
                let consumer: Arc<dyn MemoryConsumer> = resident.clone();
                ledger.register(&consumer);
            }
            resident
        };
        let mut session = Self {
            child,
            client,
            _dir: dir,
            kv: register(ConsumerClass::KvCache),
            experts: register(ConsumerClass::ExpertCache),
            swa_window: 0,
        };
        session.refresh().await?;
        Ok(session)
    }

    async fn refresh(&mut self) -> HarnessResult<()> {
        let Reply::Memory(report) = self.client.call(Cmd::MemoryReport).await? else {
            return Err(ipc("invalid engine memory report"));
        };
        self.swa_window = report.swa_window;
        self.kv.1.store(report.kv_bytes, Ordering::Release);
        self.experts
            .1
            .store(report.expert_cache_bytes, Ordering::Release);
        Ok(())
    }

    async fn run(mut self, mut rx: mpsc::Receiver<Request>) -> HarnessResult<()> {
        while let Some((cmd, tx)) = rx.recv().await {
            let shutdown = matches!(cmd, Cmd::Shutdown);
            let refresh = !matches!(
                cmd,
                Cmd::Tokenize { .. } | Cmd::Shutdown | Cmd::SaveSeqState { .. }
            );
            let reply = self.client.call(cmd).await?;
            if shutdown {
                let status = self.child.wait().await.map_err(ipc)?;
                if !status.success() {
                    return Err(ipc(status));
                }
                drop(self);
                tx.finish(reply);
                return Ok(());
            }
            if refresh {
                self.refresh().await?;
            }
            tx.finish(reply);
        }
        Ok(())
    }
}

type Request = (Cmd, Responder);

enum Responder {
    Call(oneshot::Sender<Reply>),
    Allocate(Lease, oneshot::Sender<HarnessResult<(Held, usize)>>),
    Cleanup(Arc<Pool>, usize),
}

impl Responder {
    fn finish(self, reply: Reply) {
        match self {
            Self::Call(tx) => {
                let _ = tx.send(reply);
            }
            Self::Allocate(lease, tx) => {
                let result = match reply {
                    Reply::SeqCreated { seq_id, len } | Reply::StateRestored { seq_id, len } => {
                        Ok((lease.hold(seq_id), len))
                    }
                    Reply::Error { message } => Err(ipc(message)),
                    _ => Err(ipc("expected sequence")),
                };
                let _ = tx.send(result);
            }
            Self::Cleanup(pool, slot) => {
                pool.free(slot, matches!(reply, Reply::Deleted { .. }));
            }
        }
    }
}

#[derive(Debug, Clone, Copy)]
struct Limits {
    context: u32,
    slots: u32,
}

impl Limits {
    fn read(env: EnvLookup<'_>) -> Self {
        let positive = |key: &str| {
            env(key)
                .and_then(|s| s.parse::<u32>().ok())
                .filter(|n| *n > 0)
        };
        Self {
            context: positive("LATTICEAI_ENGINE_CTX").unwrap_or(8192),
            slots: positive("LATTICEAI_ENGINE_MAX_SEQS").unwrap_or(2),
        }
    }
}

#[derive(Debug, Clone)]
pub struct NativeEngine {
    requests: mpsc::Sender<Request>,
    worker: tokio::task::AbortHandle,
    limits: Limits,
    pool: Arc<Pool>,
}
impl PartialEq for NativeEngine {
    fn eq(&self, other: &Self) -> bool {
        self.requests.same_channel(&other.requests)
    }
}
impl Eq for NativeEngine {}

impl NativeEngine {
    pub(crate) fn context_window(&self) -> u32 {
        self.limits.context / self.limits.slots
    }
    pub(crate) fn active(&self) -> bool {
        !self.requests.is_closed()
    }
    async fn call(&self, cmd: Cmd) -> HarnessResult<Reply> {
        let (tx, rx) = oneshot::channel();
        self.requests
            .send((cmd, Responder::Call(tx)))
            .await
            .map_err(|_| ipc("engine unavailable"))?;
        match rx.await.map_err(|_| ipc("engine disconnected"))? {
            Reply::Error { message }
                if message == lattice_ipc_proto::engine::REWIND_UNSUPPORTED =>
            {
                Err(HarnessError::unsupported(message))
            }
            Reply::Error { message } => Err(ipc(message)),
            reply => Ok(reply),
        }
    }
    pub(crate) async fn shutdown(&self) -> bool {
        let clean = matches!(
            tokio::time::timeout(Duration::from_secs(5), self.call(Cmd::Shutdown)).await,
            Ok(Ok(Reply::Goodbye))
        );
        if !clean {
            self.worker.abort();
        }
        clean
    }
}

impl ServerManager {
    pub(crate) async fn start_native(
        &self,
        binary: &Path,
        model: &Path,
        ledger: Option<&MemoryLedger>,
        ram_gb: f64,
        env: EnvLookup<'_>,
    ) -> HarnessResult<NativeEngine> {
        let limits = Limits::read(env);
        if limits.slots > limits.context {
            return Err(ipc("engine context must cover all sequence slots"));
        }
        let session = tokio::time::timeout(
            ready_timeout(None),
            Session::start(limits, binary, model, ledger),
        )
        .await
        .map_err(|_| ipc("native engine readiness timeout"))??;
        let pool = Pool::new(limits, model, session.swa_window, ram_gb);
        let (tx, rx) = mpsc::channel(32);
        let worker = lattice_base::resource::tasks::spawn_service(
            "engine.session",
            lattice_base::resource::WorkClass::Interactive,
            session.run(rx),
        );
        Ok(NativeEngine {
            requests: tx,
            worker: worker.abort_handle(),
            limits,
            pool: Arc::new(pool),
        })
    }
}

impl ServerManager {
    pub(crate) async fn native_model(
        &self,
        dir: &Path,
        model: &str,
        ram: f64,
        env: EnvLookup<'_>,
    ) -> Result<PathBuf, ServerError> {
        let probe_dir = if dir.is_file() {
            dir.parent().unwrap_or(dir)
        } else {
            dir
        };
        let (plan, _, _) = super::llama::plan_llama_launch(
            self.hardware_profile(probe_dir).await,
            dir,
            model,
            ram,
            0,
            env,
            &super::llama::LaunchEngine::default(),
        )?;
        Ok(plan.model_file)
    }
}

#[cfg(test)]
mod tests;

use lattice_harness_api::model_kv::{KvBackend, KvSequence};
use lattice_harness_api::BoxFuture;

use crate::runtime::{remote::ChatTurn, RuntimeError};
use lattice_harness_api::model::{
    Constraint, GenerationRequest, GenerationResponse, SamplingParams, StopReason, TokenUsage,
};
use lattice_ipc_proto::engine::{EngineConstraint, EngineStopReason};

use super::*;
use lattice_base::resource::{ConsumerClass, MemoryConsumer, MemoryLedger, PressureLevel};
use lattice_harness_api::{HarnessError, HarnessResult};
use lattice_ipc_proto::engine::{
    EngineClient, EngineCommand as Cmd, EngineReply as Reply, ENGINE_MODEL_ENV, ENGINE_SOCKET_ENV,
    ENGINE_TOKEN_ENV,
};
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
        let mut child = Command::new(binary)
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
        };
        session.refresh().await?;
        Ok(session)
    }

    async fn refresh(&mut self) -> HarnessResult<()> {
        let Reply::Memory(report) = self.client.call(Cmd::MemoryReport).await? else {
            return Err(ipc("invalid engine memory report"));
        };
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
    Allocate(NativeEngine, oneshot::Sender<HarnessResult<Sequence>>),
    Cleanup,
}

impl Responder {
    fn finish(self, reply: Reply) {
        match self {
            Self::Call(tx) => {
                let _ = tx.send(reply);
            }
            Self::Allocate(engine, tx) => {
                let result = match reply {
                    Reply::SeqCreated { seq_id, len } | Reply::StateRestored { seq_id, len } => {
                        Ok(Sequence {
                            engine,
                            id: seq_id,
                            prompt_len: len,
                            cached: false,
                        })
                    }
                    Reply::Error { message } => Err(ipc(message)),
                    _ => Err(ipc("expected sequence")),
                };
                let _ = tx.send(result);
            }
            Self::Cleanup => {}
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
        })
    }
}

#[cfg(test)]
mod tests;

struct Sequence {
    engine: NativeEngine,
    id: u64,
    prompt_len: usize,
    cached: bool,
}

impl Drop for Sequence {
    fn drop(&mut self) {
        let delete = (Cmd::DeleteSeq { seq_id: self.id }, Responder::Cleanup);
        if let Err(mpsc::error::TrySendError::Full(cmd)) = self.engine.requests.try_send(delete) {
            let tx = self.engine.requests.clone();
            lattice_base::resource::tasks::spawn(
                "engine.delete",
                lattice_base::resource::WorkClass::Background,
                async move {
                    let _ = tx.send(cmd).await;
                },
            );
        }
    }
}

fn prompt(turn: &ChatTurn) -> String {
    let mut text = String::new();
    let mut push =
        |role: &str, body: &str| text.push_str(&format!("<|im_start|>{role}\n{body}<|im_end|>\n"));
    if turn.messages.is_empty() {
        if !turn.system.is_empty() {
            push("system", &turn.system);
        }
        push("user", &turn.message);
    } else {
        for msg in &turn.messages {
            push(&msg.role, &msg.content);
        }
    }
    text.push_str("<|im_start|>assistant\n");
    text.push_str(turn.prefix.as_deref().unwrap_or_default());
    text
}

impl NativeEngine {
    async fn create(&self, text: String) -> HarnessResult<Sequence> {
        let Reply::Tokenized { tokens } = self
            .call(Cmd::Tokenize {
                text,
                add_special: true,
                parse_special: true,
            })
            .await?
        else {
            return Err(ipc("expected tokens"));
        };
        self.sequence(Cmd::CreateSeq { tokens }).await
    }
    async fn sequence(&self, cmd: Cmd) -> HarnessResult<Sequence> {
        let (tx, rx) = oneshot::channel();
        self.requests
            .send((cmd, Responder::Allocate(self.clone(), tx)))
            .await
            .map_err(|_| ipc("engine unavailable"))?;
        rx.await.map_err(|_| ipc("engine disconnected"))?
    }
    pub(crate) async fn complete(&self, turn: ChatTurn) -> Result<String, RuntimeError> {
        let mut request = GenerationRequest::new(
            lattice_harness_api::ids::ModelId::new("lattice-engine"),
            vec![],
        );
        request.sampling = turn.sampling.clone().unwrap_or_else(|| SamplingParams {
            temperature: turn.temperature as f32,
            ..Default::default()
        });
        request.sampling.max_tokens = turn.max_tokens;
        request.sampling.stop = turn.stop.clone();
        async { self.create(prompt(&turn)).await?.generate(request).await }
            .await
            .map(|resp| resp.text)
            .map_err(crate::runtime::delegate::decode_error)
    }
    async fn prepare(&self, req: &GenerationRequest) -> HarnessResult<Sequence> {
        if !req.tools.is_empty()
            || req
                .messages
                .iter()
                .flat_map(|m| &m.parts)
                .any(|p| matches!(p, lattice_harness_api::model::ContentPart::Image { .. }))
        {
            return Err(HarnessError::invalid(
                "native engine requires text messages",
            ));
        }
        self.create(prompt(&crate::runtime::gateway_wire::chat_turn(req)))
            .await
    }
    pub(crate) async fn generate(
        &self,
        req: GenerationRequest,
    ) -> HarnessResult<GenerationResponse> {
        self.prepare(&req).await?.generate(req).await
    }
}

impl Sequence {
    async fn generate(&self, req: GenerationRequest) -> HarnessResult<GenerationResponse> {
        let start = Instant::now();
        let constraint = match req.constraint {
            Constraint::None => None,
            Constraint::JsonSchema { schema } => Some(EngineConstraint::JsonSchema { schema }),
            Constraint::Gbnf { grammar } => Some(EngineConstraint::Gbnf { grammar }),
            Constraint::Regex { .. } => {
                return Err(HarnessError::invalid("native regex constraint unsupported"))
            }
        };
        let remaining = self
            .engine
            .context_window()
            .saturating_sub(self.prompt_len as u32);
        if remaining == 0 {
            return Err(HarnessError::invalid(
                "native prompt exceeds sequence context",
            ));
        }
        let cmd = Cmd::Generate {
            seq_id: self.id,
            max_tokens: req.sampling.max_tokens.min(remaining),
            stop: req.sampling.stop.clone(),
            sampling: req.sampling,
            constraint,
        };
        let reply =
            tokio::time::timeout(Duration::from_millis(req.timeout_ms), self.engine.call(cmd))
                .await
                .map_err(|_| HarnessError::Timeout {
                    operation: "lattice-engine".into(),
                    millis: req.timeout_ms,
                })??;
        let Reply::Generated {
            seq_id,
            tokens,
            text,
            stop_reason,
            ..
        } = reply
        else {
            return Err(ipc("expected generated text"));
        };
        if seq_id != self.id {
            return Err(ipc("wrong generation sequence"));
        }
        Ok(GenerationResponse {
            model: req.model,
            text,
            tool_calls: vec![],
            stop_reason: match stop_reason {
                EngineStopReason::MaxTokens => StopReason::MaxTokens,
                EngineStopReason::StopSequence => StopReason::StopSequence,
                _ => StopReason::EndTurn,
            },
            usage: TokenUsage {
                input: self.prompt_len as u64,
                output: tokens.len() as u64,
                cache_read: if self.cached {
                    self.prompt_len as u64
                } else {
                    0
                },
                ..Default::default()
            },
            latency_ms: start.elapsed().as_millis() as u64,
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
        let (plan, _, _) = super::llama::plan_llama_launch(
            self.hardware_profile(dir).await,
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

impl KvBackend for NativeEngine {
    fn supports_fork(&self) -> bool {
        self.limits.slots > 1
    }
    fn create<'a>(
        &'a self,
        request: &'a GenerationRequest,
    ) -> BoxFuture<'a, HarnessResult<Box<dyn KvSequence>>> {
        Box::pin(async move { Ok(Box::new(self.prepare(request).await?) as Box<dyn KvSequence>) })
    }
    fn restore(&self, path: PathBuf) -> BoxFuture<'_, HarnessResult<Box<dyn KvSequence>>> {
        Box::pin(async move {
            Ok(
                Box::new(self.sequence(Cmd::RestoreSeqState { path }).await?)
                    as Box<dyn KvSequence>,
            )
        })
    }
}
impl KvSequence for Sequence {
    fn prompt_len(&self) -> usize {
        self.prompt_len
    }
    fn fork(&self) -> BoxFuture<'_, HarnessResult<Box<dyn KvSequence>>> {
        Box::pin(async move {
            let mut fork = self
                .engine
                .sequence(Cmd::ForkSeq {
                    source_seq: self.id,
                })
                .await?;
            fork.cached = true;
            Ok(Box::new(fork) as Box<dyn KvSequence>)
        })
    }
    fn rewind(&mut self, new_len: usize) -> BoxFuture<'_, HarnessResult<()>> {
        Box::pin(async move {
            match self
                .engine
                .call(Cmd::RewindSeq {
                    seq_id: self.id,
                    new_len,
                })
                .await?
            {
                Reply::SeqUpdated { seq_id, len } if seq_id == self.id && len == new_len => {
                    self.prompt_len = len;
                    self.cached = true;
                    Ok(())
                }
                _ => Err(ipc("unexpected rewind reply")),
            }
        })
    }
    fn save(&self, path: PathBuf) -> BoxFuture<'_, HarnessResult<String>> {
        Box::pin(async move {
            match self
                .engine
                .call(Cmd::SaveSeqState {
                    seq_id: self.id,
                    path,
                })
                .await?
            {
                Reply::StateSaved { sha256, .. } => Ok(sha256),
                _ => Err(ipc("unexpected save reply")),
            }
        })
    }
    fn generate(
        &mut self,
        request: GenerationRequest,
    ) -> BoxFuture<'_, HarnessResult<GenerationResponse>> {
        Box::pin(Sequence::generate(self, request))
    }
}

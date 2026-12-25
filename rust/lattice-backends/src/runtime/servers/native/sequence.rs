//! One prompt in the native engine: found among the idle ones or read anew, continued, and left
//! behind for the next request of the same scope.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use lattice_base::resource::kv::{PrefixKey, SlotState, BLOCK_TOKENS};
use lattice_base::runtime::lock;
use lattice_harness_api::model::{
    ChatMessage, Constraint, ContentPart, GenerationRequest, GenerationResponse, PrewarmReport,
    Role, SamplingParams, StopReason, TokenUsage,
};
use lattice_harness_api::model_kv::{KvBackend, KvSequence};
use lattice_harness_api::{BoxFuture, HarnessError, HarnessResult};
use lattice_ipc_proto::engine::{
    EngineCommand as Cmd, EngineConstraint, EngineReply as Reply, EngineStopReason,
};
use tokio::sync::oneshot;

use super::pool::{Held, Lease, Plan};
use super::{ipc, NativeEngine, Responder};
use crate::runtime::gateway_wire::{chat_turn, role_name, turn_text};
use crate::runtime::{remote::ChatTurn, RuntimeError};

/// A system prompt shorter than this isn't worth a slot of its own.
const CHECKPOINT_TOKENS: usize = 256;

pub(super) struct Sequence {
    pub held: Held,
    /// Everything the engine holds in it, prompt and answer.
    pub tokens: Vec<u32>,
    pub key: Option<PrefixKey>,
    pub checkpoint: bool,
    prompt_len: usize,
    cached: usize,
    /// Whether the engine is known to hold exactly `tokens`.
    clean: bool,
}

impl Sequence {
    pub fn new(held: Held, tokens: Vec<u32>, key: Option<PrefixKey>) -> Self {
        Self {
            held,
            prompt_len: tokens.len(),
            tokens,
            key,
            checkpoint: false,
            cached: 0,
            clean: true,
        }
    }

    fn engine(&self) -> &NativeEngine {
        &self.held.engine
    }

    async fn update(&mut self, cmd: Cmd, len: usize) -> HarnessResult<()> {
        self.clean = false;
        match self.engine().call(cmd).await {
            Ok(Reply::SeqUpdated { seq_id, len: now }) if seq_id == self.held.id && now == len => {
                self.clean = true;
                Ok(())
            }
            Ok(_) => Err(ipc("unexpected sequence length")),
            Err(error) => {
                self.clean = matches!(error, HarnessError::Unsupported { .. });
                Err(error)
            }
        }
    }

    pub async fn append(&mut self, tokens: &[u32]) -> HarnessResult<()> {
        if !tokens.is_empty() {
            let cmd = Cmd::AppendTokens {
                seq_id: self.held.id,
                tokens: tokens.to_vec(),
            };
            self.update(cmd, self.tokens.len() + tokens.len()).await?;
            self.tokens.extend_from_slice(tokens);
        }
        self.prompt_len = self.tokens.len();
        Ok(())
    }

    async fn take_back(&mut self, len: usize) -> HarnessResult<()> {
        if len != self.tokens.len() {
            let cmd = Cmd::RewindSeq {
                seq_id: self.held.id,
                new_len: len,
            };
            self.update(cmd, len).await?;
            self.tokens.truncate(len);
        }
        self.prompt_len = len;
        Ok(())
    }

    /// Has the engine read the tokens now instead of with the first answer.
    async fn prefill(&mut self) -> HarnessResult<()> {
        self.held.enter(SlotState::Prefilling);
        let cmd = Cmd::Prefill {
            seq_id: self.held.id,
        };
        self.update(cmd, self.tokens.len()).await?;
        self.held.enter(SlotState::Ready);
        Ok(())
    }

    async fn answer(&mut self, req: GenerationRequest) -> HarnessResult<GenerationResponse> {
        let start = Instant::now();
        let constraint = match req.constraint {
            Constraint::None => None,
            Constraint::JsonSchema { schema } => Some(EngineConstraint::JsonSchema { schema }),
            Constraint::Gbnf { grammar } => Some(EngineConstraint::Gbnf { grammar }),
            Constraint::Regex { .. } => {
                return Err(HarnessError::invalid("native regex constraint unsupported"))
            }
        };
        let cmd = Cmd::Generate {
            seq_id: self.held.id,
            max_tokens: req
                .sampling
                .max_tokens
                .min(self.engine().room(self.prompt_len)?),
            stop: req.sampling.stop.clone(),
            sampling: req.sampling,
            constraint,
        };
        self.clean = false;
        self.held.enter(SlotState::InFlight);
        let wait = Duration::from_millis(req.timeout_ms);
        let reply = tokio::time::timeout(wait, self.engine().call(cmd))
            .await
            .map_err(|_| timed_out(req.timeout_ms))??;
        let Reply::Generated {
            seq_id,
            tokens,
            text,
            len,
            stop_reason,
        } = reply
        else {
            return Err(ipc("expected generated text"));
        };
        if seq_id != self.held.id {
            return Err(ipc("wrong generation sequence"));
        }
        self.held.enter(SlotState::Ready);
        self.tokens.extend_from_slice(&tokens);
        self.clean = self.tokens.len() == len;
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
                cache_read: self.cached as u64,
                ..Default::default()
            },
            latency_ms: u64::try_from(start.elapsed().as_millis()).unwrap_or(u64::MAX),
        })
    }
}

impl Drop for Sequence {
    fn drop(&mut self) {
        let Some(key) = self.key.take().filter(|_| self.clean) else {
            return;
        };
        let state = lock(&self.held.engine.pool.table).park(
            self.held.slot,
            self.held.id,
            Some(key),
            std::mem::take(&mut self.tokens),
            self.checkpoint,
        );
        if state == SlotState::Idle {
            self.held.parked = true;
            self.held.engine.pool.freed.notify_waiters();
            if !self.checkpoint {
                self.held.engine.check_parity();
            }
        }
    }
}

fn timed_out(millis: u64) -> HarnessError {
    HarnessError::Timeout {
        operation: "lattice-engine".into(),
        millis,
    }
}

fn push(text: &mut String, role: &str, body: &str) {
    text.push_str("<|im_start|>");
    text.push_str(role);
    text.push('\n');
    text.push_str(body);
    text.push_str("<|im_end|>\n");
}

fn prompt(turn: &ChatTurn) -> String {
    let mut text = String::new();
    if turn.messages.is_empty() {
        if !turn.system.is_empty() {
            push(&mut text, "system", &turn.system);
        }
        push(&mut text, "user", &turn.message);
    } else {
        for msg in &turn.messages {
            push(&mut text, &msg.role, &msg.content);
        }
    }
    text.push_str("<|im_start|>assistant\n");
    text.push_str(turn.prefix.as_deref().unwrap_or_default());
    text
}

fn opening(messages: &[ChatMessage]) -> String {
    let mut text = String::new();
    for message in messages {
        push(&mut text, role_name(message.role), &turn_text(message));
    }
    text
}

impl NativeEngine {
    fn room(&self, prompt: usize) -> HarnessResult<u32> {
        u32::try_from(prompt)
            .ok()
            .and_then(|prompt| self.context_window().checked_sub(prompt))
            .filter(|left| *left > 0)
            .ok_or_else(|| HarnessError::invalid("native prompt exceeds sequence context"))
    }

    async fn tokenize(&self, text: String) -> HarnessResult<Vec<u32>> {
        let cmd = Cmd::Tokenize {
            text,
            add_special: true,
            parse_special: true,
        };
        match self.call(cmd).await? {
            Reply::Tokenized { tokens } => Ok(tokens),
            _ => Err(ipc("expected tokens")),
        }
    }

    async fn allocate(&self, lease: Lease, cmd: Cmd) -> HarnessResult<(Held, usize)> {
        let (tx, rx) = oneshot::channel();
        self.requests
            .send((cmd, Responder::Allocate(lease, tx)))
            .await
            .map_err(|_| ipc("engine unavailable"))?;
        rx.await.map_err(|_| ipc("engine disconnected"))?
    }

    pub(super) async fn create(
        &self,
        lease: Lease,
        tokens: Vec<u32>,
        key: Option<PrefixKey>,
    ) -> HarnessResult<Sequence> {
        let cmd = Cmd::CreateSeq {
            tokens: tokens.clone(),
        };
        let (held, len) = self.allocate(lease, cmd).await?;
        if len != tokens.len() {
            return Err(ipc("unexpected sequence length"));
        }
        Ok(Sequence::new(held, tokens, key))
    }

    pub(super) async fn copy(&self, source: &Sequence, lease: Lease) -> HarnessResult<Sequence> {
        let cmd = Cmd::ForkSeq {
            source_seq: source.held.id,
        };
        let (held, len) = self.allocate(lease, cmd).await?;
        if source.key.is_some() && len != source.tokens.len() {
            return Err(ipc("unexpected sequence length"));
        }
        let mut copy = Sequence::new(held, source.tokens.clone(), source.key.clone());
        copy.prompt_len = len;
        copy.cached = len;
        Ok(copy)
    }

    /// A sequence that holds exactly `tokens`, continued from an earlier one where that is safe.
    ///
    /// Waits for a slot while all of them are in use. `system` is how the prompt starts for every
    /// request with the same instructions.
    async fn open(
        &self,
        tokens: Vec<u32>,
        key: Option<PrefixKey>,
        system: String,
        millis: u64,
    ) -> HarnessResult<Sequence> {
        self.room(tokens.len())?;
        tokio::time::timeout(Duration::from_millis(millis), async {
            loop {
                let freed = self.pool.freed.notified();
                tokio::pin!(freed);
                freed.as_mut().enable();
                let (sequence, shared) = match self.plan(&tokens, key.as_ref())? {
                    Plan::Continue { source, shared } => (source, shared),
                    Plan::Copy {
                        source,
                        shared,
                        lease,
                    } => (self.copy(&source, lease).await?, shared),
                    Plan::Create(lease) => return self.read(lease, tokens, key, system).await,
                    Plan::Wait => {
                        tokio::select! {
                            () = &mut freed => continue,
                            () = self.requests.closed() => {
                                return Err(ipc("engine unavailable"))
                            }
                        }
                    }
                };
                if let Some(sequence) = self.extend(sequence, shared, &tokens).await? {
                    return Ok(sequence);
                }
            }
        })
        .await
        .map_err(|_| timed_out(millis))?
    }

    /// Nothing when the model can't take back what follows the shared part.
    async fn extend(
        &self,
        mut sequence: Sequence,
        shared: usize,
        tokens: &[u32],
    ) -> HarnessResult<Option<Sequence>> {
        match sequence.take_back(shared).await {
            Ok(()) => {}
            Err(HarnessError::Unsupported { .. }) => {
                self.pool.never_rewinds();
                return Ok(None);
            }
            Err(error) => return Err(error),
        }
        sequence.append(&tokens[shared..]).await?;
        sequence.cached = shared;
        Ok(Some(sequence))
    }

    /// Reads a prompt from its start. For a model that can't take tokens back, the instructions
    /// it starts with are put aside as a checkpoint on the way.
    async fn read(
        &self,
        lease: Lease,
        tokens: Vec<u32>,
        key: Option<PrefixKey>,
        system: String,
    ) -> HarnessResult<Sequence> {
        let shared = if key.is_some()
            && !system.is_empty()
            && self.pool.append_only()
            && self.pool.wants_checkpoint()
        {
            let system = self.tokenize(system).await?;
            let same = system.iter().zip(&tokens).take_while(|(a, b)| a == b);
            same.count().min(tokens.len() - 1)
        } else {
            0
        };
        if shared < CHECKPOINT_TOKENS {
            return self.create(lease, tokens, key).await;
        }
        let mut start = self
            .create(lease, tokens[..shared].to_vec(), key.clone())
            .await?;
        start.prefill().await?;
        let vacant = self.lease(&mut lock(&self.pool.table));
        let mut sequence = match vacant {
            Some(lease) => {
                let copy = self.copy(&start, lease).await?;
                start.checkpoint = true;
                copy
            }
            None => start,
        };
        sequence.append(&tokens[shared..]).await?;
        sequence.cached = 0;
        Ok(sequence)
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
        if let Some(grammar) = &turn.grammar {
            request.constraint = Constraint::Gbnf {
                grammar: grammar.clone(),
            };
        }
        async {
            let tokens = self.tokenize(prompt(&turn)).await?;
            let mut sequence = self
                .open(tokens, None, String::new(), request.timeout_ms)
                .await?;
            sequence.answer(request).await
        }
        .await
        .map(|resp| resp.text)
        .map_err(crate::runtime::delegate::decode_error)
    }

    pub(super) async fn prepare(&self, req: &GenerationRequest) -> HarnessResult<Sequence> {
        let pictures = |message: &ChatMessage| {
            message
                .parts
                .iter()
                .any(|part| matches!(part, ContentPart::Image { .. }))
        };
        if !req.tools.is_empty() || req.messages.iter().any(pictures) {
            return Err(HarnessError::invalid(
                "native engine requires text messages",
            ));
        }
        let tokens = self.tokenize(prompt(&chat_turn(req))).await?;
        let instructions = req
            .messages
            .iter()
            .take_while(|message| message.role == Role::System)
            .count();
        self.open(
            tokens,
            self.pool.key(&req.cache_key),
            opening(&req.messages[..instructions]),
            req.timeout_ms,
        )
        .await
    }

    pub(crate) async fn generate(
        &self,
        req: GenerationRequest,
    ) -> HarnessResult<GenerationResponse> {
        self.prepare(&req).await?.answer(req).await
    }

    /// Reads the start of a prompt before the request that needs it, if a slot is to spare.
    pub(crate) async fn prewarm(
        &self,
        prefix: &[ChatMessage],
        cache_key: &str,
    ) -> HarnessResult<PrewarmReport> {
        let start = Instant::now();
        let Some(key) = self.pool.key(cache_key).filter(|_| self.limits.slots > 1) else {
            return Ok(PrewarmReport::default());
        };
        let tokens = self.tokenize(opening(prefix)).await?;
        if tokens.len() < BLOCK_TOKENS || self.room(tokens.len()).is_err() {
            return Ok(PrewarmReport::default());
        }
        let mut longer = tokens.clone();
        longer.push(u32::MAX);
        let known = lock(&self.pool.table)
            .best(
                &key,
                &longer,
                !self.pool.append_only(),
                self.pool.checkpoints_hold(),
            )
            .map_or(0, |reuse| reuse.shared);
        if known < tokens.len() {
            let Some(lease) = self.spare().await else {
                return Ok(PrewarmReport::default());
            };
            let mut sequence = self.create(lease, tokens.clone(), Some(key)).await?;
            sequence.prefill().await?;
            sequence.checkpoint = self.pool.checkpoints_hold() && self.pool.wants_checkpoint();
        }
        Ok(PrewarmReport {
            cached_tokens: tokens.len() as u64,
            latency_ms: u64::try_from(start.elapsed().as_millis()).unwrap_or(u64::MAX),
        })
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
            let lease = self.spare().await.ok_or_else(all_in_use)?;
            let (held, len) = self.allocate(lease, Cmd::RestoreSeqState { path }).await?;
            let mut sequence = Sequence::new(held, Vec::new(), None);
            sequence.prompt_len = len;
            sequence.cached = len;
            Ok(Box::new(sequence) as Box<dyn KvSequence>)
        })
    }
}

fn all_in_use() -> HarnessError {
    HarnessError::unsupported("every native sequence is in use")
}

impl KvSequence for Sequence {
    fn prompt_len(&self) -> usize {
        self.prompt_len
    }
    fn fork(&self) -> BoxFuture<'_, HarnessResult<Box<dyn KvSequence>>> {
        Box::pin(async move {
            let lease = self.engine().spare().await.ok_or_else(all_in_use)?;
            let copy = self.engine().copy(self, lease).await?;
            Ok(Box::new(copy) as Box<dyn KvSequence>)
        })
    }
    fn rewind(&mut self, new_len: usize) -> BoxFuture<'_, HarnessResult<()>> {
        Box::pin(async move {
            self.take_back(new_len).await?;
            self.cached = new_len;
            Ok(())
        })
    }
    fn save(&self, path: PathBuf) -> BoxFuture<'_, HarnessResult<String>> {
        Box::pin(async move {
            let cmd = Cmd::SaveSeqState {
                seq_id: self.held.id,
                path,
            };
            match self.engine().call(cmd).await? {
                Reply::StateSaved { sha256, .. } => Ok(sha256),
                _ => Err(ipc("unexpected save reply")),
            }
        })
    }
    fn generate(
        &mut self,
        request: GenerationRequest,
    ) -> BoxFuture<'_, HarnessResult<GenerationResponse>> {
        Box::pin(self.answer(request))
    }
}

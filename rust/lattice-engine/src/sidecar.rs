use std::collections::BTreeMap;
use std::fs;
use std::path::Path;
use std::sync::Arc;

use lattice_harness_api::model::SamplingParams;
use lattice_harness_api::HarnessResult;
use lattice_ipc_proto::engine::{
    constant_time_eq, read_engine_frame, write_engine_frame, EngineCommand, EngineMemoryReport,
    EngineReply, ENGINE_PROTO_VERSION,
};
use sha2::{Digest, Sha256};
use tokio::io::{AsyncRead, AsyncWrite};

use crate::ffi_backend::NativeLlamaSession;
use crate::grammar::mask::VocabTable;
use crate::runtime::{EngineRuntime, NativeRuntime, NoRuntime};
use crate::sampler::{AllowListMask, SamplerChain, TokenMask};
use crate::sequence::SequenceManager;
use crate::sys::LlamaModel;

pub(crate) const NOT_ATTACHED: &str = "native llama session not attached";
const RESTORE_MAX_TOKENS: usize = 32_768;

pub(crate) struct SlotState<R> {
    pub(crate) runtime: R,
    n_seq_max: u32,
    seq_to_slot: BTreeMap<u64, i32>,
    evaluated_len: BTreeMap<u64, usize>,
    fork_logits: BTreeMap<u64, Arc<[f32]>>,
    vocab: Option<Arc<VocabTable>>,
}

impl<R: EngineRuntime> SlotState<R> {
    fn allocate_slot(&self) -> Result<i32, String> {
        let max = i32::try_from(self.n_seq_max).unwrap_or(i32::MAX);
        (0..max)
            .find(|candidate| !self.seq_to_slot.values().any(|used| used == candidate))
            .ok_or_else(|| format!("all {max} native engine sequence slots are in use"))
    }

    fn slot(&self, seq_id: u64) -> Result<i32, String> {
        self.seq_to_slot
            .get(&seq_id)
            .copied()
            .ok_or_else(|| format!("sequence {seq_id} not bound to native slot"))
    }

    /// Takes the runtime back so that the next decode can continue a sequence of `len` tokens.
    ///
    /// The last of them is dropped too, because its logits are needed again. Nothing changes
    /// when the runtime can't go back.
    fn go_back(&mut self, seq_id: u64, len: usize) -> Result<(), String> {
        let slot = self.slot(seq_id)?;
        let evaluated = self.evaluated_len.get(&seq_id).copied().unwrap_or(0);
        if len > evaluated || (len == evaluated && self.fork_logits.contains_key(&seq_id)) {
            return Ok(());
        }
        let keep = len.saturating_sub(1);
        self.runtime.truncate_slot(slot, keep)?;
        self.fork_logits.remove(&seq_id);
        self.evaluated_len.insert(seq_id, keep);
        Ok(())
    }

    pub(crate) fn vocab(&mut self) -> Arc<VocabTable> {
        if let Some(vocab) = &self.vocab {
            return Arc::clone(vocab);
        }
        let size = u32::try_from(self.runtime.vocab_size()).unwrap_or(u32::MAX);
        let pieces = (0..size)
            .map(|token| self.runtime.token_piece(token).unwrap_or_default())
            .collect();
        let eog = (0..size).map(|token| self.runtime.is_eog(token)).collect();
        let vocab = Arc::new(VocabTable::new(pieces, eog));
        self.vocab = Some(Arc::clone(&vocab));
        vocab
    }
}

pub struct EngineState<R = NoRuntime> {
    auth_token: String,
    authenticated: bool,
    pub(crate) sequences: SequenceManager,
    expert_cache_bytes: u64,
    pub(crate) native: Option<SlotState<R>>,
}

fn failure(message: impl Into<String>) -> EngineReply {
    EngineReply::Error {
        message: message.into(),
    }
}

impl EngineState<NoRuntime> {
    pub fn new(auth_token: impl Into<String>, bytes_per_token: u64) -> Self {
        Self {
            auth_token: auth_token.into(),
            authenticated: false,
            sequences: SequenceManager::new(bytes_per_token),
            expert_cache_bytes: 0,
            native: None,
        }
    }
}

impl<'m> EngineState<NativeRuntime<'m>> {
    pub fn with_native_session(
        auth_token: impl Into<String>,
        bytes_per_token: u64,
        model: &'m LlamaModel,
        session: NativeLlamaSession<'m>,
        n_seq_max: u32,
    ) -> Self {
        Self::with_runtime(
            auth_token,
            bytes_per_token,
            NativeRuntime::new(model, session),
            n_seq_max,
        )
    }
}

impl<R: EngineRuntime> EngineState<R> {
    pub fn with_runtime(
        auth_token: impl Into<String>,
        bytes_per_token: u64,
        runtime: R,
        n_seq_max: u32,
    ) -> Self {
        Self {
            auth_token: auth_token.into(),
            authenticated: false,
            sequences: SequenceManager::new(bytes_per_token),
            expert_cache_bytes: 0,
            native: Some(SlotState {
                runtime,
                n_seq_max: n_seq_max.max(1),
                seq_to_slot: BTreeMap::new(),
                evaluated_len: BTreeMap::new(),
                fork_logits: BTreeMap::new(),
                vocab: None,
            }),
        }
    }

    fn hello(&mut self, cmd: EngineCommand) -> (EngineReply, bool) {
        let EngineCommand::Hello { version, token } = cmd else {
            return (failure("hello authentication required"), true);
        };
        if version != ENGINE_PROTO_VERSION {
            return (
                failure(format!("unsupported protocol version {version}")),
                true,
            );
        }
        if !constant_time_eq(token.as_bytes(), self.auth_token.as_bytes()) {
            return (failure("invalid engine session token"), true);
        }
        self.authenticated = true;
        (
            EngineReply::Ready {
                version: ENGINE_PROTO_VERSION,
            },
            false,
        )
    }

    pub fn handle(&mut self, cmd: EngineCommand) -> (EngineReply, bool) {
        if !self.authenticated {
            return self.hello(cmd);
        }
        let result = match cmd {
            EngineCommand::Hello { .. } => Ok(EngineReply::Ready {
                version: ENGINE_PROTO_VERSION,
            }),
            EngineCommand::Shutdown => return (EngineReply::Goodbye, true),
            EngineCommand::MemoryReport => Ok(EngineReply::Memory(self.memory_report())),
            EngineCommand::Tokenize {
                text,
                add_special,
                parse_special,
            } => self.tokenize(&text, add_special, parse_special),
            EngineCommand::Detokenize { tokens } => self.detokenize(&tokens),
            EngineCommand::CreateSeq { tokens } => self.create(tokens),
            EngineCommand::ForkSeq { source_seq } => self.fork(source_seq),
            EngineCommand::AppendTokens { seq_id, tokens } => self
                .sequences
                .append(seq_id, &tokens)
                .map(|len| EngineReply::SeqUpdated { seq_id, len })
                .map_err(|err| err.to_string()),
            EngineCommand::RewindSeq { seq_id, new_len } => self.rewind(seq_id, new_len),
            EngineCommand::Prefill { seq_id } => self.prefill(seq_id),
            EngineCommand::SampleNext {
                seq_id,
                logits,
                sampling,
                allowed_tokens,
            } => self.sample_next(seq_id, &logits, sampling, allowed_tokens),
            EngineCommand::DecodeSample {
                seq_id,
                sampling,
                allowed_tokens,
            } => self.decode_sample(seq_id, sampling, allowed_tokens),
            EngineCommand::Generate {
                seq_id,
                sampling,
                max_tokens,
                stop,
                constraint,
            } => self.generate(seq_id, sampling, max_tokens, &stop, constraint.as_ref()),
            EngineCommand::SaveSeqState { seq_id, path } => self.save(seq_id, &path),
            EngineCommand::RestoreSeqState { path } => self.restore(&path),
            EngineCommand::DeleteSeq { seq_id } => self.delete(seq_id),
        };
        (result.unwrap_or_else(failure), false)
    }

    pub fn memory_report(&self) -> EngineMemoryReport {
        EngineMemoryReport {
            active_sequences: self.sequences.active_count(),
            total_tokens_resident: self.sequences.total_tokens(),
            kv_bytes: self.sequences.kv_bytes_used(),
            expert_cache_bytes: self.expert_cache_bytes,
            swa_window: self
                .native
                .as_ref()
                .map_or(0, |native| native.runtime.swa_window()),
        }
    }

    pub(crate) fn native_mut(&mut self) -> Result<&mut SlotState<R>, String> {
        self.native.as_mut().ok_or_else(|| NOT_ATTACHED.to_string())
    }

    fn tokenize(
        &mut self,
        text: &str,
        add_special: bool,
        parse_special: bool,
    ) -> Result<EngineReply, String> {
        let native = self.native_mut()?;
        let tokens = native.runtime.tokenize(text, add_special, parse_special)?;
        Ok(EngineReply::Tokenized { tokens })
    }

    fn detokenize(&mut self, tokens: &[u32]) -> Result<EngineReply, String> {
        let native = self.native_mut()?;
        let mut text = String::new();
        for &token in tokens {
            text.push_str(&native.runtime.token_piece(token)?);
        }
        Ok(EngineReply::Detokenized { text })
    }

    fn create(&mut self, tokens: Vec<u32>) -> Result<EngineReply, String> {
        let slot = match self.native.as_ref() {
            Some(native) => Some(native.allocate_slot()?),
            None => None,
        };
        let len = tokens.len();
        let seq_id = self.sequences.create(tokens);
        if let (Some(native), Some(slot)) = (self.native.as_mut(), slot) {
            native.seq_to_slot.insert(seq_id, slot);
            native.evaluated_len.insert(seq_id, 0);
        }
        Ok(EngineReply::SeqCreated { seq_id, len })
    }

    fn prefill(&mut self, seq_id: u64) -> Result<EngineReply, String> {
        let len = self
            .sequences
            .tokens(seq_id)
            .map_err(|err| err.to_string())?
            .len();
        let native = self.native_mut()?;
        if len > native.evaluated_len.get(&seq_id).copied().unwrap_or(0) {
            let (logits, _) = self.logits_for(seq_id)?;
            self.native_mut()?
                .fork_logits
                .insert(seq_id, Arc::from(logits));
        }
        Ok(EngineReply::SeqUpdated { seq_id, len })
    }

    fn prefill_fresh(&mut self, seq_id: u64) -> Result<(), String> {
        let Some(native) = &self.native else {
            return Ok(());
        };
        let len = self
            .sequences
            .tokens(seq_id)
            .map_err(|e| e.to_string())?
            .len();
        if len > 0 && native.evaluated_len.get(&seq_id) == Some(&0) {
            let (logits, _) = self.logits_for(seq_id)?;
            self.native_mut()?
                .fork_logits
                .insert(seq_id, Arc::from(logits));
        }
        Ok(())
    }

    fn fork(&mut self, source_seq: u64) -> Result<EngineReply, String> {
        self.prefill_fresh(source_seq)?;
        let plan = match self.native.as_ref() {
            Some(native) => {
                let src = native.slot(source_seq)?;
                let dst = native.allocate_slot()?;
                let eval = native.evaluated_len.get(&source_seq).copied().unwrap_or(0);
                Some((src, dst, eval))
            }
            None => None,
        };
        let seq_id = self
            .sequences
            .fork(source_seq)
            .map_err(|err| err.to_string())?;
        if let (Some(native), Some((src, dst, eval))) = (self.native.as_mut(), plan) {
            if let Err(err) = native.runtime.copy_slot(src, dst) {
                let _ = self.sequences.delete(seq_id);
                return Err(err);
            }
            if let Some(logits) = native.fork_logits.get(&source_seq).cloned() {
                native.fork_logits.insert(seq_id, logits);
            }
            native.seq_to_slot.insert(seq_id, dst);
            native.evaluated_len.insert(seq_id, eval);
        }
        let len = self.sequences.tokens(seq_id).map_or(0, <[u32]>::len);
        Ok(EngineReply::SeqCreated { seq_id, len })
    }

    fn rewind(&mut self, seq_id: u64, new_len: usize) -> Result<EngineReply, String> {
        let held = self
            .sequences
            .tokens(seq_id)
            .map_err(|err| err.to_string())?
            .len();
        if new_len <= held {
            if let Some(native) = self.native.as_mut() {
                native.go_back(seq_id, new_len)?;
            }
        }
        let len = self
            .sequences
            .rewind(seq_id, new_len)
            .map_err(|err| err.to_string())?;
        Ok(EngineReply::SeqUpdated { seq_id, len })
    }

    fn sample_next(
        &mut self,
        seq_id: u64,
        logits: &[f32],
        sampling: SamplingParams,
        allowed_tokens: Option<Vec<u32>>,
    ) -> Result<EngineReply, String> {
        let recent = self
            .sequences
            .tokens(seq_id)
            .map_err(|err| err.to_string())?
            .to_vec();
        let mask = allowed_tokens.map(AllowListMask::new);
        let mut chain = SamplerChain::from_params(sampling);
        let mask_ref = mask.as_ref().map(|m| m as &dyn TokenMask);
        let token = chain
            .sample(logits, &recent, mask_ref)
            .ok_or("no valid token available under mask")?;
        let len = self
            .sequences
            .append(seq_id, &[token])
            .map_err(|err| err.to_string())?;
        Ok(EngineReply::Sampled { seq_id, token, len })
    }

    pub(crate) fn logits_for(&mut self, seq_id: u64) -> Result<(Vec<f32>, Vec<u32>), String> {
        let tokens = self
            .sequences
            .tokens(seq_id)
            .map_err(|err| err.to_string())?
            .to_vec();
        if tokens.is_empty() {
            return Err(format!("sequence {seq_id} is empty"));
        }
        let native = self.native_mut()?;
        let slot = native.slot(seq_id)?;
        let mut eval = native
            .evaluated_len
            .get(&seq_id)
            .copied()
            .unwrap_or(0)
            .min(tokens.len());
        if let Some(logits) = native.fork_logits.remove(&seq_id) {
            if eval == tokens.len() {
                return Ok((logits.to_vec(), tokens));
            }
        }
        if eval >= tokens.len() {
            eval = tokens.len() - 1;
            native.runtime.truncate_slot(slot, eval)?;
        }
        while tokens.len() - eval > 512 {
            native
                .runtime
                .decode(slot, eval, &tokens[eval..eval + 512])?;
            eval += 512;
            native.evaluated_len.insert(seq_id, eval);
        }
        let logits = native.runtime.decode(slot, eval, &tokens[eval..])?;
        native.evaluated_len.insert(seq_id, tokens.len());
        Ok((logits, tokens))
    }

    fn decode_sample(
        &mut self,
        seq_id: u64,
        sampling: SamplingParams,
        allowed_tokens: Option<Vec<u32>>,
    ) -> Result<EngineReply, String> {
        let (logits, recent) = self.logits_for(seq_id)?;
        let mask = allowed_tokens.map(AllowListMask::new);
        let mask_ref = mask.as_ref().map(|m| m as &dyn TokenMask);
        let token = SamplerChain::from_params(sampling)
            .sample(&logits, &recent, mask_ref)
            .ok_or("no valid token under sampler mask")?;
        let len = self
            .sequences
            .append(seq_id, &[token])
            .map_err(|err| err.to_string())?;
        Ok(EngineReply::Sampled { seq_id, token, len })
    }

    fn save(&mut self, seq_id: u64, path: &Path) -> Result<EngineReply, String> {
        self.prefill_fresh(seq_id)?;
        if let Some(native) = self.native.as_mut() {
            let tokens = self
                .sequences
                .tokens(seq_id)
                .map_err(|err| err.to_string())?;
            let slot = native.slot(seq_id)?;
            let eval = native
                .evaluated_len
                .get(&seq_id)
                .copied()
                .unwrap_or(tokens.len())
                .min(tokens.len());
            let bytes = native.runtime.save_slot(path, slot, &tokens[..eval])?;
            let sha256 = sha256_file_hex(path).unwrap_or_default();
            return Ok(EngineReply::StateSaved { bytes, sha256 });
        }
        let (bytes, sha256) = self
            .sequences
            .save_state(seq_id, path)
            .map_err(|err| err.to_string())?;
        Ok(EngineReply::StateSaved { bytes, sha256 })
    }

    fn restore(&mut self, path: &Path) -> Result<EngineReply, String> {
        if let Some(native) = self.native.as_mut() {
            let slot = native.allocate_slot()?;
            let tokens = native
                .runtime
                .restore_slot(path, slot, RESTORE_MAX_TOKENS)?;
            let len = tokens.len();
            let seq_id = self.sequences.create(tokens);
            native.seq_to_slot.insert(seq_id, slot);
            native.evaluated_len.insert(seq_id, len);
            return Ok(EngineReply::StateRestored { seq_id, len });
        }
        let (seq_id, len) = self
            .sequences
            .restore_state(path)
            .map_err(|err| err.to_string())?;
        Ok(EngineReply::StateRestored { seq_id, len })
    }

    fn delete(&mut self, seq_id: u64) -> Result<EngineReply, String> {
        if let Some(native) = self.native.as_mut() {
            if let Some(slot) = native.seq_to_slot.remove(&seq_id) {
                let _ = native.runtime.clear_slot(slot);
            }
            native.fork_logits.remove(&seq_id);
            native.evaluated_len.remove(&seq_id);
        }
        self.sequences
            .delete(seq_id)
            .map(|()| EngineReply::Deleted { seq_id })
            .map_err(|err| err.to_string())
    }
}

fn sha256_file_hex(path: &Path) -> std::io::Result<String> {
    let raw = fs::read(path)?;
    let digest = Sha256::digest(&raw);
    let mut out = String::with_capacity(64);
    for byte in digest {
        use std::fmt::Write as _;
        let _ = write!(&mut out, "{byte:02x}");
    }
    Ok(out)
}

async fn serve_state<S: AsyncRead + AsyncWrite + Unpin, R: EngineRuntime>(
    mut stream: S,
    mut state: EngineState<R>,
) -> HarnessResult<()> {
    while let Some(cmd) = read_engine_frame::<_, EngineCommand>(&mut stream).await? {
        let (reply, close) = state.handle(cmd);
        write_engine_frame(&mut stream, &reply).await?;
        if close {
            break;
        }
    }
    Ok(())
}

pub async fn serve_stream<S: AsyncRead + AsyncWrite + Unpin>(
    stream: S,
    auth_token: String,
    bytes_per_token: u64,
) -> HarnessResult<()> {
    serve_state(stream, EngineState::new(auth_token, bytes_per_token)).await
}

pub async fn serve_stream_with_runtime<S: AsyncRead + AsyncWrite + Unpin, R: EngineRuntime>(
    stream: S,
    auth_token: String,
    bytes_per_token: u64,
    runtime: R,
    n_seq_max: u32,
) -> HarnessResult<()> {
    let state = EngineState::with_runtime(auth_token, bytes_per_token, runtime, n_seq_max);
    serve_state(stream, state).await
}

pub async fn serve_stream_with_native<'m, S: AsyncRead + AsyncWrite + Unpin>(
    stream: S,
    auth_token: String,
    bytes_per_token: u64,
    model: &'m LlamaModel,
    session: NativeLlamaSession<'m>,
    n_seq_max: u32,
) -> HarnessResult<()> {
    let runtime = NativeRuntime::new(model, session);
    serve_stream_with_runtime(stream, auth_token, bytes_per_token, runtime, n_seq_max).await
}

#[cfg(test)]
#[path = "sidecar_tests.rs"]
mod tests;

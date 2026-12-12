use std::collections::BTreeMap;
use std::fs;

use lattice_engine_sys::LlamaModel;
use lattice_harness_api::{HarnessError, HarnessResult};
use sha2::{Digest, Sha256};
use tokio::io::{AsyncRead, AsyncWrite};

use crate::ffi_backend::NativeLlamaSession;
use crate::protocol::{
    constant_time_eq, read_engine_frame, write_engine_frame, EngineCommand, EngineMemoryReport,
    EngineReply, ENGINE_PROTO_VERSION,
};
use crate::sampler::{AllowListMask, SamplerChain};
use crate::sequence::SequenceManager;

struct NativeSlotState<'m> {
    model: &'m LlamaModel,
    session: NativeLlamaSession<'m>,
    n_seq_max: u32,
    seq_to_slot: BTreeMap<u64, i32>,
    evaluated_len: BTreeMap<u64, usize>,
}

impl<'m> NativeSlotState<'m> {
    fn allocate_slot(&self) -> Result<i32, String> {
        let max = i32::try_from(self.n_seq_max).unwrap_or(i32::MAX);
        for candidate in 0..max {
            if !self.seq_to_slot.values().any(|&used| used == candidate) {
                return Ok(candidate);
            }
        }
        Err(format!("all {max} native engine sequence slots are in use"))
    }
}

pub struct EngineState<'m> {
    auth_token: String,
    authenticated: bool,
    sequences: SequenceManager,
    expert_cache_bytes: u64,
    native: Option<NativeSlotState<'m>>,
}

impl EngineState<'static> {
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

impl<'m> EngineState<'m> {
    pub fn with_native_session(
        auth_token: impl Into<String>,
        bytes_per_token: u64,
        model: &'m LlamaModel,
        session: NativeLlamaSession<'m>,
        n_seq_max: u32,
    ) -> Self {
        Self {
            auth_token: auth_token.into(),
            authenticated: false,
            sequences: SequenceManager::new(bytes_per_token),
            expert_cache_bytes: 0,
            native: Some(NativeSlotState {
                model,
                session,
                n_seq_max: n_seq_max.max(1),
                seq_to_slot: BTreeMap::new(),
                evaluated_len: BTreeMap::new(),
            }),
        }
    }

    pub fn handle(&mut self, cmd: EngineCommand) -> (EngineReply, bool) {
        if !self.authenticated {
            return match cmd {
                EngineCommand::Hello { version, token } => {
                    if version != ENGINE_PROTO_VERSION {
                        (
                            EngineReply::Error {
                                message: format!("unsupported protocol version {version}"),
                            },
                            true,
                        )
                    } else if !constant_time_eq(token.as_bytes(), self.auth_token.as_bytes()) {
                        (
                            EngineReply::Error {
                                message: "invalid engine session token".into(),
                            },
                            true,
                        )
                    } else {
                        self.authenticated = true;
                        (
                            EngineReply::Ready {
                                version: ENGINE_PROTO_VERSION,
                            },
                            false,
                        )
                    }
                }
                _ => (
                    EngineReply::Error {
                        message: "hello authentication required".into(),
                    },
                    true,
                ),
            };
        }

        match cmd {
            EngineCommand::Hello { .. } => (
                EngineReply::Ready {
                    version: ENGINE_PROTO_VERSION,
                },
                false,
            ),
            EngineCommand::Tokenize { text, add_special } => {
                let Some(native) = self.native.as_ref() else {
                    return (
                        EngineReply::Error {
                            message: "native llama session not attached".into(),
                        },
                        false,
                    );
                };
                match native.model.tokenize(&text, add_special, false) {
                    Ok(raw) => {
                        let tokens = raw
                            .into_iter()
                            .filter_map(|t| u32::try_from(t).ok())
                            .collect();
                        (EngineReply::Tokenized { tokens }, false)
                    }
                    Err(err) => (
                        EngineReply::Error {
                            message: err.to_string(),
                        },
                        false,
                    ),
                }
            }
            EngineCommand::CreateSeq { tokens } => {
                let slot = if let Some(native) = self.native.as_ref() {
                    match native.allocate_slot() {
                        Ok(s) => Some(s),
                        Err(message) => return (EngineReply::Error { message }, false),
                    }
                } else {
                    None
                };
                let len = tokens.len();
                let seq_id = self.sequences.create(tokens);
                if let (Some(native), Some(slot_id)) = (self.native.as_mut(), slot) {
                    native.seq_to_slot.insert(seq_id, slot_id);
                    native.evaluated_len.insert(seq_id, 0);
                }
                (EngineReply::SeqCreated { seq_id, len }, false)
            }
            EngineCommand::ForkSeq { source_seq } => {
                let native_plan = if let Some(native) = self.native.as_ref() {
                    let Some(&src_slot) = native.seq_to_slot.get(&source_seq) else {
                        return (
                            EngineReply::Error {
                                message: format!("sequence {source_seq} not bound to native slot"),
                            },
                            false,
                        );
                    };
                    let dst_slot = match native.allocate_slot() {
                        Ok(s) => s,
                        Err(message) => return (EngineReply::Error { message }, false),
                    };
                    let eval_len = native.evaluated_len.get(&source_seq).copied().unwrap_or(0);
                    Some((src_slot, dst_slot, eval_len))
                } else {
                    None
                };
                match self.sequences.fork(source_seq) {
                    Ok(seq_id) => {
                        if let (Some(native), Some((src_slot, dst_slot, eval_len))) =
                            (self.native.as_mut(), native_plan)
                        {
                            if let Err(err) = native.session.fork_sequence(src_slot, dst_slot) {
                                let _ = self.sequences.delete(seq_id);
                                return (
                                    EngineReply::Error {
                                        message: err.to_string(),
                                    },
                                    false,
                                );
                            }
                            native.seq_to_slot.insert(seq_id, dst_slot);
                            native.evaluated_len.insert(seq_id, eval_len);
                        }
                        let len = self.sequences.tokens(seq_id).map_or(0, <[u32]>::len);
                        (EngineReply::SeqCreated { seq_id, len }, false)
                    }
                    Err(err) => (
                        EngineReply::Error {
                            message: err.to_string(),
                        },
                        false,
                    ),
                }
            }
            EngineCommand::AppendTokens { seq_id, tokens } => {
                match self.sequences.append(seq_id, &tokens) {
                    Ok(len) => (EngineReply::SeqUpdated { seq_id, len }, false),
                    Err(err) => (
                        EngineReply::Error {
                            message: err.to_string(),
                        },
                        false,
                    ),
                }
            }
            EngineCommand::RewindSeq { seq_id, new_len } => {
                match self.sequences.rewind(seq_id, new_len) {
                    Ok(len) => {
                        if let Some(native) = self.native.as_mut() {
                            if let Some(&slot) = native.seq_to_slot.get(&seq_id) {
                                let pos = i32::try_from(len).unwrap_or(i32::MAX);
                                if let Err(err) = native.session.rewind_sequence(slot, pos) {
                                    return (
                                        EngineReply::Error {
                                            message: err.to_string(),
                                        },
                                        false,
                                    );
                                }
                                if let Some(eval) = native.evaluated_len.get_mut(&seq_id) {
                                    *eval = (*eval).min(len);
                                }
                            }
                        }
                        (EngineReply::SeqUpdated { seq_id, len }, false)
                    }
                    Err(err) => (
                        EngineReply::Error {
                            message: err.to_string(),
                        },
                        false,
                    ),
                }
            }
            EngineCommand::SampleNext {
                seq_id,
                logits,
                sampling,
                allowed_tokens,
            } => {
                let recent = match self.sequences.tokens(seq_id) {
                    Ok(toks) => toks.to_vec(),
                    Err(err) => {
                        return (
                            EngineReply::Error {
                                message: err.to_string(),
                            },
                            false,
                        )
                    }
                };
                let mask = allowed_tokens.map(AllowListMask::new);
                let mut chain = SamplerChain::from_params(sampling);
                let mask_ref = mask.as_ref().map(|m| m as &dyn crate::sampler::TokenMask);
                match chain.sample(&logits, &recent, mask_ref) {
                    Some(token) => match self.sequences.append(seq_id, &[token]) {
                        Ok(len) => (EngineReply::Sampled { seq_id, token, len }, false),
                        Err(err) => (
                            EngineReply::Error {
                                message: err.to_string(),
                            },
                            false,
                        ),
                    },
                    None => (
                        EngineReply::Error {
                            message: "no valid token available under mask".into(),
                        },
                        false,
                    ),
                }
            }
            EngineCommand::DecodeSample {
                seq_id,
                sampling,
                allowed_tokens,
            } => {
                let tokens = match self.sequences.tokens(seq_id) {
                    Ok(toks) => toks.to_vec(),
                    Err(err) => {
                        return (
                            EngineReply::Error {
                                message: err.to_string(),
                            },
                            false,
                        )
                    }
                };
                let Some(native) = self.native.as_mut() else {
                    return (
                        EngineReply::Error {
                            message: "native llama session not attached".into(),
                        },
                        false,
                    );
                };
                let Some(&slot) = native.seq_to_slot.get(&seq_id) else {
                    return (
                        EngineReply::Error {
                            message: format!("sequence {seq_id} not bound to native slot"),
                        },
                        false,
                    );
                };
                let eval_len = native.evaluated_len.get(&seq_id).copied().unwrap_or(0);
                if eval_len >= tokens.len() {
                    return (
                        EngineReply::Error {
                            message: "no unevaluated tokens to decode".into(),
                        },
                        false,
                    );
                }
                let suffix: Vec<i32> = tokens[eval_len..]
                    .iter()
                    .filter_map(|&t| i32::try_from(t).ok())
                    .collect();
                let start_pos = i32::try_from(eval_len).unwrap_or(i32::MAX);
                match native.session.prefill_and_sample(
                    slot,
                    start_pos,
                    &suffix,
                    sampling,
                    allowed_tokens,
                ) {
                    Ok(token) => {
                        native.evaluated_len.insert(seq_id, tokens.len());
                        match self.sequences.append(seq_id, &[token]) {
                            Ok(len) => (EngineReply::Sampled { seq_id, token, len }, false),
                            Err(err) => (
                                EngineReply::Error {
                                    message: err.to_string(),
                                },
                                false,
                            ),
                        }
                    }
                    Err(err) => (
                        EngineReply::Error {
                            message: err.to_string(),
                        },
                        false,
                    ),
                }
            }
            EngineCommand::SaveSeqState { seq_id, path } => {
                if let Some(native) = self.native.as_mut() {
                    let tokens = match self.sequences.tokens(seq_id) {
                        Ok(toks) => toks,
                        Err(err) => {
                            return (
                                EngineReply::Error {
                                    message: err.to_string(),
                                },
                                false,
                            )
                        }
                    };
                    let Some(&slot) = native.seq_to_slot.get(&seq_id) else {
                        return (
                            EngineReply::Error {
                                message: format!("sequence {seq_id} not bound to native slot"),
                            },
                            false,
                        );
                    };
                    let eval_len = native
                        .evaluated_len
                        .get(&seq_id)
                        .copied()
                        .unwrap_or(tokens.len())
                        .min(tokens.len());
                    let i32_tokens: Vec<i32> = tokens[..eval_len]
                        .iter()
                        .filter_map(|&t| i32::try_from(t).ok())
                        .collect();
                    match native.session.save_state(&path, slot, &i32_tokens) {
                        Ok(bytes) => {
                            let sha256 = sha256_file_hex(&path).unwrap_or_default();
                            return (
                                EngineReply::StateSaved {
                                    bytes: bytes as u64,
                                    sha256,
                                },
                                false,
                            );
                        }
                        Err(err) => {
                            return (
                                EngineReply::Error {
                                    message: err.to_string(),
                                },
                                false,
                            )
                        }
                    }
                }
                match self.sequences.save_state(seq_id, &path) {
                    Ok((bytes, sha256)) => (EngineReply::StateSaved { bytes, sha256 }, false),
                    Err(err) => (
                        EngineReply::Error {
                            message: err.to_string(),
                        },
                        false,
                    ),
                }
            }
            EngineCommand::RestoreSeqState { path } => {
                if let Some(native) = self.native.as_mut() {
                    let slot = match native.allocate_slot() {
                        Ok(s) => s,
                        Err(message) => return (EngineReply::Error { message }, false),
                    };
                    match native.session.restore_state(&path, slot, 32_768) {
                        Ok((_bytes, raw_tokens)) => {
                            let tokens: Vec<u32> = raw_tokens
                                .into_iter()
                                .filter_map(|t| u32::try_from(t).ok())
                                .collect();
                            let len = tokens.len();
                            let seq_id = self.sequences.create(tokens);
                            native.seq_to_slot.insert(seq_id, slot);
                            native.evaluated_len.insert(seq_id, len);
                            return (EngineReply::StateRestored { seq_id, len }, false);
                        }
                        Err(err) => {
                            return (
                                EngineReply::Error {
                                    message: err.to_string(),
                                },
                                false,
                            )
                        }
                    }
                }
                match self.sequences.restore_state(&path) {
                    Ok((seq_id, len)) => (EngineReply::StateRestored { seq_id, len }, false),
                    Err(err) => (
                        EngineReply::Error {
                            message: err.to_string(),
                        },
                        false,
                    ),
                }
            }
            EngineCommand::DeleteSeq { seq_id } => {
                if let Some(native) = self.native.as_mut() {
                    if let Some(slot) = native.seq_to_slot.remove(&seq_id) {
                        let _ = native.session.delete_sequence(slot);
                    }
                    native.evaluated_len.remove(&seq_id);
                }
                match self.sequences.delete(seq_id) {
                    Ok(()) => (EngineReply::Deleted { seq_id }, false),
                    Err(err) => (
                        EngineReply::Error {
                            message: err.to_string(),
                        },
                        false,
                    ),
                }
            }
            EngineCommand::MemoryReport => (
                EngineReply::Memory(EngineMemoryReport {
                    active_sequences: self.sequences.active_count(),
                    total_tokens_resident: self.sequences.total_tokens(),
                    kv_bytes: self.sequences.kv_bytes_used(),
                    expert_cache_bytes: self.expert_cache_bytes,
                }),
                false,
            ),
            EngineCommand::Shutdown => (EngineReply::Goodbye, true),
        }
    }
}

fn sha256_file_hex(path: &std::path::Path) -> std::io::Result<String> {
    let raw = fs::read(path)?;
    let digest = Sha256::digest(&raw);
    let mut out = String::with_capacity(64);
    for byte in digest {
        use std::fmt::Write as _;
        let _ = write!(&mut out, "{byte:02x}");
    }
    Ok(out)
}

pub async fn serve_stream<S: AsyncRead + AsyncWrite + Unpin>(
    mut stream: S,
    auth_token: String,
    bytes_per_token: u64,
) -> HarnessResult<()> {
    let mut state = EngineState::new(auth_token, bytes_per_token);
    while let Some(cmd) = read_engine_frame::<_, EngineCommand>(&mut stream).await? {
        let (reply, close) = state.handle(cmd);
        write_engine_frame(&mut stream, &reply).await?;
        if close {
            break;
        }
    }
    Ok(())
}

pub async fn serve_stream_with_native<'m, S: AsyncRead + AsyncWrite + Unpin>(
    mut stream: S,
    auth_token: String,
    bytes_per_token: u64,
    model: &'m LlamaModel,
    session: NativeLlamaSession<'m>,
    n_seq_max: u32,
) -> HarnessResult<()> {
    let mut state =
        EngineState::with_native_session(auth_token, bytes_per_token, model, session, n_seq_max);
    while let Some(cmd) = read_engine_frame::<_, EngineCommand>(&mut stream).await? {
        let (reply, close) = state.handle(cmd);
        write_engine_frame(&mut stream, &reply).await?;
        if close {
            break;
        }
    }
    Ok(())
}

pub struct EngineClient<S> {
    stream: S,
}

impl<S: AsyncRead + AsyncWrite + Unpin> EngineClient<S> {
    pub async fn connect(mut stream: S, token: impl Into<String>) -> HarnessResult<Self> {
        write_engine_frame(
            &mut stream,
            &EngineCommand::Hello {
                version: ENGINE_PROTO_VERSION,
                token: token.into(),
            },
        )
        .await?;
        match read_engine_frame::<_, EngineReply>(&mut stream).await? {
            Some(EngineReply::Ready {
                version: ENGINE_PROTO_VERSION,
            }) => Ok(Self { stream }),
            Some(EngineReply::Error { message }) => Err(HarnessError::ipc(message)),
            _ => Err(HarnessError::ipc("unexpected handshake reply")),
        }
    }

    pub async fn call(&mut self, cmd: EngineCommand) -> HarnessResult<EngineReply> {
        write_engine_frame(&mut self.stream, &cmd).await?;
        read_engine_frame(&mut self.stream)
            .await?
            .ok_or_else(|| HarnessError::ipc("engine closed connection"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lattice_harness_api::model::SamplingParams;

    #[tokio::test]
    async fn sidecar_authenticates_runs_sequences_samples_and_reports_memory() {
        let (client_io, server_io) = tokio::io::duplex(64 * 1024);
        let server = tokio::spawn(serve_stream(server_io, "tok-256".into(), 512));

        let mut client = EngineClient::connect(client_io, "tok-256")
            .await
            .expect("connect");
        let seq_id = match client
            .call(EngineCommand::CreateSeq {
                tokens: vec![1, 2, 3],
            })
            .await
            .expect("create")
        {
            EngineReply::SeqCreated { seq_id, len } => {
                assert_eq!(len, 3);
                seq_id
            }
            other => panic!("unexpected {other:?}"),
        };

        let sampled = client
            .call(EngineCommand::SampleNext {
                seq_id,
                logits: vec![0.1, 2.0, 9.0, 4.0],
                sampling: SamplingParams {
                    temperature: 0.0,
                    ..SamplingParams::default()
                },
                allowed_tokens: Some(vec![0, 1, 3]),
            })
            .await
            .expect("sample");
        assert_eq!(
            sampled,
            EngineReply::Sampled {
                seq_id,
                token: 3,
                len: 4
            }
        );

        let mem = client.call(EngineCommand::MemoryReport).await.expect("mem");
        assert!(matches!(
            mem,
            EngineReply::Memory(EngineMemoryReport {
                active_sequences: 1,
                total_tokens_resident: 4,
                kv_bytes: 2048,
                ..
            })
        ));

        assert_eq!(
            client.call(EngineCommand::Shutdown).await.expect("stop"),
            EngineReply::Goodbye
        );
        server.await.expect("join").expect("serve");
    }

    #[tokio::test]
    async fn sidecar_rejects_wrong_token() {
        let (client_io, server_io) = tokio::io::duplex(4096);
        let server = tokio::spawn(serve_stream(server_io, "good-token".into(), 512));
        let err = EngineClient::connect(client_io, "wrong-token").await;
        assert!(err.is_err());
        let _ = server.await;
    }

    #[tokio::test]
    async fn disconnect_and_restart_leave_no_live_sequences() {
        for cycle in 0..100 {
            let (io, peer) = tokio::io::duplex(4096);
            let server = tokio::spawn(serve_stream(peer, "token".into(), 512));
            let mut client = EngineClient::connect(io, "token").await.expect("connect");
            assert!(matches!(
                client
                    .call(EngineCommand::MemoryReport)
                    .await
                    .expect("memory"),
                EngineReply::Memory(EngineMemoryReport {
                    active_sequences: 0,
                    kv_bytes: 0,
                    ..
                })
            ));
            let EngineReply::SeqCreated { seq_id, .. } = client
                .call(EngineCommand::CreateSeq { tokens: vec![1, 2] })
                .await
                .expect("sequence")
            else {
                panic!("missing sequence")
            };
            if cycle % 2 == 0 {
                client
                    .call(EngineCommand::DeleteSeq { seq_id })
                    .await
                    .expect("delete");
                assert!(matches!(
                    client
                        .call(EngineCommand::MemoryReport)
                        .await
                        .expect("memory"),
                    EngineReply::Memory(EngineMemoryReport {
                        active_sequences: 0,
                        kv_bytes: 0,
                        ..
                    })
                ));
            }
            drop(client);
            tokio::time::timeout(std::time::Duration::from_secs(2), server)
                .await
                .expect("shutdown")
                .expect("join")
                .expect("serve");
        }
    }

    #[tokio::test]
    async fn truncated_frame_and_wrong_peer_version_are_rejected() {
        for frame in [vec![1], vec![1, 0, 0, 0], vec![1, 0, 0, 0, b'{']] {
            assert!(read_engine_frame::<_, EngineReply>(&mut frame.as_slice())
                .await
                .is_err());
        }
        let (io, mut peer) = tokio::io::duplex(4096);
        write_engine_frame(
            &mut peer,
            &EngineReply::Ready {
                version: ENGINE_PROTO_VERSION + 1,
            },
        )
        .await
        .expect("reply");
        assert!(EngineClient::connect(io, "token").await.is_err());
    }
}

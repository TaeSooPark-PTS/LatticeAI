use tokio::io::{AsyncRead, AsyncWrite};

use lattice_harness_api::{HarnessError, HarnessResult};

use crate::protocol::{
    constant_time_eq, read_engine_frame, write_engine_frame, EngineCommand, EngineMemoryReport,
    EngineReply, ENGINE_PROTO_VERSION,
};
use crate::sampler::{AllowListMask, SamplerChain};
use crate::sequence::SequenceManager;

pub struct EngineState {
    auth_token: String,
    authenticated: bool,
    sequences: SequenceManager,
    expert_cache_bytes: u64,
}

impl EngineState {
    pub fn new(auth_token: impl Into<String>, bytes_per_token: u64) -> Self {
        Self {
            auth_token: auth_token.into(),
            authenticated: false,
            sequences: SequenceManager::new(bytes_per_token),
            expert_cache_bytes: 0,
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
            EngineCommand::CreateSeq { tokens } => {
                let len = tokens.len();
                let seq_id = self.sequences.create(tokens);
                (EngineReply::SeqCreated { seq_id, len }, false)
            }
            EngineCommand::ForkSeq { source_seq } => match self.sequences.fork(source_seq) {
                Ok(seq_id) => {
                    let len = self.sequences.tokens(seq_id).map_or(0, <[u32]>::len);
                    (EngineReply::SeqCreated { seq_id, len }, false)
                }
                Err(err) => (
                    EngineReply::Error {
                        message: err.to_string(),
                    },
                    false,
                ),
            },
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
                    Ok(len) => (EngineReply::SeqUpdated { seq_id, len }, false),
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
            EngineCommand::SaveSeqState { seq_id, path } => {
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
            EngineCommand::RestoreSeqState { path } => match self.sequences.restore_state(&path) {
                Ok((seq_id, len)) => (EngineReply::StateRestored { seq_id, len }, false),
                Err(err) => (
                    EngineReply::Error {
                        message: err.to_string(),
                    },
                    false,
                ),
            },
            EngineCommand::DeleteSeq { seq_id } => match self.sequences.delete(seq_id) {
                Ok(()) => (EngineReply::Deleted { seq_id }, false),
                Err(err) => (
                    EngineReply::Error {
                        message: err.to_string(),
                    },
                    false,
                ),
            },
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
            Some(EngineReply::Ready { .. }) => Ok(Self { stream }),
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
}

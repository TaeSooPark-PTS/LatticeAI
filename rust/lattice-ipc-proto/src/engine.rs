use std::path::PathBuf;

use lattice_harness_api::model::SamplingParams;
use lattice_harness_api::{HarnessError, HarnessResult};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

pub const NATIVE_ENGINE_ENV: &str = "LATTICEAI_NATIVE_ENGINE";
pub const ENGINE_TOKEN_ENV: &str = "LATTICEAI_ENGINE_TOKEN";
pub const ENGINE_SOCKET_ENV: &str = "LATTICEAI_ENGINE_SOCKET";
pub const ENGINE_MODEL_ENV: &str = "LATTICEAI_ENGINE_MODEL";
/// Bytes one token takes in the KV cache of the model the engine is started with.
pub const ENGINE_KV_TOKEN_BYTES_ENV: &str = "LATTICEAI_ENGINE_KV_TOKEN_BYTES";
pub const REWIND_UNSUPPORTED: &str = "native sequence cannot rewind";
pub const ENGINE_PROTO_VERSION: u32 = 2;
pub const MAX_ENGINE_FRAME_BYTES: usize = 8 * 1024 * 1024;

pub fn native_engine_flag(raw: Option<&str>) -> bool {
    raw.is_some_and(|raw| {
        matches!(
            raw.trim().to_ascii_lowercase().as_str(),
            "1" | "true" | "on"
        )
    })
}

pub fn native_engine_enabled() -> bool {
    native_engine_flag(std::env::var(NATIVE_ENGINE_ENV).ok().as_deref())
}

pub fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (&x, &y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum EngineConstraint {
    JsonSchema { schema: Value },
    Gbnf { grammar: String },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EngineStopReason {
    EndOfGeneration,
    GrammarComplete,
    StopSequence,
    MaxTokens,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "cmd", rename_all = "snake_case")]
pub enum EngineCommand {
    Hello {
        version: u32,
        token: String,
    },
    CreateSeq {
        tokens: Vec<u32>,
    },
    ForkSeq {
        source_seq: u64,
    },
    AppendTokens {
        seq_id: u64,
        tokens: Vec<u32>,
    },
    RewindSeq {
        seq_id: u64,
        new_len: usize,
    },
    /// Evaluates every token of the sequence that is not evaluated yet, without sampling.
    Prefill {
        seq_id: u64,
    },
    SampleNext {
        seq_id: u64,
        logits: Vec<f32>,
        sampling: SamplingParams,
        allowed_tokens: Option<Vec<u32>>,
    },
    Tokenize {
        text: String,
        add_special: bool,
        #[serde(default)]
        parse_special: bool,
    },
    Detokenize {
        tokens: Vec<u32>,
    },
    DecodeSample {
        seq_id: u64,
        sampling: SamplingParams,
        allowed_tokens: Option<Vec<u32>>,
    },
    Generate {
        seq_id: u64,
        sampling: SamplingParams,
        max_tokens: u32,
        #[serde(default)]
        stop: Vec<String>,
        #[serde(default)]
        constraint: Option<EngineConstraint>,
    },
    SaveSeqState {
        seq_id: u64,
        path: PathBuf,
    },
    RestoreSeqState {
        path: PathBuf,
    },
    DeleteSeq {
        seq_id: u64,
    },
    MemoryReport,
    Shutdown,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct EngineMetrics {
    pub prompt_tokens: u32,
    pub cached_tokens: u32,
    pub decode_tokens: u32,
    pub prefill_ms: u32,
    pub decode_ms: u32,
    pub spec_proposed: u32,
    pub spec_accepted: u32,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct EngineMemoryReport {
    pub active_sequences: usize,
    pub total_tokens_resident: usize,
    pub kv_bytes: u64,
    pub expert_cache_bytes: u64,
    /// Tokens the sliding-window layers of the model look back over. Zero when every layer keeps
    /// the whole sequence, which is what makes a rewind to any length possible.
    #[serde(default)]
    pub swa_window: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum EngineReply {
    Ready {
        version: u32,
    },
    Tokenized {
        tokens: Vec<u32>,
    },
    Detokenized {
        text: String,
    },
    SeqCreated {
        seq_id: u64,
        len: usize,
    },
    SeqUpdated {
        seq_id: u64,
        len: usize,
    },
    Sampled {
        seq_id: u64,
        token: u32,
        len: usize,
    },
    Generated {
        seq_id: u64,
        tokens: Vec<u32>,
        text: String,
        len: usize,
        stop_reason: EngineStopReason,
    },
    StateSaved {
        bytes: u64,
        sha256: String,
    },
    StateRestored {
        seq_id: u64,
        len: usize,
    },
    Deleted {
        seq_id: u64,
    },
    Memory(EngineMemoryReport),
    Goodbye,
    Error {
        message: String,
    },
}

pub fn encode_binary_frame<T: Serialize>(value: &T) -> HarnessResult<Vec<u8>> {
    let payload = serde_json::to_vec(value)
        .map_err(|err| HarnessError::ipc(format!("engine encode failed: {err}")))?;
    if payload.len() > MAX_ENGINE_FRAME_BYTES {
        return Err(HarnessError::ipc(format!(
            "engine frame {} exceeds {MAX_ENGINE_FRAME_BYTES} bytes",
            payload.len()
        )));
    }
    let mut out = Vec::with_capacity(4 + payload.len());
    out.extend_from_slice(&(payload.len() as u32).to_le_bytes());
    out.extend_from_slice(&payload);
    Ok(out)
}

pub fn decode_binary_frame<T: for<'de> Deserialize<'de>>(
    bytes: &[u8],
) -> HarnessResult<Option<(T, usize)>> {
    if bytes.len() < 4 {
        return Ok(None);
    }
    let len = u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]) as usize;
    if len == 0 || len > MAX_ENGINE_FRAME_BYTES {
        return Err(HarnessError::ipc(format!(
            "invalid engine frame length {len}"
        )));
    }
    let total = 4usize
        .checked_add(len)
        .ok_or_else(|| HarnessError::ipc("frame length overflow"))?;
    if bytes.len() < total {
        return Ok(None);
    }
    let value: T = serde_json::from_slice(&bytes[4..total])
        .map_err(|err| HarnessError::ipc(format!("engine decode failed: {err}")))?;
    Ok(Some((value, total)))
}

pub async fn write_engine_frame<W: AsyncWrite + Unpin, T: Serialize>(
    writer: &mut W,
    value: &T,
) -> HarnessResult<()> {
    let frame = encode_binary_frame(value)?;
    writer
        .write_all(&frame)
        .await
        .map_err(|err| HarnessError::ipc(format!("engine write failed: {err}")))?;
    writer
        .flush()
        .await
        .map_err(|err| HarnessError::ipc(format!("engine flush failed: {err}")))
}

pub async fn read_engine_frame<R: AsyncRead + Unpin, T: for<'de> Deserialize<'de>>(
    reader: &mut R,
) -> HarnessResult<Option<T>> {
    let mut header = [0u8; 4];
    match reader.read(&mut header[..1]).await {
        Ok(0) => return Ok(None),
        Ok(_) => {
            reader
                .read_exact(&mut header[1..])
                .await
                .map_err(|err| HarnessError::ipc(format!("truncated engine header: {err}")))?;
        }
        Err(err) => {
            return Err(HarnessError::ipc(format!(
                "engine read header failed: {err}"
            )))
        }
    }
    let len = u32::from_le_bytes(header) as usize;
    if len == 0 || len > MAX_ENGINE_FRAME_BYTES {
        return Err(HarnessError::ipc(format!(
            "invalid engine frame length {len}"
        )));
    }
    let mut body = vec![0u8; len];
    reader
        .read_exact(&mut body)
        .await
        .map_err(|err| HarnessError::ipc(format!("engine read body failed: {err}")))?;
    let value: T = serde_json::from_slice(&body)
        .map_err(|err| HarnessError::ipc(format!("engine decode failed: {err}")))?;
    Ok(Some(value))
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

    #[test]
    fn binary_frame_round_trips_and_rejects_oversized_or_zero_frames() {
        let cmd = EngineCommand::CreateSeq {
            tokens: vec![1, 2, 3],
        };
        let bytes = encode_binary_frame(&cmd).expect("encode");
        assert!(decode_binary_frame::<EngineCommand>(&bytes[..3])
            .expect("partial")
            .is_none());
        let (decoded, used) = decode_binary_frame::<EngineCommand>(&bytes)
            .expect("decode")
            .expect("some");
        assert_eq!(decoded, cmd);
        assert_eq!(used, bytes.len());
        assert!(decode_binary_frame::<EngineCommand>(&[0, 0, 0, 0]).is_err());
        assert!(decode_binary_frame::<EngineCommand>(&u32::MAX.to_le_bytes()).is_err());
    }

    #[test]
    fn constant_time_token_check_matches_exact_bytes() {
        assert!(constant_time_eq(b"secret-token", b"secret-token"));
        assert!(!constant_time_eq(b"secret-token", b"secret-tokeN"));
        assert!(!constant_time_eq(b"short", b"longer"));
    }

    #[test]
    fn native_engine_flag_is_opt_in() {
        assert!(native_engine_flag(Some("1")));
        assert!(native_engine_flag(Some(" ON ")));
        assert!(native_engine_flag(Some("true")));
        assert!(!native_engine_flag(Some("0")));
        assert!(!native_engine_flag(Some("")));
        assert!(!native_engine_flag(None));
    }

    #[test]
    fn generate_carries_json_schema_constraint_and_old_tokenize_frames_still_decode() {
        let cmd = EngineCommand::Generate {
            seq_id: 7,
            sampling: SamplingParams::default(),
            max_tokens: 64,
            stop: vec!["</s>".into()],
            constraint: Some(EngineConstraint::JsonSchema {
                schema: serde_json::json!({"type": "object"}),
            }),
        };
        let wire = serde_json::to_value(&cmd).expect("json");
        assert_eq!(wire["cmd"], "generate");
        assert_eq!(wire["constraint"]["kind"], "json_schema");
        assert_eq!(wire["constraint"]["schema"]["type"], "object");
        let back: EngineCommand = serde_json::from_value(wire).expect("decode");
        assert_eq!(back, cmd);
        let legacy: EngineCommand =
            serde_json::from_str(r#"{"cmd":"tokenize","text":"hi","add_special":true}"#)
                .expect("legacy tokenize");
        assert_eq!(
            legacy,
            EngineCommand::Tokenize {
                text: "hi".into(),
                add_special: true,
                parse_special: false,
            }
        );
    }
}

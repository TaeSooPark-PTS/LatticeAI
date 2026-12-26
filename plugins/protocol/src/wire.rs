//! Messages between processes: the application, the plugin host and native packs.
//!
//! Each frame is a big-endian `u32` length and a JSON object. Both sides send requests and answer
//! them; `id` counts separately in each direction.

use std::io::{ErrorKind, Read, Write};

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::host::Host;
use crate::types::{
    Blob, BlobId, CompletionRequest, EffectRequest, ErrorCode, HttpRequest, InferenceRequest,
    LogLevel, Outcome, PackError, PackResult, Power, Request, StoreOp, StreamId, StreamRequest,
};

/// Largest frame in either direction.
pub const MAX_FRAME_BYTES: usize = 8 * 1024 * 1024;

/// Names an invocation, chosen by the caller.
pub type InvocationId = u64;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Message {
    /// Work for the pack side.
    Call { id: u64, call: Call },
    /// A question back to the application.
    Ask {
        id: u64,
        invocation: InvocationId,
        call: HostCall,
    },
    /// Answer to a `Call` or an `Ask` that the other side sent.
    Answer { id: u64, answer: Answer },
    /// No answer follows.
    Notice {
        invocation: InvocationId,
        notice: Notice,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Answer {
    Ok(Value),
    Err(PackError),
}

impl From<PackResult<Value>> for Answer {
    fn from(result: PackResult<Value>) -> Self {
        match result {
            Ok(value) => Self::Ok(value),
            Err(error) => Self::Err(error),
        }
    }
}

impl From<Answer> for PackResult<Value> {
    fn from(answer: Answer) -> Self {
        match answer {
            Answer::Ok(value) => Ok(value),
            Answer::Err(error) => Err(error),
        }
    }
}

/// Requests to a native pack. The plugin host adds its own requests around these.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "method", rename_all = "snake_case")]
pub enum Call {
    /// Always first. Answered with [`Hello`].
    Initialize {
        major: u32,
        minor: u32,
        /// Work folder where output files go.
        work_dir: String,
    },
    /// Answered with an [`Outcome`].
    Invoke {
        invocation: InvocationId,
        request: Box<Request>,
    },
    /// Finishes running work, answers, and exits.
    Shutdown,
}

/// Answer to `initialize`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Hello {
    pub id: String,
    pub version: String,
    pub major: u32,
    pub minor: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "notice", rename_all = "snake_case")]
pub enum Notice {
    /// To the pack: the result is no longer wanted.
    Cancel,
    Progress {
        permille: u32,
        message: String,
    },
    Log {
        level: LogLevel,
        message: String,
    },
}

/// One call of [`Host`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "method", rename_all = "snake_case")]
pub enum HostCall {
    BlobRead {
        blob: BlobId,
        offset: u64,
        length: u32,
    },
    GraphSearch {
        query: String,
        kinds: Vec<String>,
        limit: u32,
    },
    GraphNode {
        id: String,
    },
    GraphNeighbors {
        id: String,
        relations: Vec<String>,
        limit: u32,
    },
    DocumentOpen {
        document_id: String,
        stage: String,
    },
    HttpFetch {
        request: HttpRequest,
    },
    StoreGet {
        key: String,
    },
    StoreScan {
        prefix: String,
        after: Option<String>,
        limit: u32,
    },
    StoreApply {
        operations: Vec<StoreOp>,
    },
    ModelComplete {
        request: CompletionRequest,
    },
    Authorize {
        effect: EffectRequest,
    },
    Infer {
        request: InferenceRequest,
    },
    StreamOpen {
        request: StreamRequest,
    },
    StreamRead {
        stream: StreamId,
        length: u32,
        timeout_ms: u32,
    },
    StreamWrite {
        stream: StreamId,
        bytes: crate::types::Bytes,
    },
    StreamClose {
        stream: StreamId,
    },
    Power,
    Emit {
        topic: String,
        payload: Value,
    },
}

/// Performs a [`HostCall`] on a host and packs the answer.
pub fn dispatch(host: &dyn Host, call: HostCall) -> PackResult<Value> {
    use crate::types::Bytes;
    match call {
        HostCall::BlobRead {
            blob,
            offset,
            length,
        } => reply(&host.blob_read(blob, offset, length).map(Bytes)?),
        HostCall::GraphSearch {
            query,
            kinds,
            limit,
        } => reply(&host.graph_search(&query, &kinds, limit)?),
        HostCall::GraphNode { id } => reply(&host.graph_node(&id)?),
        HostCall::GraphNeighbors {
            id,
            relations,
            limit,
        } => reply(&host.graph_neighbors(&id, &relations, limit)?),
        HostCall::DocumentOpen { document_id, stage } => {
            reply(&host.document_open(&document_id, &stage)?)
        }
        HostCall::HttpFetch { request } => reply(&host.http_fetch(&request)?),
        HostCall::StoreGet { key } => reply(&host.store_get(&key)?),
        HostCall::StoreScan {
            prefix,
            after,
            limit,
        } => reply(&host.store_scan(&prefix, after.as_deref(), limit)?),
        HostCall::StoreApply { operations } => reply(&host.store_apply(&operations)?),
        HostCall::ModelComplete { request } => reply(&host.model_complete(&request)?),
        HostCall::Authorize { effect } => reply(&host.authorize(&effect)?),
        HostCall::Infer { request } => reply(&host.infer(&request)?),
        HostCall::StreamOpen { request } => reply(&host.stream_open(&request)?),
        HostCall::StreamRead {
            stream,
            length,
            timeout_ms,
        } => reply(&host.stream_read(stream, length, timeout_ms).map(Bytes)?),
        HostCall::StreamWrite { stream, bytes } => reply(&host.stream_write(stream, &bytes.0)?),
        HostCall::StreamClose { stream } => reply(&host.stream_close(stream)?),
        HostCall::Power => reply(&host.power()?),
        HostCall::Emit { topic, payload } => reply(&host.emit(&topic, &payload)?),
    }
}

fn reply<T: Serialize>(value: &T) -> PackResult<Value> {
    serde_json::to_value(value).map_err(|error| PackError::internal(error.to_string()))
}

/// The other end of a connection, as a running action needs it.
pub trait Link {
    /// Sends the call and waits for its answer.
    fn ask(&self, call: HostCall) -> PackResult<Value>;
    fn notify(&self, notice: Notice);
    fn cancelled(&self) -> bool;
}

/// [`Host`] on top of a [`Link`]: every call becomes a message.
#[derive(Debug)]
pub struct RemoteHost<L>(pub L);

impl<L: Link> RemoteHost<L> {
    fn ask<T: DeserializeOwned>(&self, call: HostCall) -> PackResult<T> {
        serde_json::from_value(self.0.ask(call)?)
            .map_err(|error| PackError::internal(format!("unreadable answer: {error}")))
    }
}

impl<L: Link> Host for RemoteHost<L> {
    fn blob_read(&self, blob: BlobId, offset: u64, length: u32) -> PackResult<Vec<u8>> {
        self.ask::<crate::types::Bytes>(HostCall::BlobRead {
            blob,
            offset,
            length,
        })
        .map(|bytes| bytes.0)
    }

    fn graph_search(
        &self,
        query: &str,
        kinds: &[String],
        limit: u32,
    ) -> PackResult<Vec<crate::types::GraphNode>> {
        self.ask(HostCall::GraphSearch {
            query: query.into(),
            kinds: kinds.to_vec(),
            limit,
        })
    }

    fn graph_node(&self, id: &str) -> PackResult<crate::types::GraphNode> {
        self.ask(HostCall::GraphNode { id: id.into() })
    }

    fn graph_neighbors(
        &self,
        id: &str,
        relations: &[String],
        limit: u32,
    ) -> PackResult<crate::types::Subgraph> {
        self.ask(HostCall::GraphNeighbors {
            id: id.into(),
            relations: relations.to_vec(),
            limit,
        })
    }

    fn document_open(&self, document_id: &str, stage: &str) -> PackResult<Blob> {
        self.ask(HostCall::DocumentOpen {
            document_id: document_id.into(),
            stage: stage.into(),
        })
    }

    fn http_fetch(&self, request: &HttpRequest) -> PackResult<crate::types::HttpResponse> {
        self.ask(HostCall::HttpFetch {
            request: request.clone(),
        })
    }

    fn store_get(&self, key: &str) -> PackResult<Option<crate::types::StoreEntry>> {
        self.ask(HostCall::StoreGet { key: key.into() })
    }

    fn store_scan(
        &self,
        prefix: &str,
        after: Option<&str>,
        limit: u32,
    ) -> PackResult<Vec<crate::types::StoreEntry>> {
        self.ask(HostCall::StoreScan {
            prefix: prefix.into(),
            after: after.map(Into::into),
            limit,
        })
    }

    fn store_apply(&self, operations: &[StoreOp]) -> PackResult<u64> {
        self.ask(HostCall::StoreApply {
            operations: operations.to_vec(),
        })
    }

    fn model_complete(&self, request: &CompletionRequest) -> PackResult<crate::types::Completion> {
        self.ask(HostCall::ModelComplete {
            request: request.clone(),
        })
    }

    fn cancelled(&self) -> bool {
        self.0.cancelled()
    }

    fn progress(&self, permille: u32, message: &str) {
        self.0.notify(Notice::Progress {
            permille: permille.min(1_000),
            message: message.into(),
        });
    }

    fn log(&self, level: LogLevel, message: &str) {
        self.0.notify(Notice::Log {
            level,
            message: message.into(),
        });
    }

    fn authorize(&self, effect: &EffectRequest) -> PackResult<crate::types::Grant> {
        self.ask(HostCall::Authorize {
            effect: effect.clone(),
        })
    }

    fn infer(&self, request: &InferenceRequest) -> PackResult<Vec<crate::types::Tensor>> {
        self.ask(HostCall::Infer {
            request: request.clone(),
        })
    }

    fn stream_open(&self, request: &StreamRequest) -> PackResult<StreamId> {
        self.ask(HostCall::StreamOpen {
            request: request.clone(),
        })
    }

    fn stream_read(&self, stream: StreamId, length: u32, timeout_ms: u32) -> PackResult<Vec<u8>> {
        self.ask::<crate::types::Bytes>(HostCall::StreamRead {
            stream,
            length,
            timeout_ms,
        })
        .map(|bytes| bytes.0)
    }

    fn stream_write(&self, stream: StreamId, bytes: &[u8]) -> PackResult<()> {
        self.ask(HostCall::StreamWrite {
            stream,
            bytes: crate::types::Bytes(bytes.to_vec()),
        })
    }

    fn stream_close(&self, stream: StreamId) -> PackResult<()> {
        self.ask(HostCall::StreamClose { stream })
    }

    fn power(&self) -> PackResult<Power> {
        self.ask(HostCall::Power)
    }

    fn emit(&self, topic: &str, payload: &Value) -> PackResult<()> {
        self.ask(HostCall::Emit {
            topic: topic.into(),
            payload: payload.clone(),
        })
    }
}

/// Writes one frame.
pub fn write_frame<T: Serialize>(writer: &mut impl Write, value: &T) -> std::io::Result<()> {
    let body = serde_json::to_vec(value)?;
    let length = u32::try_from(body.len())
        .ok()
        .filter(|length| *length as usize <= MAX_FRAME_BYTES)
        .ok_or_else(|| {
            std::io::Error::new(
                ErrorKind::InvalidData,
                format!("frame of {} bytes is over the limit", body.len()),
            )
        })?;
    writer.write_all(&length.to_be_bytes())?;
    writer.write_all(&body)?;
    writer.flush()
}

/// Reads one frame. Answers `None` when the other side closed the connection between frames.
pub fn read_frame<T: DeserializeOwned>(reader: &mut impl Read) -> std::io::Result<Option<T>> {
    let mut header = [0_u8; 4];
    let mut filled = 0;
    while filled < header.len() {
        match reader.read(&mut header[filled..]) {
            Ok(0) if filled == 0 => return Ok(None),
            Ok(0) => return Err(ErrorKind::UnexpectedEof.into()),
            Ok(count) => filled += count,
            Err(error) if error.kind() == ErrorKind::Interrupted => {}
            Err(error) => return Err(error),
        }
    }
    let length = u32::from_be_bytes(header) as usize;
    if length > MAX_FRAME_BYTES {
        return Err(std::io::Error::new(
            ErrorKind::InvalidData,
            format!("frame of {length} bytes is over the limit"),
        ));
    }
    let mut body = Vec::new();
    reader.take(length as u64).read_to_end(&mut body)?;
    if body.len() < length {
        return Err(ErrorKind::UnexpectedEof.into());
    }
    serde_json::from_slice(&body).map(Some).map_err(Into::into)
}

/// Checks an outcome against the manifest: output schema, declared effects and total size.
///
/// `file_size` answers the size of an output file that lies in the work folder.
pub fn check_outcome(
    manifest: &crate::manifest::Manifest,
    action: &crate::manifest::Action,
    outcome: &Outcome,
    file_size: impl Fn(&str) -> PackResult<u64>,
) -> PackResult<()> {
    crate::schema::validate(&action.output, &outcome.output).map_err(|error| {
        PackError::internal(format!(
            "the pack broke its output schema: {}",
            error.message
        ))
        .at(format!("/output{}", error.path))
    })?;
    for effect in &outcome.effects {
        if !action.effects.contains(&effect.kind) {
            return Err(PackError::denied(format!(
                "`{}` is not an effect of `{}`",
                effect.kind, action.name
            )));
        }
    }
    let mut total = 0_u64;
    for file in &outcome.files {
        if !is_plain_file_name(&file.name) {
            return Err(PackError::internal(format!(
                "`{}` is not a plain file name",
                file.name.escape_debug()
            )));
        }
        total = total.saturating_add(match &file.content {
            crate::types::Content::Inline(bytes) => bytes.0.len() as u64,
            crate::types::Content::File(path) => file_size(path)?,
        });
    }
    let most = u64::from(manifest.limits.output_mib) * 1024 * 1024;
    if total > most {
        return Err(PackError::new(
            ErrorCode::LimitExceeded,
            format!("the output has {total} bytes; the limit is {most}"),
        ));
    }
    Ok(())
}

/// True for a name that cannot leave its folder on any system.
pub fn is_plain_file_name(name: &str) -> bool {
    let stem = name.split('.').next().unwrap_or_default();
    let reserved = ["con", "prn", "aux", "nul"]
        .iter()
        .any(|device| stem.eq_ignore_ascii_case(device))
        || (stem.len() == 4
            && ["com", "lpt"].iter().any(|port| {
                stem.get(..3)
                    .is_some_and(|start| start.eq_ignore_ascii_case(port))
            })
            && stem.ends_with(|c: char| c.is_ascii_digit()));
    !name.is_empty()
        && name.len() <= 200
        && !reserved
        && !name.starts_with('.')
        && !name.ends_with(['.', ' '])
        && !name
            .chars()
            .any(|c| c.is_control() || r#"/\:*?"<>|"#.contains(c))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn frames_survive_a_round_trip_and_reject_damage() -> std::io::Result<()> {
        let message = Message::Ask {
            id: 7,
            invocation: 3,
            call: HostCall::StoreScan {
                prefix: "a/".into(),
                after: None,
                limit: 10,
            },
        };
        let mut bytes = Vec::new();
        write_frame(&mut bytes, &message)?;
        write_frame(&mut bytes, &message)?;
        let mut reader = bytes.as_slice();
        assert_eq!(read_frame::<Message>(&mut reader)?, Some(message.clone()));
        assert_eq!(read_frame::<Message>(&mut reader)?, Some(message));
        assert_eq!(read_frame::<Message>(&mut reader)?, None);
        assert!(read_frame::<Message>(&mut &bytes[..2]).is_err());
        assert!(read_frame::<Message>(&mut &bytes[..20]).is_err());
        let huge = [0xff_u8, 0xff, 0xff, 0xff, b'{'];
        assert!(read_frame::<Message>(&mut huge.as_slice()).is_err());
        Ok(())
    }

    #[test]
    fn message_names_are_stable() -> Result<(), serde_json::Error> {
        assert_eq!(
            serde_json::to_value(Message::Answer {
                id: 1,
                answer: Answer::Err(PackError::denied("no").at("/a")),
            })?,
            json!({"type": "answer", "id": 1, "answer": {"err": {"code": "denied", "message": "no", "field": "/a"}}})
        );
        assert_eq!(
            serde_json::to_value(Message::Notice {
                invocation: 2,
                notice: Notice::Progress {
                    permille: 5,
                    message: "m".into()
                },
            })?,
            json!({"type": "notice", "invocation": 2, "notice": {"notice": "progress", "permille": 5, "message": "m"}})
        );
        Ok(())
    }

    #[test]
    fn output_names_stay_in_their_folder() {
        for name in ["a.txt", "보고서 1.pdf", "console.log", "com10.txt"] {
            assert!(is_plain_file_name(name), "{name}");
        }
        for name in [
            "", ".", "..", "../a", "a/b", "a\\b", "C:x", "a\0", "nul", "COM1.txt", ".ssh", "a.",
            "a ",
        ] {
            assert!(!is_plain_file_name(name), "{name:?}");
        }
    }
}

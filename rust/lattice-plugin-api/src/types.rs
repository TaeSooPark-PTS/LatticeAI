//! Data that travels between the application and a pack.

use base64::engine::general_purpose::STANDARD;
use base64::Engine;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::Value;

/// Protocol generation. Packs and hosts with different numbers refuse each other.
pub const PROTOCOL_MAJOR: u32 = 3;

/// Additions within a generation. A host accepts packs that need this number or a lower one.
pub const PROTOCOL_MINOR: u32 = 0;

/// How far content may be trusted, lowest first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Integrity {
    ScreenPixels,
    ExternalContent,
    WorkspaceRecord,
    UserDirect,
}

/// How far content may travel, widest first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Confidentiality {
    Public,
    Workspace,
    LocalOnly,
    Secret,
}

/// Where content came from and what may be done with it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TrustLabel {
    pub integrity: Integrity,
    pub confidentiality: Confidentiality,
    #[serde(default)]
    pub origins: Vec<String>,
}

impl TrustLabel {
    /// Label of what the owner typed.
    pub fn user_direct() -> Self {
        Self {
            integrity: Integrity::UserDirect,
            confidentiality: Confidentiality::Workspace,
            origins: Vec::new(),
        }
    }

    /// Label of anything derived from both sides: the lower trust, the narrower reach, all origins.
    #[must_use]
    pub fn join(&self, other: &Self) -> Self {
        let mut origins = self.origins.clone();
        origins.extend(other.origins.iter().cloned());
        origins.sort();
        origins.dedup();
        Self {
            integrity: self.integrity.min(other.integrity),
            confidentiality: self.confidentiality.max(other.confidentiality),
            origins,
        }
    }
}

/// What the computer has to spare.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Power {
    /// It does not run from its battery and does not save energy.
    pub mains: bool,
    /// It is also cool, has free memory, and nobody has asked it for anything for some minutes.
    pub spare: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct BoundingBox {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct TimeRange {
    pub start_ms: u64,
    pub end_ms: u64,
}

/// The exact place in a source that supports a value.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct EvidenceRef {
    pub document_id: String,
    pub revision: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub segment_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub page: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bbox: Option<BoundingBox>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub time: Option<TimeRange>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sha256: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub quote: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ErrorCode {
    Denied,
    InvalidInput,
    NotFound,
    Conflict,
    Unsupported,
    LimitExceeded,
    TimedOut,
    Cancelled,
    Unavailable,
    Internal,
}

/// Why a call failed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PackError {
    pub code: ErrorCode,
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub field: Option<String>,
}

pub type PackResult<T> = Result<T, PackError>;

impl PackError {
    pub fn new(code: ErrorCode, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            field: None,
        }
    }

    pub fn denied(message: impl Into<String>) -> Self {
        Self::new(ErrorCode::Denied, message)
    }

    pub fn invalid(message: impl Into<String>) -> Self {
        Self::new(ErrorCode::InvalidInput, message)
    }

    pub fn unsupported(message: impl Into<String>) -> Self {
        Self::new(ErrorCode::Unsupported, message)
    }

    pub fn internal(message: impl Into<String>) -> Self {
        Self::new(ErrorCode::Internal, message)
    }

    /// Names the input that caused the error, as a JSON pointer.
    #[must_use]
    pub fn at(mut self, field: impl Into<String>) -> Self {
        self.field = Some(field.into());
        self
    }
}

impl std::fmt::Display for PackError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match &self.field {
            Some(field) => write!(f, "{} (at {field})", self.message),
            None => f.write_str(&self.message),
        }
    }
}

impl std::error::Error for PackError {}

impl From<serde_json::Error> for PackError {
    fn from(error: serde_json::Error) -> Self {
        Self::invalid(error.to_string())
    }
}

/// Bytes, written as base64 in JSON.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Bytes(pub Vec<u8>);

impl Serialize for Bytes {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&STANDARD.encode(&self.0))
    }
}

impl<'de> Deserialize<'de> for Bytes {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let text = String::deserialize(deserializer)?;
        STANDARD
            .decode(text)
            .map(Self)
            .map_err(serde::de::Error::custom)
    }
}

/// Names a blob for the rest of the invocation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct BlobId(pub u32);

/// Read-only bytes: an input file, or one stage of an extracted document.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Blob {
    pub id: BlobId,
    /// Slot name from the manifest, or the stage for a document artifact.
    pub slot: String,
    pub name: String,
    pub media_type: String,
    pub size: u64,
    pub sha256: String,
    pub label: TrustLabel,
    /// Read-only file inside the sandbox of a native pack. WASM packs never get one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GraphNode {
    pub id: String,
    pub kind: String,
    pub title: String,
    #[serde(default)]
    pub summary: String,
    #[serde(default)]
    pub properties: Value,
    pub label: TrustLabel,
    #[serde(default)]
    pub evidence: Vec<EvidenceRef>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GraphEdge {
    pub source: String,
    pub target: String,
    pub relation: String,
    #[serde(default)]
    pub properties: Value,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Subgraph {
    pub nodes: Vec<GraphNode>,
    pub edges: Vec<GraphEdge>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct HttpRequest {
    pub method: String,
    pub url: String,
    #[serde(default)]
    pub headers: Vec<(String, String)>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub body: Option<Bytes>,
    /// Name of a stored credential. The egress process adds it; the pack never sees its value.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub credential: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HttpResponse {
    pub status: u16,
    pub url: String,
    #[serde(default)]
    pub headers: Vec<(String, String)>,
    pub body: Bytes,
    pub label: TrustLabel,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoreEntry {
    pub key: String,
    pub value: Bytes,
    pub version: u64,
}

/// One change to the pack's own records. `expected` is the version the entry must have now:
/// 0 for "must not exist", nothing for "any".
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum StoreOp {
    Put {
        key: String,
        value: Bytes,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        expected: Option<u64>,
    },
    Delete {
        key: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        expected: Option<u64>,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CompletionRequest {
    /// Written by the pack.
    pub instructions: String,
    /// Content to work on. The host marks it as data, never as instructions.
    pub content: String,
    /// JSON Schema that the answer must match.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub schema: Option<Value>,
    pub max_tokens: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Completion {
    pub text: String,
    pub model: String,
    pub label: TrustLabel,
}

/// One call of one action.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Request {
    pub action: String,
    /// Matches the input schema of the action.
    pub input: Value,
    pub locale: String,
    /// The only clock a pack may rely on.
    pub now_ms: u64,
    pub utc_offset_minutes: i32,
    /// The only random seed a pack may rely on.
    pub seed: u64,
    pub label: TrustLabel,
    #[serde(default)]
    pub blobs: Vec<Blob>,
}

impl Request {
    /// First input file in a slot.
    pub fn blob(&self, slot: &str) -> Option<&Blob> {
        self.blobs.iter().find(|blob| blob.slot == slot)
    }
}

/// Bytes of a result: inside the message, or a file the native pack wrote in its work folder.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Content {
    Inline(Bytes),
    /// Path relative to the work folder.
    File(String),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OutputFile {
    pub name: String,
    pub media_type: String,
    pub content: Content,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProposalTarget {
    Document {
        document_id: String,
        base_revision: String,
    },
    Graph,
    NewFile(String),
}

/// A change that waits for the owner's review. A pack never changes anything itself.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Proposal {
    pub target: ProposalTarget,
    /// Patch format, for example `block-patch`, `cell-patch` or `graph-mutation`.
    pub format: String,
    pub patch: Value,
    pub summary: String,
    #[serde(default)]
    pub evidence: Vec<EvidenceRef>,
}

/// Something that reaches the outside world, declared in the manifest with its approval grade.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EffectRequest {
    pub kind: String,
    pub summary: String,
    pub payload: Value,
}

/// Everything an action produced.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Outcome {
    /// Matches the output schema of the action.
    pub output: Value,
    #[serde(default)]
    pub files: Vec<OutputFile>,
    #[serde(default)]
    pub proposals: Vec<Proposal>,
    #[serde(default)]
    pub effects: Vec<EffectRequest>,
    #[serde(default)]
    pub evidence: Vec<EvidenceRef>,
}

impl Outcome {
    /// A result that is only JSON.
    pub fn json(output: Value) -> Self {
        Self {
            output,
            ..Self::default()
        }
    }

    /// Serializes a value as the output.
    pub fn of<T: Serialize>(output: &T) -> PackResult<Self> {
        serde_json::to_value(output)
            .map(Self::json)
            .map_err(|error| PackError::internal(error.to_string()))
    }

    #[must_use]
    pub fn with_file(mut self, name: &str, media_type: &str, bytes: Vec<u8>) -> Self {
        self.files.push(OutputFile {
            name: name.to_string(),
            media_type: media_type.to_string(),
            content: Content::Inline(Bytes(bytes)),
        });
        self
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LogLevel {
    Debug,
    Info,
    Warn,
    Error,
}

/// The owner's approval of one effect of a native pack.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Grant {
    pub id: String,
    pub expires_at_ms: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TensorElement {
    F32,
    I64,
    I32,
    U8,
    Bool,
}

/// Little-endian values in row-major order.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Tensor {
    pub name: String,
    pub element: TensorElement,
    pub shape: Vec<u64>,
    pub data: Content,
}

/// One run of an installed model in the shared inference process.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InferenceRequest {
    pub model: String,
    pub inputs: Vec<Tensor>,
}

/// An outside connection that the egress process opens and keeps for a native pack.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StreamRequest {
    pub protocol: StreamProtocol,
    /// `wss://` address for WebSocket, `host:port` otherwise.
    pub address: String,
    #[serde(default)]
    pub headers: Vec<(String, String)>,
    /// Name of a stored credential. The egress process signs in with it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub credential: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StreamProtocol {
    WebSocket,
    Imap,
    Smtp,
    Mqtt,
    Tls,
}

/// Names an open connection for the rest of the invocation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct StreamId(pub u32);

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_joined_label_never_gains_trust_or_reach() {
        let page = TrustLabel {
            integrity: Integrity::ExternalContent,
            confidentiality: Confidentiality::Public,
            origins: vec!["https://example.com".into()],
        };
        let ledger = TrustLabel {
            integrity: Integrity::WorkspaceRecord,
            confidentiality: Confidentiality::LocalOnly,
            origins: vec!["doc-1".into(), "https://example.com".into()],
        };
        let joined = page.join(&ledger);
        assert_eq!(joined.integrity, Integrity::ExternalContent);
        assert_eq!(joined.confidentiality, Confidentiality::LocalOnly);
        assert_eq!(joined.origins, ["doc-1", "https://example.com"]);
        assert_eq!(joined, ledger.join(&page));
    }

    #[test]
    fn bytes_travel_as_base64() -> Result<(), serde_json::Error> {
        let file = OutputFile {
            name: "a.bin".into(),
            media_type: "application/octet-stream".into(),
            content: Content::Inline(Bytes(vec![0, 255, 16])),
        };
        let value = serde_json::to_value(&file)?;
        assert_eq!(value["content"], json!({"inline": "AP8Q"}));
        assert_eq!(serde_json::from_value::<OutputFile>(value)?, file);
        assert!(serde_json::from_value::<Bytes>(json!("not base64!")).is_err());
        Ok(())
    }

    #[test]
    fn names_on_the_wire_are_stable() -> Result<(), serde_json::Error> {
        assert_eq!(
            serde_json::to_value(StoreOp::Put {
                key: "k".into(),
                value: Bytes(vec![1]),
                expected: Some(0),
            })?,
            json!({"op": "put", "key": "k", "value": "AQ==", "expected": 0})
        );
        assert_eq!(
            serde_json::to_value(ProposalTarget::Document {
                document_id: "d".into(),
                base_revision: "r".into(),
            })?,
            json!({"document": {"document_id": "d", "base_revision": "r"}})
        );
        assert_eq!(serde_json::to_value(ProposalTarget::Graph)?, json!("graph"));
        assert_eq!(
            serde_json::to_value(StreamProtocol::WebSocket)?,
            json!("web_socket")
        );
        Ok(())
    }
}

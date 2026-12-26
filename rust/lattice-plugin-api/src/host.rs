//! What a pack may ask the application for while an action runs.

use serde_json::Value;

use crate::types::{
    Blob, BlobId, Completion, CompletionRequest, EffectRequest, Grant, GraphNode, HttpRequest,
    HttpResponse, InferenceRequest, LogLevel, PackError, PackResult, Power, StoreEntry, StoreOp,
    StreamId, StreamRequest, Subgraph, Tensor,
};

/// Largest answer to one [`Host::blob_read`].
pub const MAX_BLOB_READ: u32 = 4 * 1024 * 1024;

/// The application, as a running action sees it.
///
/// Every call answers with `denied` unless the manifest asks for it and the owner agreed. A pack
/// reaches files, the graph, the network and the model only through this trait, so the same pack
/// code runs in a WASM component, in a native worker and in a test.
pub trait Host {
    /// Reads part of a blob. Returns fewer bytes than asked near the end, and none after it.
    fn blob_read(&self, blob: BlobId, offset: u64, length: u32) -> PackResult<Vec<u8>>;

    fn graph_search(&self, query: &str, kinds: &[String], limit: u32)
        -> PackResult<Vec<GraphNode>>;

    fn graph_node(&self, id: &str) -> PackResult<GraphNode>;

    fn graph_neighbors(&self, id: &str, relations: &[String], limit: u32) -> PackResult<Subgraph>;

    /// Opens one stage of a document that the application already extracted.
    fn document_open(&self, document_id: &str, stage: &str) -> PackResult<Blob>;

    fn http_fetch(&self, request: &HttpRequest) -> PackResult<HttpResponse>;

    fn store_get(&self, key: &str) -> PackResult<Option<StoreEntry>>;

    /// Entries whose key starts with `prefix`, in key order, after the key `after`.
    fn store_scan(
        &self,
        prefix: &str,
        after: Option<&str>,
        limit: u32,
    ) -> PackResult<Vec<StoreEntry>>;

    /// Applies every operation or none, and returns the new store revision.
    fn store_apply(&self, operations: &[StoreOp]) -> PackResult<u64>;

    fn model_complete(&self, request: &CompletionRequest) -> PackResult<Completion>;

    /// True once the caller no longer wants the result. Long loops check it.
    fn cancelled(&self) -> bool;

    fn progress(&self, permille: u32, message: &str);

    fn log(&self, level: LogLevel, message: &str);

    /// Asks the owner to approve one declared effect before a native pack performs it.
    fn authorize(&self, _effect: &EffectRequest) -> PackResult<Grant> {
        Err(native_only("authorize"))
    }

    /// Runs an installed model in the shared inference process.
    fn infer(&self, _request: &InferenceRequest) -> PackResult<Vec<Tensor>> {
        Err(native_only("infer"))
    }

    /// Opens a connection in the egress process.
    fn stream_open(&self, _request: &StreamRequest) -> PackResult<StreamId> {
        Err(native_only("stream_open"))
    }

    /// Waits up to `timeout_ms` for bytes. No bytes means none arrived; a closed stream is an error.
    fn stream_read(
        &self,
        _stream: StreamId,
        _length: u32,
        _timeout_ms: u32,
    ) -> PackResult<Vec<u8>> {
        Err(native_only("stream_read"))
    }

    fn stream_write(&self, _stream: StreamId, _bytes: &[u8]) -> PackResult<()> {
        Err(native_only("stream_write"))
    }

    fn stream_close(&self, _stream: StreamId) -> PackResult<()> {
        Err(native_only("stream_close"))
    }

    /// Whether long work may use the computer now. Work that can wait asks this between its steps.
    fn power(&self) -> PackResult<Power> {
        Err(native_only("power"))
    }

    /// Sends a partial result of a running action.
    fn emit(&self, _topic: &str, _payload: &Value) -> PackResult<()> {
        Err(native_only("emit"))
    }
}

fn native_only(call: &str) -> PackError {
    PackError::unsupported(format!("`{call}` is available to native packs only"))
}

/// Reads a whole blob, or fails when it is larger than `max_bytes`.
pub fn read_all(host: &dyn Host, blob: &Blob, max_bytes: u64) -> PackResult<Vec<u8>> {
    if blob.size > max_bytes {
        return Err(PackError::new(
            crate::types::ErrorCode::LimitExceeded,
            format!(
                "`{}` has {} bytes; the limit is {max_bytes}",
                blob.name, blob.size
            ),
        ));
    }
    let mut bytes = Vec::with_capacity(usize::try_from(blob.size).unwrap_or(0));
    while (bytes.len() as u64) < blob.size {
        let part = host.blob_read(blob.id, bytes.len() as u64, MAX_BLOB_READ)?;
        if part.is_empty() {
            return Err(PackError::internal(format!(
                "`{}` ended after {} of {} bytes",
                blob.name,
                bytes.len(),
                blob.size
            )));
        }
        bytes.extend_from_slice(&part);
    }
    Ok(bytes)
}

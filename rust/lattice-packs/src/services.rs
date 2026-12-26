//! What the application gives to packs.

use lattice_plugin_api::types::{
    Completion, CompletionRequest, GraphNode, HttpRequest, HttpResponse, InferenceRequest,
    PackError, PackResult, Power, StreamId, StreamRequest, Subgraph, Tensor, TrustLabel,
};
use serde::Serialize;

use crate::runs::Finished;

/// For whom a pack runs. It sees what this person may see in this workspace.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash, Serialize)]
pub struct Caller {
    pub user: String,
    pub workspace: String,
}

/// One stage of an extracted document.
#[derive(Debug, Clone)]
pub struct Artifact {
    pub name: String,
    pub media_type: String,
    pub bytes: Vec<u8>,
    pub label: TrustLabel,
}

fn missing<T>(what: &str) -> PackResult<T> {
    Err(PackError::unsupported(format!(
        "{what} is not available on this computer"
    )))
}

/// The application behind the packs. The session has checked the manifest and the owner's consent
/// before it calls; an implementation checks what the caller may see.
///
/// Calls come from a thread that may wait.
pub trait Services: Send + Sync {
    fn graph_search(
        &self,
        _caller: &Caller,
        _query: &str,
        _kinds: &[String],
        _limit: u32,
    ) -> PackResult<Vec<GraphNode>> {
        missing("the knowledge graph")
    }

    fn graph_node(&self, _caller: &Caller, _id: &str) -> PackResult<GraphNode> {
        missing("the knowledge graph")
    }

    fn graph_neighbors(
        &self,
        _caller: &Caller,
        _id: &str,
        _relations: &[String],
        _limit: u32,
    ) -> PackResult<Subgraph> {
        missing("the knowledge graph")
    }

    fn document(&self, _caller: &Caller, _id: &str, _stage: &str) -> PackResult<Artifact> {
        missing("the document store")
    }

    /// Sends a request through the egress process. `private` tells that the run has read files,
    /// the graph or records of the owner before.
    fn http(
        &self,
        _caller: &Caller,
        _pack: &str,
        _request: &HttpRequest,
        _private: bool,
    ) -> PackResult<HttpResponse> {
        missing("the network")
    }

    fn complete(&self, _caller: &Caller, _request: &CompletionRequest) -> PackResult<Completion> {
        missing("the local model")
    }

    fn power(&self) -> PackResult<Power> {
        missing("the state of the computer")
    }

    fn infer(&self, _caller: &Caller, _request: &InferenceRequest) -> PackResult<Vec<Tensor>> {
        missing("shared inference")
    }

    fn stream_open(
        &self,
        _caller: &Caller,
        _pack: &str,
        _request: &StreamRequest,
    ) -> PackResult<StreamId> {
        missing("an outside stream")
    }

    fn stream_read(&self, _stream: StreamId, _length: u32, _wait_ms: u32) -> PackResult<Vec<u8>> {
        missing("an outside stream")
    }

    fn stream_write(&self, _stream: StreamId, _bytes: &[u8]) -> PackResult<()> {
        missing("an outside stream")
    }

    fn stream_close(&self, _stream: StreamId) -> PackResult<()> {
        missing("an outside stream")
    }

    /// Takes changes and effects that a finished run suggests, for the owner to review.
    fn propose(&self, _caller: &Caller, _pack: &str, _result: &Finished) -> PackResult<()> {
        missing("the review queue")
    }

    /// Records what the owner decided about something that leaves the application. It does not
    /// leave when this fails.
    fn decided(
        &self,
        _caller: &Caller,
        _pack: &str,
        _effect: &str,
        _approved: bool,
    ) -> PackResult<()> {
        Ok(())
    }
}

/// Services for a program that has none of them.
#[derive(Debug, Clone, Copy, Default)]
pub struct NoServices;

impl Services for NoServices {}

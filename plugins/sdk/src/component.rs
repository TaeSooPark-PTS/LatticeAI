//! Adapter between [`Pack`] and the component interface.

use std::cell::{OnceCell, RefCell};
use std::marker::PhantomData;

use serde_json::Value;

use crate::{
    Blob, BlobId, BoundingBox, Bytes, Completion, CompletionRequest, Confidentiality, Content,
    ErrorCode, EvidenceRef, GraphEdge, GraphNode, Host, HttpRequest, HttpResponse, Integrity,
    LogLevel, Outcome, Pack, PackError, PackResult, ProposalTarget, Request, StoreEntry, StoreOp,
    Subgraph, TimeRange, TrustLabel,
};

/// Generated from `plugin.wit`.
pub mod bindings {
    wit_bindgen::generate!({
        path: "../protocol/wit",
        world: "plugin",
        pub_export_macro: true,
    });
}

use bindings::exports::lattice::plugin::pack::Guest;
use bindings::lattice::plugin::host as handles;
use bindings::lattice::plugin::types as wit;

/// Exports a pack as a component.
pub struct Component<P>(PhantomData<P>);

impl<P: Pack> Guest for Component<P> {
    fn invoke(
        context: &handles::Context,
        request: wit::Request,
        inputs: Vec<handles::Blob>,
    ) -> Result<wit::Outcome, wit::Error> {
        let host = ComponentHost {
            context,
            blobs: RefCell::default(),
            graph: OnceCell::new(),
            documents: OnceCell::new(),
            http: OnceCell::new(),
            store: OnceCell::new(),
            model: OnceCell::new(),
        };
        let blobs = inputs.into_iter().map(|blob| host.keep(blob)).collect();
        let run = || {
            let request = Request {
                action: request.action,
                input: parse(&request.input)?,
                locale: request.locale,
                now_ms: request.now_ms,
                utc_offset_minutes: request.utc_offset_minutes,
                seed: request.seed,
                label: request.label.into(),
                blobs,
            };
            P::default().invoke(&host, &request)?.try_into()
        };
        run().map_err(|error: PackError| error.into())
    }
}

struct ComponentHost<'a> {
    context: &'a handles::Context,
    blobs: RefCell<Vec<handles::Blob>>,
    graph: OnceCell<PackResult<handles::Graph>>,
    documents: OnceCell<PackResult<handles::Documents>>,
    http: OnceCell<PackResult<handles::Http>>,
    store: OnceCell<PackResult<handles::Store>>,
    model: OnceCell<PackResult<handles::Model>>,
}

fn handle<'a, T>(
    cell: &'a OnceCell<PackResult<T>>,
    open: impl FnOnce() -> Result<T, wit::Error>,
) -> PackResult<&'a T> {
    cell.get_or_init(|| open().map_err(Into::into))
        .as_ref()
        .map_err(Clone::clone)
}

impl ComponentHost<'_> {
    fn keep(&self, blob: handles::Blob) -> Blob {
        let info = blob.info();
        let mut blobs = self.blobs.borrow_mut();
        let id = BlobId(blobs.len() as u32);
        blobs.push(blob);
        Blob {
            id,
            slot: info.slot,
            name: info.name,
            media_type: info.media_type,
            size: info.size,
            sha256: info.sha256,
            label: info.label.into(),
            path: None,
        }
    }

    fn graph(&self) -> PackResult<&handles::Graph> {
        handle(&self.graph, || self.context.graph())
    }

    fn store(&self) -> PackResult<&handles::Store> {
        handle(&self.store, || self.context.store())
    }
}

impl Host for ComponentHost<'_> {
    fn blob_read(&self, blob: BlobId, offset: u64, length: u32) -> PackResult<Vec<u8>> {
        let blobs = self.blobs.borrow();
        let blob = blobs
            .get(blob.0 as usize)
            .ok_or_else(|| PackError::invalid("unknown blob"))?;
        Ok(blob.read(offset, length)?)
    }

    fn graph_search(
        &self,
        query: &str,
        kinds: &[String],
        limit: u32,
    ) -> PackResult<Vec<GraphNode>> {
        self.graph()?
            .search(query, kinds, limit)?
            .into_iter()
            .map(TryInto::try_into)
            .collect()
    }

    fn graph_node(&self, id: &str) -> PackResult<GraphNode> {
        self.graph()?.node(id)?.try_into()
    }

    fn graph_neighbors(&self, id: &str, relations: &[String], limit: u32) -> PackResult<Subgraph> {
        let found = self.graph()?.neighbors(id, relations, limit)?;
        Ok(Subgraph {
            nodes: found
                .nodes
                .into_iter()
                .map(TryInto::try_into)
                .collect::<PackResult<_>>()?,
            edges: found
                .edges
                .into_iter()
                .map(|edge| {
                    Ok(GraphEdge {
                        source: edge.source,
                        target: edge.target,
                        relation: edge.relation,
                        properties: parse(&edge.properties)?,
                    })
                })
                .collect::<PackResult<_>>()?,
        })
    }

    fn document_open(&self, document_id: &str, stage: &str) -> PackResult<Blob> {
        let documents = handle(&self.documents, || self.context.documents())?;
        Ok(self.keep(documents.open(document_id, stage)?))
    }

    fn http_fetch(&self, request: &HttpRequest) -> PackResult<HttpResponse> {
        let http = handle(&self.http, || self.context.http())?;
        let response = http.fetch(&wit::HttpRequest {
            method: request.method.clone(),
            url: request.url.clone(),
            headers: request.headers.clone(),
            body: request.body.as_ref().map(|body| body.0.clone()),
            credential: request.credential.clone(),
        })?;
        Ok(HttpResponse {
            status: response.status,
            url: response.url,
            headers: response.headers,
            body: Bytes(response.body),
            label: response.label.into(),
        })
    }

    fn store_get(&self, key: &str) -> PackResult<Option<StoreEntry>> {
        Ok(self.store()?.get(key)?.map(Into::into))
    }

    fn store_scan(
        &self,
        prefix: &str,
        after: Option<&str>,
        limit: u32,
    ) -> PackResult<Vec<StoreEntry>> {
        let entries = self.store()?.scan(prefix, after, limit)?;
        Ok(entries.into_iter().map(Into::into).collect())
    }

    fn store_apply(&self, operations: &[StoreOp]) -> PackResult<u64> {
        let operations: Vec<wit::StoreOp> = operations
            .iter()
            .map(|operation| match operation {
                StoreOp::Put {
                    key,
                    value,
                    expected,
                } => wit::StoreOp::Put(wit::StorePut {
                    key: key.clone(),
                    value: value.0.clone(),
                    expected: *expected,
                }),
                StoreOp::Delete { key, expected } => wit::StoreOp::Delete(wit::StoreDelete {
                    key: key.clone(),
                    expected: *expected,
                }),
            })
            .collect();
        Ok(self.store()?.apply(&operations)?)
    }

    fn model_complete(&self, request: &CompletionRequest) -> PackResult<Completion> {
        let model = handle(&self.model, || self.context.model())?;
        let completion = model.complete(&wit::CompletionRequest {
            instructions: request.instructions.clone(),
            content: request.content.clone(),
            schema: request.schema.as_ref().map(Value::to_string),
            max_tokens: request.max_tokens,
        })?;
        Ok(Completion {
            text: completion.text,
            model: completion.model,
            label: completion.label.into(),
        })
    }

    fn cancelled(&self) -> bool {
        self.context.cancelled()
    }

    fn progress(&self, permille: u32, message: &str) {
        self.context.progress(permille, message);
    }

    fn log(&self, level: LogLevel, message: &str) {
        let level = match level {
            LogLevel::Debug => wit::LogLevel::Debug,
            LogLevel::Info => wit::LogLevel::Info,
            LogLevel::Warn => wit::LogLevel::Warn,
            LogLevel::Error => wit::LogLevel::Error,
        };
        self.context.log(level, message);
    }
}

fn parse(text: &str) -> PackResult<Value> {
    serde_json::from_str(text).map_err(|error| PackError::internal(error.to_string()))
}

impl From<wit::Error> for PackError {
    fn from(error: wit::Error) -> Self {
        Self {
            code: match error.code {
                wit::ErrorCode::Denied => ErrorCode::Denied,
                wit::ErrorCode::InvalidInput => ErrorCode::InvalidInput,
                wit::ErrorCode::NotFound => ErrorCode::NotFound,
                wit::ErrorCode::Conflict => ErrorCode::Conflict,
                wit::ErrorCode::Unsupported => ErrorCode::Unsupported,
                wit::ErrorCode::LimitExceeded => ErrorCode::LimitExceeded,
                wit::ErrorCode::TimedOut => ErrorCode::TimedOut,
                wit::ErrorCode::Cancelled => ErrorCode::Cancelled,
                wit::ErrorCode::Unavailable => ErrorCode::Unavailable,
                wit::ErrorCode::Internal => ErrorCode::Internal,
            },
            message: error.message,
            field: error.field,
        }
    }
}

impl From<PackError> for wit::Error {
    fn from(error: PackError) -> Self {
        Self {
            code: match error.code {
                ErrorCode::Denied => wit::ErrorCode::Denied,
                ErrorCode::InvalidInput => wit::ErrorCode::InvalidInput,
                ErrorCode::NotFound => wit::ErrorCode::NotFound,
                ErrorCode::Conflict => wit::ErrorCode::Conflict,
                ErrorCode::Unsupported => wit::ErrorCode::Unsupported,
                ErrorCode::LimitExceeded => wit::ErrorCode::LimitExceeded,
                ErrorCode::TimedOut => wit::ErrorCode::TimedOut,
                ErrorCode::Cancelled => wit::ErrorCode::Cancelled,
                ErrorCode::Unavailable => wit::ErrorCode::Unavailable,
                ErrorCode::Internal => wit::ErrorCode::Internal,
            },
            message: error.message,
            field: error.field,
        }
    }
}

impl From<wit::TrustLabel> for TrustLabel {
    fn from(label: wit::TrustLabel) -> Self {
        Self {
            integrity: match label.integrity {
                wit::Integrity::ScreenPixels => Integrity::ScreenPixels,
                wit::Integrity::ExternalContent => Integrity::ExternalContent,
                wit::Integrity::WorkspaceRecord => Integrity::WorkspaceRecord,
                wit::Integrity::UserDirect => Integrity::UserDirect,
            },
            confidentiality: match label.confidentiality {
                wit::Confidentiality::Public => Confidentiality::Public,
                wit::Confidentiality::Workspace => Confidentiality::Workspace,
                wit::Confidentiality::LocalOnly => Confidentiality::LocalOnly,
                wit::Confidentiality::Secret => Confidentiality::Secret,
            },
            origins: label.origins,
        }
    }
}

impl From<wit::StoreEntry> for StoreEntry {
    fn from(entry: wit::StoreEntry) -> Self {
        Self {
            key: entry.key,
            value: Bytes(entry.value),
            version: entry.version,
        }
    }
}

impl TryFrom<wit::GraphNode> for GraphNode {
    type Error = PackError;

    fn try_from(node: wit::GraphNode) -> PackResult<Self> {
        Ok(Self {
            id: node.id,
            kind: node.kind,
            title: node.title,
            summary: node.summary,
            properties: parse(&node.properties)?,
            label: node.label.into(),
            evidence: node.evidence.into_iter().map(Into::into).collect(),
        })
    }
}

impl From<wit::EvidenceRef> for EvidenceRef {
    fn from(evidence: wit::EvidenceRef) -> Self {
        Self {
            document_id: evidence.document_id,
            revision: evidence.revision,
            segment_id: evidence.segment_id,
            page: evidence.page,
            bbox: evidence.bbox.map(|bbox| BoundingBox {
                x: bbox.x,
                y: bbox.y,
                width: bbox.width,
                height: bbox.height,
            }),
            time: evidence.time.map(|time| TimeRange {
                start_ms: time.start_ms,
                end_ms: time.end_ms,
            }),
            sha256: evidence.sha256,
            quote: evidence.quote,
        }
    }
}

impl From<EvidenceRef> for wit::EvidenceRef {
    fn from(evidence: EvidenceRef) -> Self {
        Self {
            document_id: evidence.document_id,
            revision: evidence.revision,
            segment_id: evidence.segment_id,
            page: evidence.page,
            bbox: evidence.bbox.map(|bbox| wit::BoundingBox {
                x: bbox.x,
                y: bbox.y,
                width: bbox.width,
                height: bbox.height,
            }),
            time: evidence.time.map(|time| wit::TimeRange {
                start_ms: time.start_ms,
                end_ms: time.end_ms,
            }),
            sha256: evidence.sha256,
            quote: evidence.quote,
        }
    }
}

impl TryFrom<Outcome> for wit::Outcome {
    type Error = PackError;

    fn try_from(outcome: Outcome) -> PackResult<Self> {
        Ok(Self {
            output: outcome.output.to_string(),
            files: outcome
                .files
                .into_iter()
                .map(|file| match file.content {
                    Content::Inline(bytes) => Ok(wit::OutputFile {
                        name: file.name,
                        media_type: file.media_type,
                        content: bytes.0,
                    }),
                    Content::File(_) => Err(PackError::unsupported(
                        "a WASM pack returns file contents, not paths",
                    )),
                })
                .collect::<PackResult<_>>()?,
            proposals: outcome
                .proposals
                .into_iter()
                .map(|proposal| wit::Proposal {
                    target: match proposal.target {
                        ProposalTarget::Document {
                            document_id,
                            base_revision,
                        } => wit::ProposalTarget::Document(wit::DocumentTarget {
                            document_id,
                            base_revision,
                        }),
                        ProposalTarget::Graph => wit::ProposalTarget::Graph,
                        ProposalTarget::NewFile(name) => wit::ProposalTarget::NewFile(name),
                    },
                    format: proposal.format,
                    patch: proposal.patch.to_string(),
                    summary: proposal.summary,
                    evidence: proposal.evidence.into_iter().map(Into::into).collect(),
                })
                .collect(),
            effects: outcome
                .effects
                .into_iter()
                .map(|effect| wit::EffectRequest {
                    kind: effect.kind,
                    summary: effect.summary,
                    payload: effect.payload.to_string(),
                })
                .collect(),
            evidence: outcome.evidence.into_iter().map(Into::into).collect(),
        })
    }
}

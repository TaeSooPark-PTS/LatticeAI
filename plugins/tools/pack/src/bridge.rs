//! Runs one invocation of a component against a [`Host`].
//!
//! The component gets handles, never names of things it may touch: a handle exists only when the
//! manifest declares the capability and the host agreed, and all of them die with the invocation.

use std::sync::Arc;
use std::time::{Duration, Instant};

use protocol::host::{Host, MAX_BLOB_READ};
use protocol::manifest::{Capabilities, Limits};
use protocol::types::{
    Blob, BoundingBox, Bytes, CompletionRequest, Confidentiality, Content, EffectRequest,
    ErrorCode, EvidenceRef, GraphNode, HttpRequest, Integrity, LogLevel, Outcome, OutputFile,
    PackError, PackResult, Proposal, ProposalTarget, Request, StoreEntry, StoreOp, TimeRange,
    TrustLabel,
};
use serde_json::Value;
use wasmtime::component::types::ComponentItem;
use wasmtime::component::{Component, HasSelf, Linker, Resource, ResourceTable};
use wasmtime::{Config, Engine, ResourceLimiter, Store, UpdateDeadline};

use crate::bindings::lattice::plugin::{host as handles, types as wit};
use crate::bindings::{Plugin, PluginPre};

/// How often [`Engine::increment_epoch`] must be called while an invocation runs.
pub const EPOCH_TICK: Duration = Duration::from_millis(10);

/// Time that a cancelled pack gets to stop by itself.
const CANCEL_GRACE: Duration = Duration::from_millis(100);

/// Most handles that one invocation may hold.
const MAX_HANDLES: usize = 1_024;

/// Most core instances, tables and memories that one component may consist of.
pub const MAX_CORE_INSTANCES: usize = 8;
pub const MAX_CORE_TABLES: usize = 4;
pub const MAX_CORE_MEMORIES: usize = 1;
pub const MAX_TABLE_ELEMENTS: usize = 20_000;

/// Longest log or progress message that is passed on.
const MAX_MESSAGE_CHARS: usize = 2_000;

/// What the application offers to a running component.
pub type SharedHost = Arc<dyn Host + Send + Sync>;

pub struct BlobHandle(Blob);
pub struct GraphHandle;
pub struct DocumentsHandle;
pub struct HttpHandle;
pub struct StoreHandle;
pub struct ModelHandle;
pub struct ContextHandle;

/// Settings that every engine needs, whatever allocator it uses.
pub fn base_config() -> Config {
    let mut config = Config::new();
    config
        .wasm_component_model(true)
        .epoch_interruption(true)
        .consume_fuel(false)
        .cranelift_nan_canonicalization(true)
        .wasm_relaxed_simd(false)
        .max_wasm_stack(512 * 1024);
    config
}

/// Links the interfaces of `plugin.wit`, and nothing else.
fn linker(engine: &Engine) -> wasmtime::Result<Linker<Invocation>> {
    let mut linker = Linker::new(engine);
    Plugin::add_to_linker::<_, HasSelf<Invocation>>(&mut linker, |state| state)?;
    Ok(linker)
}

/// Everything that a component may import, and what it must export.
const IMPORTS: [&str; 2] = ["lattice:plugin/types@3.0.0", "lattice:plugin/host@3.0.0"];
const EXPORT: &str = "lattice:plugin/pack@3.0.0";

/// Makes a component ready to run any number of times, and refuses one that wants anything
/// beyond `plugin.wit`.
pub fn prepare(component: &Component) -> wasmtime::Result<PluginPre<Invocation>> {
    let engine = component.engine();
    let shape = component.component_type();
    for (name, item) in shape.imports(engine) {
        if !IMPORTS.contains(&name) || !matches!(item.ty, ComponentItem::ComponentInstance(_)) {
            return Err(wasmtime::Error::msg(format!(
                "the component imports `{name}`"
            )));
        }
    }
    if !shape.exports(engine).any(|(name, _)| name == EXPORT) {
        return Err(wasmtime::Error::msg(format!(
            "the component does not export `{EXPORT}`"
        )));
    }
    PluginPre::new(linker(engine)?.instantiate_pre(component)?)
}

/// State of one invocation.
pub struct Invocation {
    host: SharedHost,
    capabilities: Capabilities,
    table: ResourceTable,
    handles: usize,
    limiter: Limiter,
    started: Instant,
    outside: Duration,
    timeout: Duration,
    cancelled_at: Option<Instant>,
    stopped: Option<ErrorCode>,
}

struct Limiter {
    memory: usize,
    refused: bool,
}

impl ResourceLimiter for Limiter {
    fn memory_growing(
        &mut self,
        _current: usize,
        desired: usize,
        _maximum: Option<usize>,
    ) -> wasmtime::Result<bool> {
        let fits = desired <= self.memory;
        self.refused |= !fits;
        Ok(fits)
    }

    fn table_growing(
        &mut self,
        _current: usize,
        desired: usize,
        _maximum: Option<usize>,
    ) -> wasmtime::Result<bool> {
        Ok(desired <= MAX_TABLE_ELEMENTS)
    }

    fn instances(&self) -> usize {
        MAX_CORE_INSTANCES
    }

    fn tables(&self) -> usize {
        MAX_CORE_TABLES
    }

    fn memories(&self) -> usize {
        MAX_CORE_MEMORIES
    }
}

/// Runs one action in a fresh instance and drops everything it used.
///
/// Somebody else must call [`Engine::increment_epoch`] every [`EPOCH_TICK`] meanwhile. Time that
/// the application spends on calls of the pack does not count against the pack's limit.
pub fn invoke(
    prepared: &PluginPre<Invocation>,
    host: SharedHost,
    capabilities: &Capabilities,
    limits: &Limits,
    request: &Request,
) -> PackResult<Outcome> {
    let memory = limits.memory_mib as usize * 1024 * 1024;
    let mut store = Store::new(
        prepared.engine(),
        Invocation {
            host,
            capabilities: capabilities.clone(),
            table: ResourceTable::new(),
            handles: 0,
            limiter: Limiter {
                memory,
                refused: false,
            },
            started: Instant::now(),
            outside: Duration::ZERO,
            timeout: Duration::from_millis(limits.timeout_ms.into()),
            cancelled_at: None,
            stopped: None,
        },
    );
    store.limiter(|state| &mut state.limiter);
    store.set_hostcall_fuel(memory);
    store.set_epoch_deadline(1);
    store.epoch_deadline_callback(|mut store| store.data_mut().on_tick());
    let result = run(&mut store, prepared, request);
    let state = store.data();
    let outcome = match result {
        Ok(outcome) => outcome?,
        Err(trap) => return Err(state.explain(&trap)),
    };
    outcome.try_into()
}

fn run(
    store: &mut Store<Invocation>,
    prepared: &PluginPre<Invocation>,
    request: &Request,
) -> wasmtime::Result<Result<wit::Outcome, PackError>> {
    let plugin = prepared.instantiate(&mut *store)?;
    let state = store.data_mut();
    let context = state.table.push(ContextHandle)?;
    let borrowed = Resource::new_borrow(context.rep());
    let mut inputs = Vec::with_capacity(request.blobs.len());
    for blob in &request.blobs {
        inputs.push(state.table.push(BlobHandle(blob.clone()))?);
    }
    let request = wit::Request {
        action: request.action.clone(),
        input: request.input.to_string(),
        locale: request.locale.clone(),
        now_ms: request.now_ms,
        utc_offset_minutes: request.utc_offset_minutes,
        seed: request.seed,
        label: request.label.clone().into(),
    };
    plugin
        .lattice_plugin_pack()
        .call_invoke(&mut *store, borrowed, &request, &inputs)
        .map(|result| result.map_err(Into::into))
}

impl Invocation {
    fn on_tick(&mut self) -> wasmtime::Result<UpdateDeadline> {
        let now = Instant::now();
        if now
            .duration_since(self.started)
            .saturating_sub(self.outside)
            > self.timeout
        {
            self.stopped = Some(ErrorCode::TimedOut);
            return Err(wasmtime::Error::msg("time limit"));
        }
        if self.host.cancelled() {
            let since = *self.cancelled_at.get_or_insert(now);
            if now.duration_since(since) > CANCEL_GRACE {
                self.stopped = Some(ErrorCode::Cancelled);
                return Err(wasmtime::Error::msg("cancelled"));
            }
        }
        Ok(UpdateDeadline::Continue(1))
    }

    fn explain(&self, trap: &wasmtime::Error) -> PackError {
        match self.stopped {
            Some(ErrorCode::TimedOut) => PackError::new(
                ErrorCode::TimedOut,
                format!("stopped after {} ms", self.timeout.as_millis()),
            ),
            Some(code) => PackError::new(code, "stopped"),
            None if self.limiter.refused => PackError::new(
                ErrorCode::LimitExceeded,
                format!(
                    "needs more than {} MiB of memory",
                    self.limiter.memory / (1024 * 1024)
                ),
            ),
            None => PackError::internal(format!(
                "the pack stopped unexpectedly: {}",
                trap.root_cause()
            )),
        }
    }

    /// Calls the application with the pack's clock stopped.
    fn outside<T>(&mut self, call: impl FnOnce(&dyn Host) -> T) -> T {
        let started = Instant::now();
        let result = call(self.host.as_ref());
        self.outside += started.elapsed();
        result
    }

    fn open<T: Send + 'static>(
        &mut self,
        declared: bool,
        capability: &str,
        value: T,
    ) -> wasmtime::Result<Result<Resource<T>, wit::Error>> {
        if !declared {
            return Ok(Err(PackError::denied(format!(
                "pack.json does not ask for `{capability}`"
            ))
            .into()));
        }
        if self.handles >= MAX_HANDLES {
            return Ok(Err(PackError::new(
                ErrorCode::LimitExceeded,
                format!("more than {MAX_HANDLES} handles are open"),
            )
            .into()));
        }
        self.handles += 1;
        Ok(Ok(self.table.push(value)?))
    }

    fn close<T: Send + 'static>(&mut self, handle: Resource<T>) -> wasmtime::Result<()> {
        self.table.delete(handle)?;
        self.handles = self.handles.saturating_sub(1);
        Ok(())
    }
}

impl wit::Host for Invocation {}
impl handles::Host for Invocation {}

impl handles::HostContext for Invocation {
    fn graph(
        &mut self,
        _context: Resource<ContextHandle>,
    ) -> wasmtime::Result<Result<Resource<GraphHandle>, wit::Error>> {
        self.open(self.capabilities.graph, "graph", GraphHandle)
    }

    fn documents(
        &mut self,
        _context: Resource<ContextHandle>,
    ) -> wasmtime::Result<Result<Resource<DocumentsHandle>, wit::Error>> {
        let declared = !self.capabilities.documents.is_empty();
        self.open(declared, "documents", DocumentsHandle)
    }

    fn http(
        &mut self,
        _context: Resource<ContextHandle>,
    ) -> wasmtime::Result<Result<Resource<HttpHandle>, wit::Error>> {
        self.open(self.capabilities.http.is_some(), "http", HttpHandle)
    }

    fn store(
        &mut self,
        _context: Resource<ContextHandle>,
    ) -> wasmtime::Result<Result<Resource<StoreHandle>, wit::Error>> {
        self.open(self.capabilities.store.is_some(), "store", StoreHandle)
    }

    fn model(
        &mut self,
        _context: Resource<ContextHandle>,
    ) -> wasmtime::Result<Result<Resource<ModelHandle>, wit::Error>> {
        self.open(self.capabilities.model, "model", ModelHandle)
    }

    fn cancelled(&mut self, _context: Resource<ContextHandle>) -> wasmtime::Result<bool> {
        Ok(self.host.cancelled())
    }

    fn progress(
        &mut self,
        _context: Resource<ContextHandle>,
        permille: u32,
        message: String,
    ) -> wasmtime::Result<()> {
        self.outside(|host| host.progress(permille.min(1_000), &shortened(&message)));
        Ok(())
    }

    fn log(
        &mut self,
        _context: Resource<ContextHandle>,
        level: wit::LogLevel,
        message: String,
    ) -> wasmtime::Result<()> {
        let level = match level {
            wit::LogLevel::Debug => LogLevel::Debug,
            wit::LogLevel::Info => LogLevel::Info,
            wit::LogLevel::Warn => LogLevel::Warn,
            wit::LogLevel::Error => LogLevel::Error,
        };
        self.outside(|host| host.log(level, &shortened(&message)));
        Ok(())
    }

    fn drop(&mut self, context: Resource<ContextHandle>) -> wasmtime::Result<()> {
        self.close(context)
    }
}

fn shortened(message: &str) -> String {
    message.chars().take(MAX_MESSAGE_CHARS).collect()
}

impl handles::HostBlob for Invocation {
    fn info(&mut self, blob: Resource<BlobHandle>) -> wasmtime::Result<wit::BlobInfo> {
        let blob = &self.table.get(&blob)?.0;
        Ok(wit::BlobInfo {
            slot: blob.slot.clone(),
            name: blob.name.clone(),
            media_type: blob.media_type.clone(),
            size: blob.size,
            sha256: blob.sha256.clone(),
            label: blob.label.clone().into(),
        })
    }

    fn read(
        &mut self,
        blob: Resource<BlobHandle>,
        offset: u64,
        length: u32,
    ) -> wasmtime::Result<Result<Vec<u8>, wit::Error>> {
        let id = self.table.get(&blob)?.0.id;
        let length = length.min(MAX_BLOB_READ);
        Ok(self
            .outside(|host| host.blob_read(id, offset, length))
            .map_err(Into::into))
    }

    fn drop(&mut self, blob: Resource<BlobHandle>) -> wasmtime::Result<()> {
        self.close(blob)
    }
}

impl handles::HostGraph for Invocation {
    fn search(
        &mut self,
        _graph: Resource<GraphHandle>,
        query: String,
        kinds: Vec<String>,
        limit: u32,
    ) -> wasmtime::Result<Result<Vec<wit::GraphNode>, wit::Error>> {
        Ok(self
            .outside(|host| host.graph_search(&query, &kinds, limit))
            .map(|nodes| nodes.into_iter().map(Into::into).collect())
            .map_err(Into::into))
    }

    fn node(
        &mut self,
        _graph: Resource<GraphHandle>,
        id: String,
    ) -> wasmtime::Result<Result<wit::GraphNode, wit::Error>> {
        Ok(self
            .outside(|host| host.graph_node(&id))
            .map(Into::into)
            .map_err(Into::into))
    }

    fn neighbors(
        &mut self,
        _graph: Resource<GraphHandle>,
        id: String,
        relations: Vec<String>,
        limit: u32,
    ) -> wasmtime::Result<Result<wit::Subgraph, wit::Error>> {
        Ok(self
            .outside(|host| host.graph_neighbors(&id, &relations, limit))
            .map(|found| wit::Subgraph {
                nodes: found.nodes.into_iter().map(Into::into).collect(),
                edges: found
                    .edges
                    .into_iter()
                    .map(|edge| wit::GraphEdge {
                        source: edge.source,
                        target: edge.target,
                        relation: edge.relation,
                        properties: edge.properties.to_string(),
                    })
                    .collect(),
            })
            .map_err(Into::into))
    }

    fn drop(&mut self, graph: Resource<GraphHandle>) -> wasmtime::Result<()> {
        self.close(graph)
    }
}

impl handles::HostDocuments for Invocation {
    fn open(
        &mut self,
        _documents: Resource<DocumentsHandle>,
        document_id: String,
        stage: String,
    ) -> wasmtime::Result<Result<Resource<BlobHandle>, wit::Error>> {
        if !self.capabilities.documents.contains(&stage) {
            return Ok(Err(PackError::denied(format!(
                "pack.json does not ask for `documents: {stage}`"
            ))
            .into()));
        }
        match self.outside(|host| host.document_open(&document_id, &stage)) {
            Ok(blob) => Self::open(self, true, "documents", BlobHandle(blob)),
            Err(error) => Ok(Err(error.into())),
        }
    }

    fn drop(&mut self, documents: Resource<DocumentsHandle>) -> wasmtime::Result<()> {
        self.close(documents)
    }
}

impl handles::HostHttp for Invocation {
    fn fetch(
        &mut self,
        _http: Resource<HttpHandle>,
        request: wit::HttpRequest,
    ) -> wasmtime::Result<Result<wit::HttpResponse, wit::Error>> {
        let request = HttpRequest {
            method: request.method,
            url: request.url,
            headers: request.headers,
            body: request.body.map(Bytes),
            credential: request.credential,
        };
        Ok(self
            .outside(|host| host.http_fetch(&request))
            .map(|response| wit::HttpResponse {
                status: response.status,
                url: response.url,
                headers: response.headers,
                body: response.body.0,
                label: response.label.into(),
            })
            .map_err(Into::into))
    }

    fn drop(&mut self, http: Resource<HttpHandle>) -> wasmtime::Result<()> {
        self.close(http)
    }
}

impl handles::HostStore for Invocation {
    fn get(
        &mut self,
        _store: Resource<StoreHandle>,
        key: String,
    ) -> wasmtime::Result<Result<Option<wit::StoreEntry>, wit::Error>> {
        Ok(self
            .outside(|host| host.store_get(&key))
            .map(|entry| entry.map(Into::into))
            .map_err(Into::into))
    }

    fn scan(
        &mut self,
        _store: Resource<StoreHandle>,
        prefix: String,
        after: Option<String>,
        limit: u32,
    ) -> wasmtime::Result<Result<Vec<wit::StoreEntry>, wit::Error>> {
        Ok(self
            .outside(|host| host.store_scan(&prefix, after.as_deref(), limit))
            .map(|entries| entries.into_iter().map(Into::into).collect())
            .map_err(Into::into))
    }

    fn apply(
        &mut self,
        _store: Resource<StoreHandle>,
        operations: Vec<wit::StoreOp>,
    ) -> wasmtime::Result<Result<u64, wit::Error>> {
        let operations: Vec<StoreOp> = operations
            .into_iter()
            .map(|operation| match operation {
                wit::StoreOp::Put(put) => StoreOp::Put {
                    key: put.key,
                    value: Bytes(put.value),
                    expected: put.expected,
                },
                wit::StoreOp::Delete(delete) => StoreOp::Delete {
                    key: delete.key,
                    expected: delete.expected,
                },
            })
            .collect();
        Ok(self
            .outside(|host| host.store_apply(&operations))
            .map_err(Into::into))
    }

    fn drop(&mut self, store: Resource<StoreHandle>) -> wasmtime::Result<()> {
        self.close(store)
    }
}

impl handles::HostModel for Invocation {
    fn complete(
        &mut self,
        _model: Resource<ModelHandle>,
        request: wit::CompletionRequest,
    ) -> wasmtime::Result<Result<wit::Completion, wit::Error>> {
        let schema = match request.schema.as_deref().map(serde_json::from_str) {
            Some(Ok(schema)) => Some(schema),
            Some(Err(error)) => {
                return Ok(Err(PackError::invalid(format!("schema: {error}")).into()))
            }
            None => None,
        };
        let request = CompletionRequest {
            instructions: request.instructions,
            content: request.content,
            schema,
            max_tokens: request.max_tokens,
        };
        Ok(self
            .outside(|host| host.model_complete(&request))
            .map(|completion| wit::Completion {
                text: completion.text,
                model: completion.model,
                label: completion.label.into(),
            })
            .map_err(Into::into))
    }

    fn drop(&mut self, model: Resource<ModelHandle>) -> wasmtime::Result<()> {
        self.close(model)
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
            message: shortened(&error.message),
            field: error.field,
        }
    }
}

impl From<TrustLabel> for wit::TrustLabel {
    fn from(label: TrustLabel) -> Self {
        Self {
            integrity: match label.integrity {
                Integrity::ScreenPixels => wit::Integrity::ScreenPixels,
                Integrity::ExternalContent => wit::Integrity::ExternalContent,
                Integrity::WorkspaceRecord => wit::Integrity::WorkspaceRecord,
                Integrity::UserDirect => wit::Integrity::UserDirect,
            },
            confidentiality: match label.confidentiality {
                Confidentiality::Public => wit::Confidentiality::Public,
                Confidentiality::Workspace => wit::Confidentiality::Workspace,
                Confidentiality::LocalOnly => wit::Confidentiality::LocalOnly,
                Confidentiality::Secret => wit::Confidentiality::Secret,
            },
            origins: label.origins,
        }
    }
}

impl From<StoreEntry> for wit::StoreEntry {
    fn from(entry: StoreEntry) -> Self {
        Self {
            key: entry.key,
            value: entry.value.0,
            version: entry.version,
        }
    }
}

impl From<GraphNode> for wit::GraphNode {
    fn from(node: GraphNode) -> Self {
        Self {
            id: node.id,
            kind: node.kind,
            title: node.title,
            summary: node.summary,
            properties: node.properties.to_string(),
            label: node.label.into(),
            evidence: node.evidence.into_iter().map(Into::into).collect(),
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

fn parse(what: &str, text: &str) -> PackResult<Value> {
    serde_json::from_str(text)
        .map_err(|error| PackError::internal(format!("the pack returned a broken {what}: {error}")))
}

impl TryFrom<wit::Outcome> for Outcome {
    type Error = PackError;

    fn try_from(outcome: wit::Outcome) -> PackResult<Self> {
        Ok(Self {
            output: parse("output", &outcome.output)?,
            files: outcome
                .files
                .into_iter()
                .map(|file| OutputFile {
                    name: file.name,
                    media_type: file.media_type,
                    content: Content::Inline(Bytes(file.content)),
                })
                .collect(),
            proposals: outcome
                .proposals
                .into_iter()
                .map(|proposal| {
                    Ok(Proposal {
                        target: match proposal.target {
                            wit::ProposalTarget::Document(document) => ProposalTarget::Document {
                                document_id: document.document_id,
                                base_revision: document.base_revision,
                            },
                            wit::ProposalTarget::Graph => ProposalTarget::Graph,
                            wit::ProposalTarget::NewFile(name) => ProposalTarget::NewFile(name),
                        },
                        format: proposal.format,
                        patch: parse("patch", &proposal.patch)?,
                        summary: proposal.summary,
                        evidence: proposal.evidence.into_iter().map(Into::into).collect(),
                    })
                })
                .collect::<PackResult<_>>()?,
            effects: outcome
                .effects
                .into_iter()
                .map(|effect| {
                    Ok(EffectRequest {
                        kind: effect.kind,
                        summary: effect.summary,
                        payload: parse("effect", &effect.payload)?,
                    })
                })
                .collect::<PackResult<_>>()?,
            evidence: outcome.evidence.into_iter().map(Into::into).collect(),
        })
    }
}

//! A host that lives in memory, for tests. It applies the manifest like the real one: what the
//! manifest does not ask for is denied, and inputs and outputs must match their schemas.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError};

use serde::Deserialize;
use serde_json::Value;
use sha2::{Digest, Sha256};

use crate::manifest::{host_matches, Manifest, READ_METHODS};
use crate::wire::check_outcome;
use crate::{
    Blob, BlobId, Bytes, Completion, CompletionRequest, Confidentiality, Content, EffectRequest,
    ErrorCode, Grant, GraphEdge, GraphNode, Host, HttpRequest, HttpResponse, InferenceRequest,
    Integrity, LogLevel, Outcome, Pack, PackError, PackResult, Power, Request, StoreEntry, StoreOp,
    Subgraph, Tensor, TrustLabel, MAX_BLOB_READ,
};

type Infer = dyn Fn(&InferenceRequest) -> PackResult<Vec<Tensor>> + Send + Sync;

/// One answer that [`MemoryHost`] gives to an HTTP request.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HttpFixture {
    #[serde(default = "get")]
    pub method: String,
    pub url: String,
    #[serde(default = "ok")]
    pub status: u16,
    #[serde(default)]
    pub headers: Vec<(String, String)>,
    #[serde(default)]
    pub body: String,
}

fn get() -> String {
    "GET".into()
}

fn ok() -> u16 {
    200
}

#[derive(Default)]
struct Records {
    entries: BTreeMap<String, (Vec<u8>, u64)>,
    revision: u64,
}

#[derive(Default)]
struct Seen {
    log: Vec<(LogLevel, String)>,
    progress: Vec<(u32, String)>,
    requests: Vec<HttpRequest>,
    prompts: Vec<CompletionRequest>,
    authorized: Vec<EffectRequest>,
    events: Vec<(String, Value)>,
}

/// An application that lives in memory.
pub struct MemoryHost {
    manifest: Manifest,
    blobs: Mutex<Vec<(Blob, Vec<u8>)>>,
    inputs: Vec<Blob>,
    documents: BTreeMap<(String, String), (String, Vec<u8>)>,
    nodes: Vec<GraphNode>,
    edges: Vec<GraphEdge>,
    http: Vec<HttpFixture>,
    answers: Mutex<Vec<String>>,
    infer: Option<Box<Infer>>,
    records: Mutex<Records>,
    seen: Mutex<Seen>,
    approves: bool,
    power: Power,
    cancelled: AtomicBool,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

fn hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

fn label(integrity: Integrity, origin: &str) -> TrustLabel {
    TrustLabel {
        integrity,
        confidentiality: Confidentiality::Workspace,
        origins: vec![origin.to_string()],
    }
}

impl MemoryHost {
    pub fn new(manifest: Manifest) -> Self {
        Self {
            manifest,
            blobs: Mutex::default(),
            inputs: Vec::new(),
            documents: BTreeMap::new(),
            nodes: Vec::new(),
            edges: Vec::new(),
            http: Vec::new(),
            answers: Mutex::default(),
            infer: None,
            records: Mutex::default(),
            seen: Mutex::default(),
            approves: true,
            power: Power {
                mains: true,
                spare: true,
            },
            cancelled: AtomicBool::new(false),
        }
    }

    /// Host for a pack, with the manifest that the pack carries.
    pub fn for_pack<P: Pack>() -> PackResult<Self> {
        Manifest::parse(P::MANIFEST.as_bytes())
            .map(Self::new)
            .map_err(|error| PackError::internal(format!("pack.json: {error}")))
    }

    /// Adds an input file.
    #[must_use]
    pub fn file(mut self, slot: &str, name: &str, media_type: &str, bytes: &[u8]) -> Self {
        let blob = self.keep(
            slot,
            name,
            media_type,
            bytes,
            label(Integrity::WorkspaceRecord, name),
        );
        self.inputs.push(blob);
        self
    }

    /// Adds one stage of an extracted document.
    #[must_use]
    pub fn document(mut self, id: &str, stage: &str, media_type: &str, bytes: &[u8]) -> Self {
        self.documents.insert(
            (id.into(), stage.into()),
            (media_type.into(), bytes.to_vec()),
        );
        self
    }

    #[must_use]
    pub fn graph(mut self, nodes: Vec<GraphNode>, edges: Vec<GraphEdge>) -> Self {
        self.nodes = nodes;
        self.edges = edges;
        self
    }

    #[must_use]
    pub fn http(mut self, fixture: HttpFixture) -> Self {
        self.http.push(fixture);
        self
    }

    /// Adds the next answer of the model. Answers are used in order.
    #[must_use]
    pub fn model_answer(self, text: &str) -> Self {
        lock(&self.answers).push(text.to_string());
        self
    }

    /// Sets what the computer has to spare. Without this it has everything.
    #[must_use]
    pub fn power(mut self, mains: bool, spare: bool) -> Self {
        self.power = Power { mains, spare };
        self
    }

    /// Sets what the shared inference process answers.
    #[must_use]
    pub fn inference(
        mut self,
        run: impl Fn(&InferenceRequest) -> PackResult<Vec<Tensor>> + Send + Sync + 'static,
    ) -> Self {
        self.infer = Some(Box::new(run));
        self
    }

    #[must_use]
    pub fn record(self, key: &str, value: &[u8]) -> Self {
        let mut records = lock(&self.records);
        records.entries.insert(key.into(), (value.to_vec(), 1));
        drop(records);
        self
    }

    /// Makes the owner refuse every effect.
    #[must_use]
    pub fn refusing(mut self) -> Self {
        self.approves = false;
        self
    }

    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::Release);
    }

    pub fn manifest(&self) -> &Manifest {
        &self.manifest
    }

    /// Value of a record, after a run.
    pub fn stored(&self, key: &str) -> Option<Vec<u8>> {
        lock(&self.records)
            .entries
            .get(key)
            .map(|(value, _)| value.clone())
    }

    pub fn logged(&self) -> Vec<(LogLevel, String)> {
        lock(&self.seen).log.clone()
    }

    pub fn reported_progress(&self) -> Vec<(u32, String)> {
        lock(&self.seen).progress.clone()
    }

    pub fn sent_requests(&self) -> Vec<HttpRequest> {
        lock(&self.seen).requests.clone()
    }

    pub fn prompts(&self) -> Vec<CompletionRequest> {
        lock(&self.seen).prompts.clone()
    }

    pub fn authorized(&self) -> Vec<EffectRequest> {
        lock(&self.seen).authorized.clone()
    }

    pub fn events(&self) -> Vec<(String, Value)> {
        lock(&self.seen).events.clone()
    }

    /// Request with this host's input files and a fixed clock: 2027-01-01 09:00 in Seoul.
    pub fn request(&self, action: &str, input: Value) -> Request {
        Request {
            action: action.into(),
            input,
            locale: "ko".into(),
            now_ms: 1_798_761_600_000,
            utc_offset_minutes: 540,
            seed: 7,
            label: TrustLabel::user_direct(),
            blobs: self.inputs.clone(),
        }
    }

    /// Checks a request as the application does before it starts a pack.
    pub fn check_request(&self, request: &Request) -> PackResult<()> {
        let files = request
            .blobs
            .iter()
            .map(|blob| (blob.slot.as_str(), blob.media_type.as_str()));
        self.manifest
            .check_call(&request.action, &request.input, files)
            .map(|_| ())
            .map_err(|error| PackError::invalid(error.message).at(error.path))
    }

    /// Checks a result as the application does before it uses one.
    pub fn check_result(&self, request: &Request, outcome: &Outcome) -> PackResult<()> {
        let action = self
            .manifest
            .action(&request.action)
            .ok_or_else(|| PackError::invalid("unknown action"))?;
        check_outcome(&self.manifest, action, outcome, |path| {
            std::fs::metadata(path)
                .map(|file| file.len())
                .map_err(|error| PackError::internal(format!("{path}: {error}")))
        })
    }

    /// Runs one action of a pack in this process, with the checks of the application.
    pub fn run<P: Pack>(&self, action: &str, input: Value) -> PackResult<Outcome> {
        let request = self.request(action, input);
        self.check_request(&request)?;
        let outcome = P::default().invoke(self, &request)?;
        self.check_result(&request, &outcome)?;
        Ok(outcome)
    }

    fn keep(
        &self,
        slot: &str,
        name: &str,
        media_type: &str,
        bytes: &[u8],
        label: TrustLabel,
    ) -> Blob {
        let mut blobs = lock(&self.blobs);
        let blob = Blob {
            id: BlobId(blobs.len() as u32),
            slot: slot.into(),
            name: name.into(),
            media_type: media_type.into(),
            size: bytes.len() as u64,
            sha256: hex(bytes),
            label,
            path: None,
        };
        blobs.push((blob.clone(), bytes.to_vec()));
        blob
    }

    fn needs(&self, declared: bool, capability: &str) -> PackResult<()> {
        if declared {
            Ok(())
        } else {
            Err(PackError::denied(format!(
                "pack.json does not ask for `{capability}`"
            )))
        }
    }
}

impl Host for MemoryHost {
    fn blob_read(&self, blob: BlobId, offset: u64, length: u32) -> PackResult<Vec<u8>> {
        let blobs = lock(&self.blobs);
        let (_, bytes) = blobs
            .get(blob.0 as usize)
            .ok_or_else(|| PackError::denied("unknown blob"))?;
        let start = usize::try_from(offset)
            .unwrap_or(usize::MAX)
            .min(bytes.len());
        let end = start
            .saturating_add(length.min(MAX_BLOB_READ) as usize)
            .min(bytes.len());
        Ok(bytes[start..end].to_vec())
    }

    fn graph_search(
        &self,
        query: &str,
        kinds: &[String],
        limit: u32,
    ) -> PackResult<Vec<GraphNode>> {
        self.needs(self.manifest.capabilities.graph, "graph")?;
        let query = query.to_lowercase();
        Ok(self
            .nodes
            .iter()
            .filter(|node| kinds.is_empty() || kinds.contains(&node.kind))
            .filter(|node| {
                node.title.to_lowercase().contains(&query)
                    || node.summary.to_lowercase().contains(&query)
            })
            .take(limit as usize)
            .cloned()
            .collect())
    }

    fn graph_node(&self, id: &str) -> PackResult<GraphNode> {
        self.needs(self.manifest.capabilities.graph, "graph")?;
        self.nodes
            .iter()
            .find(|node| node.id == id)
            .cloned()
            .ok_or_else(|| PackError::new(ErrorCode::NotFound, format!("no node `{id}`")))
    }

    fn graph_neighbors(&self, id: &str, relations: &[String], limit: u32) -> PackResult<Subgraph> {
        self.graph_node(id)?;
        let edges: Vec<GraphEdge> = self
            .edges
            .iter()
            .filter(|edge| edge.source == id || edge.target == id)
            .filter(|edge| relations.is_empty() || relations.contains(&edge.relation))
            .take(limit as usize)
            .cloned()
            .collect();
        let nodes = self
            .nodes
            .iter()
            .filter(|node| {
                node.id != id
                    && edges
                        .iter()
                        .any(|edge| edge.source == node.id || edge.target == node.id)
            })
            .cloned()
            .collect();
        Ok(Subgraph { nodes, edges })
    }

    fn document_open(&self, document_id: &str, stage: &str) -> PackResult<Blob> {
        let declared = self
            .manifest
            .capabilities
            .documents
            .iter()
            .any(|allowed| allowed == stage);
        self.needs(declared, &format!("documents: {stage}"))?;
        let (media_type, bytes) = self
            .documents
            .get(&(document_id.to_string(), stage.to_string()))
            .ok_or_else(|| {
                PackError::new(
                    ErrorCode::NotFound,
                    format!("no `{stage}` of document `{document_id}`"),
                )
            })?;
        Ok(self.keep(
            stage,
            document_id,
            media_type,
            bytes,
            label(Integrity::WorkspaceRecord, document_id),
        ))
    }

    fn http_fetch(&self, request: &HttpRequest) -> PackResult<HttpResponse> {
        let http = self.manifest.capabilities.http.as_ref();
        self.needs(http.is_some(), "http")?;
        let host = request
            .url
            .strip_prefix("https://")
            .and_then(|rest| rest.split(['/', '?', '#']).next())
            .ok_or_else(|| PackError::denied("only https addresses are allowed"))?;
        let allowed = http.is_some_and(|http| {
            http.methods.contains(&request.method)
                && (http.user_hosts || http.hosts.iter().any(|known| host_matches(known, host)))
        });
        self.needs(allowed, &format!("http: {} {host}", request.method))?;
        if !READ_METHODS.contains(&request.method.as_str())
            && !lock(&self.seen)
                .authorized
                .iter()
                .any(|effect| effect.kind == crate::manifest::HTTP_SEND)
        {
            return Err(PackError::denied("this request needs approval first"));
        }
        lock(&self.seen).requests.push(request.clone());
        self.http
            .iter()
            .find(|fixture| fixture.method == request.method && fixture.url == request.url)
            .map(|fixture| HttpResponse {
                status: fixture.status,
                url: fixture.url.clone(),
                headers: fixture.headers.clone(),
                body: Bytes(fixture.body.clone().into_bytes()),
                label: label(Integrity::ExternalContent, &fixture.url),
            })
            .ok_or_else(|| {
                PackError::new(
                    ErrorCode::Unavailable,
                    format!("no answer for {} {}", request.method, request.url),
                )
            })
    }

    fn store_get(&self, key: &str) -> PackResult<Option<StoreEntry>> {
        self.needs(self.manifest.capabilities.store.is_some(), "store")?;
        Ok(lock(&self.records)
            .entries
            .get(key)
            .map(|(value, version)| StoreEntry {
                key: key.into(),
                value: Bytes(value.clone()),
                version: *version,
            }))
    }

    fn store_scan(
        &self,
        prefix: &str,
        after: Option<&str>,
        limit: u32,
    ) -> PackResult<Vec<StoreEntry>> {
        self.needs(self.manifest.capabilities.store.is_some(), "store")?;
        Ok(lock(&self.records)
            .entries
            .iter()
            .filter(|(key, _)| key.starts_with(prefix))
            .filter(|(key, _)| after.is_none_or(|after| key.as_str() > after))
            .take(limit as usize)
            .map(|(key, (value, version))| StoreEntry {
                key: key.clone(),
                value: Bytes(value.clone()),
                version: *version,
            })
            .collect())
    }

    fn store_apply(&self, operations: &[StoreOp]) -> PackResult<u64> {
        let store = self.manifest.capabilities.store.as_ref();
        self.needs(store.is_some(), "store")?;
        let mut records = lock(&self.records);
        let revision = records.revision + 1;
        let mut changed = records.entries.clone();
        for operation in operations {
            let (key, expected) = match operation {
                StoreOp::Put { key, expected, .. } | StoreOp::Delete { key, expected } => {
                    (key, expected)
                }
            };
            let current = changed.get(key).map_or(0, |(_, version)| *version);
            if expected.is_some_and(|expected| expected != current) {
                return Err(PackError::new(
                    ErrorCode::Conflict,
                    format!("`{key}` is at version {current}"),
                ));
            }
            match operation {
                StoreOp::Put { value, .. } => {
                    changed.insert(key.clone(), (value.0.clone(), current + 1));
                }
                StoreOp::Delete { .. } => {
                    changed.remove(key);
                }
            }
        }
        let size: usize = changed
            .iter()
            .map(|(key, (value, _))| key.len() + value.len())
            .sum();
        let most = store.map_or(0, |store| store.max_mib as usize * 1024 * 1024);
        if size > most {
            return Err(PackError::new(
                ErrorCode::LimitExceeded,
                format!("the store would hold {size} bytes; the limit is {most}"),
            ));
        }
        records.entries = changed;
        records.revision = revision;
        Ok(revision)
    }

    fn model_complete(&self, request: &CompletionRequest) -> PackResult<Completion> {
        self.needs(self.manifest.capabilities.model, "model")?;
        lock(&self.seen).prompts.push(request.clone());
        let mut answers = lock(&self.answers);
        if answers.is_empty() {
            return Err(PackError::new(
                ErrorCode::Unavailable,
                "no model answer is prepared",
            ));
        }
        Ok(Completion {
            text: answers.remove(0),
            model: "test-model".into(),
            label: label(Integrity::ExternalContent, "test-model"),
        })
    }

    fn cancelled(&self) -> bool {
        self.cancelled.load(Ordering::Acquire)
    }

    fn progress(&self, permille: u32, message: &str) {
        lock(&self.seen).progress.push((permille, message.into()));
    }

    fn log(&self, level: LogLevel, message: &str) {
        lock(&self.seen).log.push((level, message.into()));
    }

    fn authorize(&self, effect: &EffectRequest) -> PackResult<Grant> {
        let native = self.manifest.capabilities.native.is_some();
        self.needs(native, "native")?;
        let declared = self.manifest.effect(&effect.kind).is_some();
        self.needs(declared, &format!("effect: {}", effect.kind))?;
        if !self.approves {
            return Err(PackError::denied("the owner said no"));
        }
        let mut seen = lock(&self.seen);
        seen.authorized.push(effect.clone());
        Ok(Grant {
            id: format!("grant-{}", seen.authorized.len()),
            expires_at_ms: 1_798_761_660_000,
        })
    }

    fn power(&self) -> PackResult<Power> {
        Ok(self.power)
    }

    fn infer(&self, request: &InferenceRequest) -> PackResult<Vec<Tensor>> {
        let declared = self
            .manifest
            .capabilities
            .native
            .as_ref()
            .is_some_and(|native| native.inference.contains(&request.model));
        self.needs(declared, &format!("inference: {}", request.model))?;
        match &self.infer {
            Some(run) => run(request),
            None => Err(PackError::new(
                ErrorCode::Unavailable,
                "no inference answer is prepared",
            )),
        }
    }

    fn emit(&self, topic: &str, payload: &Value) -> PackResult<()> {
        lock(&self.seen)
            .events
            .push((topic.into(), payload.clone()));
        Ok(())
    }
}

/// A recorded call with its expected result: one file in the `cases` folder of a pack.
///
/// `cargo pack check` runs every case against the built pack, not against its source.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Case {
    pub action: String,
    pub input: Value,
    #[serde(default)]
    pub files: Vec<CaseFile>,
    #[serde(default)]
    pub documents: Vec<CaseDocument>,
    #[serde(default)]
    pub nodes: Vec<GraphNode>,
    #[serde(default)]
    pub edges: Vec<GraphEdge>,
    #[serde(default)]
    pub http: Vec<HttpFixture>,
    #[serde(default)]
    pub model: Vec<String>,
    #[serde(default)]
    pub records: BTreeMap<String, String>,
    pub expect: Expectation,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CaseFile {
    pub slot: String,
    /// Path from the case file.
    pub path: String,
    pub media_type: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CaseDocument {
    pub id: String,
    pub stage: String,
    pub path: String,
    pub media_type: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum Expectation {
    /// The whole output, exactly.
    Output(Value),
    /// The output, and output files compared with files next to the case.
    Files {
        output: Value,
        files: BTreeMap<String, String>,
    },
    Error(ErrorCode),
}

impl Case {
    pub fn load(path: &Path) -> Result<Self, String> {
        let text = std::fs::read(path).map_err(|error| error.to_string())?;
        serde_json::from_slice(&text).map_err(|error| error.to_string())
    }

    /// Builds the host that the case describes. Paths start at `folder`.
    pub fn host(&self, manifest: &Manifest, folder: &Path) -> Result<MemoryHost, String> {
        let read = |path: &str| {
            std::fs::read(folder.join(path)).map_err(|error| format!("{path}: {error}"))
        };
        let mut host =
            MemoryHost::new(manifest.clone()).graph(self.nodes.clone(), self.edges.clone());
        for file in &self.files {
            let name = file.path.rsplit('/').next().unwrap_or(&file.path);
            host = host.file(&file.slot, name, &file.media_type, &read(&file.path)?);
        }
        for document in &self.documents {
            host = host.document(
                &document.id,
                &document.stage,
                &document.media_type,
                &read(&document.path)?,
            );
        }
        for fixture in &self.http {
            host = host.http(fixture.clone());
        }
        for answer in &self.model {
            host = host.model_answer(answer);
        }
        for (key, value) in &self.records {
            host = host.record(key, value.as_bytes());
        }
        Ok(host)
    }

    /// Compares a result with the expectation. `work` is where a native pack writes its files.
    pub fn compare(
        &self,
        result: &PackResult<Outcome>,
        folder: &Path,
        work: &Path,
    ) -> Result<(), String> {
        match (&self.expect, result) {
            (Expectation::Error(expected), Err(error)) if error.code == *expected => Ok(()),
            (Expectation::Error(expected), Err(error)) => Err(format!(
                "expected {expected:?}, got {:?}: {error}",
                error.code
            )),
            (Expectation::Error(expected), Ok(_)) => {
                Err(format!("expected {expected:?}, got a result"))
            }
            (_, Err(error)) => Err(format!("failed with {:?}: {error}", error.code)),
            (Expectation::Output(output), Ok(outcome)) => same_output(output, &outcome.output),
            (Expectation::Files { output, files }, Ok(outcome)) => {
                same_output(output, &outcome.output)?;
                let names: Vec<&str> = outcome
                    .files
                    .iter()
                    .map(|file| file.name.as_str())
                    .collect();
                if names.len() != files.len()
                    || !files.keys().all(|name| names.contains(&name.as_str()))
                {
                    return Err(format!("wrote the files {names:?}"));
                }
                for file in &outcome.files {
                    let Some(golden) = files.get(&file.name) else {
                        return Err(format!("wrote the unexpected file {}", file.name));
                    };
                    let expected = std::fs::read(folder.join(golden))
                        .map_err(|error| format!("{golden}: {error}"))?;
                    let actual = match &file.content {
                        Content::Inline(bytes) => bytes.0.clone(),
                        Content::File(path) => std::fs::read(work.join(path))
                            .map_err(|error| format!("{path}: {error}"))?,
                    };
                    if actual != expected {
                        return Err(format!("{} differs from {golden}", file.name));
                    }
                }
                Ok(())
            }
        }
    }
}

fn same_output(expected: &Value, actual: &Value) -> Result<(), String> {
    if expected == actual {
        return Ok(());
    }
    Err(format!("expected {expected}\n     got      {actual}"))
}

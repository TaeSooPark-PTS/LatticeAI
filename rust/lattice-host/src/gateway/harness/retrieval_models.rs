use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use lattice_base::resource::EcoScheduler;
use lattice_base::runtime::lock;
use lattice_egress::embed_http::Protocol;
use lattice_egress::text_models::{
    ModelFuture, TextEmbedder, TextModelSource, TextModels, TextReranker,
};
use lattice_harness_api::retrieval::{CodeGraph, Reranker};
use lattice_harness_api::{HarnessError, HarnessResult};
use lattice_rag::embed::IndexedEmbedder;
use lattice_rag::onnx::{
    active_dir, models_root, read_manifest, vision_model_id, ModelKind, OrtEmbedder, OrtReranker,
    OrtVisionEncoder, ProviderPreference, SessionReport, VisionEncoder,
};
use lattice_rag::{
    GraphSource, HttpEmbedding, HybridRetriever, IndexedTextEmbedder, NativeTextReranker,
};
use serde::Serialize;
use serde_json::{json, Value};

use super::idle::{sweep_while_resident, Shelf};

pub const EMBEDDING_BACKEND_ENV: &str = "LATTICEAI_HARNESS_EMBEDDING";
pub const ONNX_PROVIDER_ENV: &str = "LATTICEAI_ONNX_PROVIDER";
const SWEEP_PERIOD: Duration = Duration::from_secs(30);
const NOT_LOADED_YET: &str = "retrieval models have not been loaded yet";

pub type EnvReader = Arc<dyn Fn(&str) -> Option<String> + Send + Sync>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EmbeddingBackend {
    Native,
    Http,
    Off,
}

impl EmbeddingBackend {
    pub fn parse(raw: Option<&str>) -> Self {
        match raw
            .map(|value| value.trim().to_ascii_lowercase())
            .as_deref()
        {
            Some("http") => Self::Http,
            Some("off") | Some("none") => Self::Off,
            _ => Self::Native,
        }
    }
}

pub fn provider_preference(raw: Option<&str>) -> ProviderPreference {
    match raw
        .map(|value| value.trim().to_ascii_lowercase())
        .as_deref()
    {
        Some("cpu") => ProviderPreference::Cpu,
        _ => ProviderPreference::Auto,
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct BackendStatus {
    pub backend: String,
    pub state: String,
    pub model: Option<String>,
    pub provider: Option<String>,
    pub detail: Option<String>,
}

impl BackendStatus {
    fn new(backend: &str, state: &str) -> Self {
        Self {
            backend: backend.into(),
            state: state.into(),
            model: None,
            provider: None,
            detail: None,
        }
    }

    fn ready(backend: &str, model: String, report: Option<&SessionReport>) -> Self {
        Self {
            model: Some(model),
            provider: report.map(|report| report.provider.clone()),
            detail: report.and_then(|report| report.fallback.clone()),
            ..Self::new(backend, "ready")
        }
    }

    fn failed(backend: &str, error: &HarnessError) -> Self {
        let state = match error {
            HarnessError::Unsupported { .. } => "not_installed",
            HarnessError::InvalidInput { .. } => "misconfigured",
            _ => "refused",
        };
        Self {
            detail: Some(error.to_string()),
            ..Self::new(backend, state)
        }
    }
}

fn cold(backend: &str, model: Option<String>) -> BackendStatus {
    BackendStatus {
        model,
        detail: Some(NOT_LOADED_YET.into()),
        ..BackendStatus::new(backend, "unloaded")
    }
}

#[derive(Clone)]
pub struct LoadedModels {
    pub embedder: Option<Arc<dyn IndexedEmbedder>>,
    pub reranker: Option<Arc<dyn Reranker>>,
    pub text_reranker: Option<Arc<dyn TextReranker>>,
    pub vision_encoder: Option<Arc<dyn VisionEncoder>>,
    pub embedding: BackendStatus,
    pub rerank: BackendStatus,
    pub vision: BackendStatus,
}

impl LoadedModels {
    pub fn unloaded() -> Self {
        let pending = cold("none", None);
        Self {
            embedder: None,
            reranker: None,
            text_reranker: None,
            vision_encoder: None,
            embedding: pending.clone(),
            rerank: pending.clone(),
            vision: pending,
        }
    }

    /// This set without the local models that nothing holds any more, or nothing when there are
    /// none. A model that failed to open keeps its reason, and remote ones take no memory.
    fn without_idle_models(&self) -> Option<Self> {
        fn idle<T: ?Sized>(status: &BackendStatus, model: Option<&Arc<T>>) -> bool {
            status.backend == "onnx"
                && status.state == "ready"
                && model.is_some_and(|model| Arc::strong_count(model) == 1)
        }
        let embed = idle(&self.embedding, self.embedder.as_ref());
        let rank = idle(&self.rerank, self.reranker.as_ref())
            && idle(&self.rerank, self.text_reranker.as_ref());
        let vision = idle(&self.vision, self.vision_encoder.as_ref());
        if !embed && !rank && !vision {
            return None;
        }
        let mut kept = self.clone();
        if embed {
            kept.embedder = None;
            kept.embedding = cold("onnx", kept.embedding.model.take());
        }
        if rank {
            kept.reranker = None;
            kept.text_reranker = None;
            kept.rerank = cold("onnx", kept.rerank.model.take());
        }
        if vision {
            kept.vision_encoder = None;
            kept.vision = cold("onnx", kept.vision.model.take());
        }
        Some(kept)
    }

    fn holds_models(&self) -> bool {
        [&self.embedding, &self.rerank, &self.vision]
            .into_iter()
            .any(|status| status.backend == "onnx" && status.state == "ready")
    }

    pub fn text_embedder(&self) -> Option<Arc<dyn TextEmbedder>> {
        self.embedder.as_ref().map(|embedder| {
            Arc::new(IndexedTextEmbedder::new(Arc::clone(embedder))) as Arc<dyn TextEmbedder>
        })
    }

    pub fn status_json(&self) -> Value {
        json!({"embedding": self.embedding, "rerank": self.rerank, "vision": self.vision})
    }

    pub fn retriever(
        &self,
        data_dir: &Path,
        code_graph: Option<Arc<dyn CodeGraph>>,
    ) -> HybridRetriever {
        let mut retriever = HybridRetriever::new(GraphSource::in_data_dir(data_dir));
        if let Some(graph) = code_graph {
            retriever = retriever.with_code_graph(graph);
        }
        if let Some(embedder) = &self.embedder {
            retriever = retriever.with_embedder(Arc::clone(embedder));
        }
        if let Some(reranker) = &self.reranker {
            retriever = retriever.with_reranker(Arc::clone(reranker));
        }
        retriever
    }
}

pub struct RetrievalModels {
    data_dir: PathBuf,
    env: EnvReader,
    cache: Mutex<Option<Arc<LoadedModels>>>,
    loading: tokio::sync::Mutex<()>,
    generation: std::sync::atomic::AtomicU64,
    enabled: std::sync::atomic::AtomicBool,
    last_used: Mutex<Instant>,
    sweeping: Mutex<bool>,
}

fn process_env() -> EnvReader {
    Arc::new(|name: &str| std::env::var(name).ok())
}

impl RetrievalModels {
    pub fn new(data_dir: &Path) -> Self {
        Self {
            data_dir: data_dir.to_path_buf(),
            env: process_env(),
            cache: Mutex::new(None),
            loading: Default::default(),
            generation: Default::default(),
            enabled: std::sync::atomic::AtomicBool::new(true),
            last_used: Mutex::new(Instant::now()),
            sweeping: Mutex::new(false),
        }
    }

    pub fn set_enabled(&self, enabled: bool) {
        self.enabled
            .store(enabled, std::sync::atomic::Ordering::SeqCst);
        if !enabled {
            self.invalidate();
        }
    }

    pub fn is_enabled(&self) -> bool {
        self.enabled.load(std::sync::atomic::Ordering::SeqCst)
    }

    pub fn resident(&self) -> Option<Arc<LoadedModels>> {
        lock(&self.cache).clone()
    }

    pub fn with_env(mut self, env: EnvReader) -> Self {
        self.env = env;
        self
    }

    pub fn data_dir(&self) -> &Path {
        &self.data_dir
    }

    pub fn env(&self) -> EnvReader {
        Arc::clone(&self.env)
    }

    pub fn models_root(&self) -> PathBuf {
        models_root(&self.data_dir)
    }

    pub fn invalidate(&self) {
        let mut cache = lock(&self.cache);
        self.generation
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        *cache = None;
    }

    pub fn loaded(&self) -> Arc<LoadedModels> {
        lock(&self.cache)
            .clone()
            .unwrap_or_else(|| Arc::new(LoadedModels::unloaded()))
    }

    pub fn observed(&self) -> LoadedModels {
        let mut models = (*self.loaded()).clone();
        if !self.is_enabled() {
            return models;
        }
        if models.embedding.state == "unloaded" {
            models.embedding =
                match EmbeddingBackend::parse(self.var(EMBEDDING_BACKEND_ENV).as_deref()) {
                    EmbeddingBackend::Native => self.cold_status(ModelKind::Embedding),
                    EmbeddingBackend::Http => match self.http_config() {
                        Ok(_) => cold("http", None),
                        Err(error) => BackendStatus::failed("http", &error),
                    },
                    EmbeddingBackend::Off => BackendStatus::new("none", "disabled"),
                };
        }
        if models.rerank.state == "unloaded" {
            models.rerank = self.cold_status(ModelKind::Reranker);
        }
        if models.vision.state == "unloaded" {
            models.vision = self.cold_status(ModelKind::Vision);
        }
        models
    }

    fn cold_status(&self, kind: ModelKind) -> BackendStatus {
        match active_dir(&self.data_dir, kind).and_then(|dir| read_manifest(&dir)) {
            Ok(manifest) => cold("onnx", Some(manifest.name)),
            Err(error) => BackendStatus::failed("onnx", &error),
        }
    }

    pub fn vision_identity(&self) -> Option<(String, usize)> {
        if let Some(encoder) = &self.loaded().vision_encoder {
            return Some((encoder.model_id(), encoder.dimensions()));
        }
        if self.observed().vision.state != "unloaded" || !self.is_enabled() {
            return None;
        }
        active_dir(&self.data_dir, ModelKind::Vision)
            .and_then(|dir| read_manifest(&dir))
            .ok()
            .map(|manifest| (vision_model_id(&manifest), manifest.dimensions))
    }

    pub async fn current(self: &Arc<Self>) -> Arc<LoadedModels> {
        self.demand(true, true, true).await
    }
    pub(crate) async fn text(self: &Arc<Self>) -> Arc<LoadedModels> {
        self.demand(true, true, false).await
    }
    pub(super) async fn demand(
        self: &Arc<Self>,
        embed: bool,
        rank: bool,
        vision: bool,
    ) -> Arc<LoadedModels> {
        let _guard = self.loading.lock().await;
        *lock(&self.last_used) = Instant::now();
        let generation = self.generation.load(std::sync::atomic::Ordering::SeqCst);
        if !self.is_enabled() {
            return Arc::new(LoadedModels::unloaded());
        }
        let cached = self.loaded();
        let embed = embed && cached.embedding.state == "unloaded";
        let rank = rank && cached.rerank.state == "unloaded";
        let vision = vision && cached.vision.state == "unloaded";
        if !embed && !rank && !vision {
            return cached;
        }
        let this = Arc::clone(self);
        let loaded = match tokio::task::spawn_blocking(move || {
            this.load_requested((*cached).clone(), embed, rank, vision)
        })
        .await
        {
            Ok(loaded) => Arc::new(loaded),
            Err(error) => {
                let failure = HarnessError::internal(format!("model load task: {error}"));
                return Arc::new(LoadedModels {
                    embedder: None,
                    reranker: None,
                    text_reranker: None,
                    vision_encoder: None,
                    embedding: BackendStatus::failed("onnx", &failure),
                    rerank: BackendStatus::failed("onnx", &failure),
                    vision: BackendStatus::failed("onnx", &failure),
                });
            }
        };
        let mut cache = lock(&self.cache);
        if generation != self.generation.load(std::sync::atomic::Ordering::SeqCst) {
            return Arc::new(LoadedModels::unloaded());
        }
        *cache = Some(Arc::clone(&loaded));
        drop(cache);
        *lock(&self.last_used) = Instant::now();
        if loaded.holds_models() {
            sweep_while_resident("host.retrieval_idle", self, SWEEP_PERIOD);
        }
        loaded
    }

    /// Puts away the local models that have rested for `allowed` and that no caller still holds.
    fn put_away(&self, allowed: Duration) -> bool {
        let Ok(_loading) = self.loading.try_lock() else {
            return false;
        };
        if lock(&self.last_used).elapsed() < allowed {
            return false;
        }
        let mut cache = lock(&self.cache);
        let kept = cache
            .as_ref()
            .filter(|models| Arc::strong_count(models) == 1)
            .and_then(|models| models.without_idle_models());
        match kept {
            Some(kept) => {
                *cache = Some(Arc::new(kept));
                true
            }
            None => false,
        }
    }

    fn var(&self, name: &str) -> Option<String> {
        (self.env)(name).filter(|value| !value.trim().is_empty())
    }

    pub fn load(&self) -> LoadedModels {
        self.load_requested(LoadedModels::unloaded(), true, true, true)
    }
    fn load_requested(
        &self,
        mut models: LoadedModels,
        embed: bool,
        rank: bool,
        vision: bool,
    ) -> LoadedModels {
        let preference = provider_preference(self.var(ONNX_PROVIDER_ENV).as_deref());
        if embed {
            (models.embedder, models.embedding) =
                match EmbeddingBackend::parse(self.var(EMBEDDING_BACKEND_ENV).as_deref()) {
                    EmbeddingBackend::Native => self.native_embedder(preference),
                    EmbeddingBackend::Http => self.http_embedder(),
                    EmbeddingBackend::Off => (None, BackendStatus::new("none", "disabled")),
                };
        }
        if rank {
            let (native, rerank) = self.native_reranker(preference);
            models.reranker = native
                .clone()
                .map(|native| Arc::new(native) as Arc<dyn Reranker>);
            models.text_reranker = native
                .map(|native| Arc::new(NativeTextReranker::new(native)) as Arc<dyn TextReranker>);
            models.rerank = rerank;
        }
        if vision {
            (models.vision_encoder, models.vision) = self.native_vision(preference);
        }
        models
    }

    fn native_vision(
        &self,
        preference: ProviderPreference,
    ) -> (Option<Arc<dyn VisionEncoder>>, BackendStatus) {
        match active_dir(&self.data_dir, ModelKind::Vision)
            .and_then(|dir| OrtVisionEncoder::open(&dir, preference))
        {
            Ok(encoder) => {
                let status = BackendStatus::ready(
                    "onnx",
                    encoder.manifest().name.clone(),
                    Some(&encoder.report()),
                );
                (Some(Arc::new(encoder)), status)
            }
            Err(error) => (None, BackendStatus::failed("onnx", &error)),
        }
    }

    fn native_embedder(
        &self,
        preference: ProviderPreference,
    ) -> (Option<Arc<dyn IndexedEmbedder>>, BackendStatus) {
        match active_dir(&self.data_dir, ModelKind::Embedding)
            .and_then(|dir| OrtEmbedder::open(&dir, preference))
        {
            Ok(embedder) => {
                let status = BackendStatus::ready(
                    "onnx",
                    embedder.manifest().name.clone(),
                    Some(&embedder.report()),
                );
                (Some(Arc::new(embedder)), status)
            }
            Err(error) => (None, BackendStatus::failed("onnx", &error)),
        }
    }

    fn native_reranker(
        &self,
        preference: ProviderPreference,
    ) -> (Option<OrtReranker>, BackendStatus) {
        match active_dir(&self.data_dir, ModelKind::Reranker)
            .and_then(|dir| OrtReranker::open(&dir, preference))
        {
            Ok(reranker) => {
                let status = BackendStatus::ready(
                    "onnx",
                    reranker.manifest().name.clone(),
                    Some(&reranker.report()),
                );
                (Some(reranker), status)
            }
            Err(error) => (None, BackendStatus::failed("onnx", &error)),
        }
    }

    fn http_config(&self) -> HarnessResult<HttpEmbedding> {
        let provider = self.var("LATTICEAI_EMBEDDING_PROVIDER").unwrap_or_default();
        let protocol = match provider.trim().to_ascii_lowercase().as_str() {
            "ollama" => Protocol::Ollama,
            "openai" | "openai-compatible" | "openai_compatible" => Protocol::OpenAi,
            _ => {
                return Err(HarnessError::invalid(
                    "LATTICEAI_HARNESS_EMBEDDING=http needs LATTICEAI_EMBEDDING_PROVIDER=ollama or openai",
                ))
            }
        };
        let dimensions = self
            .var("LATTICEAI_VECTOR_DIM")
            .and_then(|raw| raw.trim().parse::<usize>().ok())
            .filter(|dim| *dim > 0)
            .ok_or_else(|| {
                HarnessError::invalid("LATTICEAI_HARNESS_EMBEDDING=http needs LATTICEAI_VECTOR_DIM")
            })?;
        let (default_url, default_model) = match protocol {
            Protocol::Ollama => ("http://127.0.0.1:11434", "nomic-embed-text"),
            Protocol::OpenAi => ("https://api.openai.com/v1", "text-embedding-3-small"),
        };
        let endpoint = self
            .var("LATTICEAI_EMBEDDING_BASE_URL")
            .unwrap_or_else(|| default_url.into());
        let model = self
            .var("LATTICEAI_EMBEDDING_MODEL")
            .unwrap_or_else(|| default_model.into());
        let key = self.var("LATTICEAI_EMBEDDING_API_KEY").unwrap_or_default();
        HttpEmbedding::new(
            protocol,
            &endpoint,
            model,
            key,
            dimensions,
            Duration::from_secs(30),
        )
    }

    fn http_embedder(&self) -> (Option<Arc<dyn IndexedEmbedder>>, BackendStatus) {
        match self.http_config() {
            Ok(embedder) => {
                let status = BackendStatus::ready("http", embedder.index_model_id(), None);
                (Some(Arc::new(embedder)), status)
            }
            Err(error) => (None, BackendStatus::failed("http", &error)),
        }
    }
}

impl Shelf for RetrievalModels {
    fn sweeping(&self) -> &Mutex<bool> {
        &self.sweeping
    }

    fn sweep_idle(&self) -> bool {
        self.put_away(EcoScheduler::process().profile().onnx_idle);
        self.loaded().holds_models()
    }
}

struct RetrievalModelSource {
    models: Arc<RetrievalModels>,
}

impl TextModelSource for RetrievalModelSource {
    fn embedder(&self) -> ModelFuture<'_, Option<Arc<dyn TextEmbedder>>> {
        Box::pin(async move { self.models.demand(true, false, false).await.text_embedder() })
    }

    fn reranker(&self) -> ModelFuture<'_, Option<Arc<dyn TextReranker>>> {
        Box::pin(async move {
            self.models
                .demand(false, true, false)
                .await
                .text_reranker
                .clone()
        })
    }
}

pub fn text_models(models: &Arc<RetrievalModels>) -> TextModels {
    TextModels::from_source(Arc::new(RetrievalModelSource {
        models: Arc::clone(models),
    }))
}

#[cfg(test)]
#[tokio::test]
async fn constructing_text_sources_leaves_models_cold() {
    let dir = tempfile::tempdir().unwrap();
    let models = Arc::new(RetrievalModels::new(dir.path()));
    let _source = text_models(&models);
    tokio::task::yield_now().await;
    assert!(models.resident().is_none());
    let loaded = models.demand(true, false, false).await;
    assert_eq!(loaded.vision.state, "unloaded");
    assert_eq!(loaded.rerank.state, "unloaded");
}

#[cfg(test)]
#[test]
fn a_cold_status_tells_missing_models_from_installed_ones_without_loading() {
    let dir = tempfile::tempdir().unwrap();
    let models = RetrievalModels::new(dir.path()).with_env(Arc::new(|_: &str| None));
    let missing = models.observed();
    for status in [&missing.embedding, &missing.rerank, &missing.vision] {
        assert_eq!(status.backend, "onnx");
        assert_eq!(status.state, "not_installed");
    }
    assert!(models.vision_identity().is_none());

    let root = models.models_root();
    let installed = root.join("tiny-vision");
    std::fs::create_dir_all(&installed).unwrap();
    let digest = "a".repeat(64);
    let manifest = json!({
        "name": "tiny-vision", "kind": "vision", "dimensions": 3, "max_length": 16,
        "image": {"size": 8, "resize": "squash", "mean": [0.5, 0.5, 0.5], "std": [0.5, 0.5, 0.5]},
        "files": [
            {"path": "model.onnx", "url": "https://example.com/model.onnx", "sha256": digest},
            {"path": "text_model.onnx", "url": "https://example.com/text.onnx", "sha256": digest},
            {"path": "tokenizer.json", "url": "https://example.com/t.json", "sha256": digest},
        ],
    });
    std::fs::write(
        installed.join(lattice_rag::onnx::MANIFEST_FILE),
        manifest.to_string(),
    )
    .unwrap();
    lattice_rag::onnx::activate(&root, ModelKind::Vision, "tiny-vision").unwrap();
    let cold = models.observed();
    assert_eq!(cold.vision.state, "unloaded", "{:?}", cold.vision);
    assert_eq!(cold.vision.model.as_deref(), Some("tiny-vision"));
    assert_eq!(cold.rerank.state, "not_installed");
    assert_eq!(
        models.vision_identity(),
        Some(("onnx-vision:tiny-vision:3".to_string(), 3))
    );
    assert!(models.resident().is_none());
}

#[cfg(test)]
#[tokio::test]
async fn a_rested_model_is_put_away_once_nobody_holds_it() {
    let dir = tempfile::tempdir().unwrap();
    let models = Arc::new(RetrievalModels::new(dir.path()));
    let embedder: Arc<dyn IndexedEmbedder> = Arc::new(lattice_rag::embed::HashEmbedder::new(8));
    let mut resident = LoadedModels::unloaded();
    resident.embedder = Some(Arc::clone(&embedder));
    resident.embedding = BackendStatus::ready("onnx", "tiny-text".into(), None);
    *lock(&models.cache) = Some(Arc::new(resident));

    assert!(!models.put_away(Duration::from_secs(3600)));
    assert!(!models.put_away(Duration::ZERO), "a caller still holds it");
    drop(embedder);
    assert!(models.put_away(Duration::ZERO));
    let rested = models.loaded();
    assert!(rested.embedder.is_none());
    assert_eq!(rested.embedding.state, "unloaded");
    assert_eq!(rested.embedding.model.as_deref(), Some("tiny-text"));
    assert!(!models.put_away(Duration::ZERO));
}

#[cfg(test)]
#[test]
fn a_remote_model_is_never_put_away() {
    let mut remote = LoadedModels::unloaded();
    remote.embedder = Some(Arc::new(lattice_rag::embed::HashEmbedder::new(8)));
    remote.embedding = BackendStatus::ready("http", "far-text".into(), None);
    assert!(remote.without_idle_models().is_none());
    assert!(!remote.holds_models());
}

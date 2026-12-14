use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use lattice_base::runtime::lock;
use lattice_harness_api::retrieval::{CodeGraph, Reranker};
use lattice_harness_api::{HarnessError, HarnessResult};
use lattice_knowledge::embed_http::Protocol;
use lattice_knowledge::text_models::{
    ModelFuture, TextEmbedder, TextModelSource, TextModels, TextReranker,
};
use lattice_rag::embed::IndexedEmbedder;
use lattice_rag::onnx::{
    active_dir, models_root, ModelKind, OrtEmbedder, OrtReranker, OrtVisionEncoder,
    ProviderPreference, SessionReport, VisionEncoder,
};
use lattice_rag::{
    GraphSource, HttpEmbedding, HybridRetriever, IndexedTextEmbedder, NativeTextReranker,
};
use serde::Serialize;
use serde_json::{json, Value};

pub const EMBEDDING_BACKEND_ENV: &str = "LATTICEAI_HARNESS_EMBEDDING";
pub const ONNX_PROVIDER_ENV: &str = "LATTICEAI_ONNX_PROVIDER";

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
        let pending = BackendStatus {
            detail: Some("retrieval models have not been loaded yet".into()),
            ..BackendStatus::new("none", "unloaded")
        };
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
    enabled: std::sync::atomic::AtomicBool,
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
            enabled: std::sync::atomic::AtomicBool::new(true),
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
        *lock(&self.cache) = None;
    }

    pub fn loaded(&self) -> Arc<LoadedModels> {
        lock(&self.cache)
            .clone()
            .unwrap_or_else(|| Arc::new(LoadedModels::unloaded()))
    }

    pub async fn current(self: &Arc<Self>) -> Arc<LoadedModels> {
        if !self.is_enabled() {
            return Arc::new(LoadedModels::unloaded());
        }
        if let Some(loaded) = lock(&self.cache).clone() {
            return loaded;
        }
        let this = Arc::clone(self);
        let loaded = match tokio::task::spawn_blocking(move || this.load()).await {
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
        *lock(&self.cache) = Some(Arc::clone(&loaded));
        loaded
    }

    fn var(&self, name: &str) -> Option<String> {
        (self.env)(name).filter(|value| !value.trim().is_empty())
    }

    pub fn load(&self) -> LoadedModels {
        let preference = provider_preference(self.var(ONNX_PROVIDER_ENV).as_deref());
        let (embedder, embedding) =
            match EmbeddingBackend::parse(self.var(EMBEDDING_BACKEND_ENV).as_deref()) {
                EmbeddingBackend::Native => self.native_embedder(preference),
                EmbeddingBackend::Http => self.http_embedder(),
                EmbeddingBackend::Off => (None, BackendStatus::new("none", "disabled")),
            };
        let (native, rerank) = self.native_reranker(preference);
        let reranker = native
            .clone()
            .map(|native| Arc::new(native) as Arc<dyn Reranker>);
        let text_reranker =
            native.map(|native| Arc::new(NativeTextReranker::new(native)) as Arc<dyn TextReranker>);
        let (vision_encoder, vision) = self.native_vision(preference);
        LoadedModels {
            embedder,
            reranker,
            text_reranker,
            vision_encoder,
            embedding,
            rerank,
            vision,
        }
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

struct RetrievalModelSource {
    models: Arc<RetrievalModels>,
}

impl TextModelSource for RetrievalModelSource {
    fn embedder(&self) -> ModelFuture<'_, Option<Arc<dyn TextEmbedder>>> {
        Box::pin(async move { self.models.current().await.text_embedder() })
    }

    fn reranker(&self) -> ModelFuture<'_, Option<Arc<dyn TextReranker>>> {
        Box::pin(async move { self.models.current().await.text_reranker.clone() })
    }
}

pub fn text_models(models: &Arc<RetrievalModels>) -> TextModels {
    TextModels::from_source(Arc::new(RetrievalModelSource {
        models: Arc::clone(models),
    }))
}

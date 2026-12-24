use std::time::Duration;

use lattice_base::embeddings::LocalEmbeddingModel;
use lattice_egress::embed_http::{HttpEmbedder, Protocol};
use lattice_egress::llm_http::TransportError;
use lattice_harness_api::retrieval::{EmbedKind, Embedder};
use lattice_harness_api::{BoxFuture, HarnessError, HarnessResult};

pub trait IndexedEmbedder: Embedder {
    fn index_model_id(&self) -> String;
    fn is_hash_fallback(&self) -> bool;
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HashEmbedder {
    model: LocalEmbeddingModel,
}

impl HashEmbedder {
    pub fn new(dimensions: usize) -> Self {
        Self {
            model: LocalEmbeddingModel::new(dimensions.max(1)),
        }
    }

    pub fn from_model(model: LocalEmbeddingModel) -> Self {
        Self { model }
    }

    pub fn model(&self) -> &LocalEmbeddingModel {
        &self.model
    }
}

impl Default for HashEmbedder {
    fn default() -> Self {
        Self::from_model(LocalEmbeddingModel::default())
    }
}

impl Embedder for HashEmbedder {
    fn dimensions(&self) -> usize {
        self.model.dim()
    }

    fn embed<'a>(
        &'a self,
        texts: Vec<String>,
        _kind: EmbedKind,
    ) -> BoxFuture<'a, HarnessResult<Vec<Vec<f32>>>> {
        Box::pin(async move {
            Ok(texts
                .iter()
                .map(|text| to_f32(&self.model.embed(text)))
                .collect())
        })
    }
}

impl IndexedEmbedder for HashEmbedder {
    fn index_model_id(&self) -> String {
        self.model.model_id().to_string()
    }

    fn is_hash_fallback(&self) -> bool {
        true
    }
}

pub struct HttpEmbedding {
    inner: HttpEmbedder,
    provider: &'static str,
    model: String,
    dimensions: usize,
}

impl HttpEmbedding {
    pub fn new(
        protocol: Protocol,
        endpoint: &str,
        model: impl Into<String>,
        api_key: impl Into<String>,
        dimensions: usize,
        timeout: Duration,
    ) -> HarnessResult<Self> {
        if dimensions == 0 {
            return Err(HarnessError::invalid(
                "embedding dimensions must be positive",
            ));
        }
        let model = model.into();
        let inner = HttpEmbedder::new(
            protocol,
            endpoint,
            model.clone(),
            api_key,
            Some(dimensions),
            timeout,
        )
        .map_err(transport_error)?;
        let provider = match protocol {
            Protocol::Ollama => "ollama",
            Protocol::OpenAi => "openai",
        };
        Ok(Self {
            inner,
            provider,
            model,
            dimensions,
        })
    }
}

impl Embedder for HttpEmbedding {
    fn dimensions(&self) -> usize {
        self.dimensions
    }

    fn embed<'a>(
        &'a self,
        texts: Vec<String>,
        _kind: EmbedKind,
    ) -> BoxFuture<'a, HarnessResult<Vec<Vec<f32>>>> {
        Box::pin(async move {
            if texts.is_empty() {
                return Ok(Vec::new());
            }
            let embeddings = self.inner.embed(&texts).await.map_err(transport_error)?;
            if embeddings.vectors.len() != texts.len()
                || embeddings
                    .vectors
                    .iter()
                    .any(|row| row.len() != self.dimensions)
            {
                return Err(HarnessError::backend(
                    "embedding",
                    "embedding endpoint returned vectors of the wrong shape",
                    false,
                ));
            }
            Ok(embeddings.vectors.iter().map(|row| to_f32(row)).collect())
        })
    }
}

impl IndexedEmbedder for HttpEmbedding {
    fn index_model_id(&self) -> String {
        format!("{}:{}:{}", self.provider, self.model, self.dimensions)
    }

    fn is_hash_fallback(&self) -> bool {
        false
    }
}

pub fn transport_error(error: TransportError) -> HarnessError {
    let transient = match &error {
        TransportError::HeadersTimeout
        | TransportError::IdleTimeout
        | TransportError::Connection => true,
        TransportError::Rejected(status) => matches!(*status, 408 | 425 | 429) || *status >= 500,
        TransportError::Endpoint
        | TransportError::Refused
        | TransportError::Model
        | TransportError::InvalidResponse
        | TransportError::Provider
        | TransportError::Limit
        | TransportError::UnsupportedImage => false,
    };
    HarnessError::backend("embedding", error.to_string(), transient)
}

fn to_f32(row: &[f64]) -> Vec<f32> {
    row.iter().map(|value| *value as f32).collect()
}

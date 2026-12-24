use std::fmt;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use serde_json::{json, Value};

use crate::embed_http::Embedder as ConfiguredEmbedder;
use lattice_base::inference::embedding_contract::EmbeddingIndexContract;

pub type ModelFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

pub const EMBEDDING_UNAVAILABLE: &str = "no native embedding model is installed";
pub const RERANKER_UNAVAILABLE: &str = "no native reranker model is installed";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TextPurpose {
    Query,
    Passage,
}

impl TextPurpose {
    pub fn parse(raw: &str) -> Self {
        if raw.trim().eq_ignore_ascii_case("query") {
            Self::Query
        } else {
            Self::Passage
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TextModelError {
    Unavailable(String),
    Failed { message: String, transient: bool },
}

impl TextModelError {
    pub fn failed(message: impl Into<String>, transient: bool) -> Self {
        Self::Failed {
            message: message.into(),
            transient,
        }
    }

    pub fn is_unavailable(&self) -> bool {
        matches!(self, Self::Unavailable(_))
    }

    pub fn is_transient(&self) -> bool {
        matches!(
            self,
            Self::Failed {
                transient: true,
                ..
            }
        )
    }
}

impl fmt::Display for TextModelError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unavailable(reason) => write!(formatter, "embedding unavailable: {reason}"),
            Self::Failed { message, .. } => formatter.write_str(message),
        }
    }
}

impl std::error::Error for TextModelError {}

#[derive(Debug, Clone, PartialEq)]
pub struct TextEmbeddings {
    pub contract: EmbeddingIndexContract,
    pub vectors: Vec<Vec<f64>>,
}

impl TextEmbeddings {
    pub fn model_id(&self) -> &str {
        &self.contract.model_id
    }

    pub fn dimension(&self) -> usize {
        self.contract.dimension
    }

    pub fn is_hash_fallback(&self) -> bool {
        self.contract.is_hash_fallback()
    }

    pub fn payload(&self) -> Value {
        json!({
            "vectors": self.vectors,
            "model_id": self.contract.model_id,
            "dim": self.contract.dimension,
            "provider": self.contract.provider,
            "contract": self.contract,
        })
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct TextScores {
    pub model_id: String,
    pub scores: Vec<f64>,
}

pub trait TextEmbedder: Send + Sync {
    fn provider(&self) -> String;
    fn model_id(&self) -> String;
    fn dimensions(&self) -> usize;
    fn embed(
        &self,
        texts: Vec<String>,
        purpose: TextPurpose,
    ) -> ModelFuture<'_, Result<Vec<Vec<f64>>, TextModelError>>;

    /// Embeds texts of the graph. `items` names the node or chunk of each text, for an embedder
    /// that has to know what it works on.
    fn embed_items(
        &self,
        items: Vec<String>,
        texts: Vec<String>,
        purpose: TextPurpose,
    ) -> ModelFuture<'_, Result<Vec<Vec<f64>>, TextModelError>> {
        drop(items);
        self.embed(texts, purpose)
    }
}

pub trait TextReranker: Send + Sync {
    fn model_id(&self) -> String;
    fn score(
        &self,
        query: String,
        documents: Vec<String>,
    ) -> ModelFuture<'_, Result<Vec<f64>, TextModelError>>;
}

pub trait TextModelSource: Send + Sync {
    fn embedder(&self) -> ModelFuture<'_, Option<Arc<dyn TextEmbedder>>>;
    fn reranker(&self) -> ModelFuture<'_, Option<Arc<dyn TextReranker>>>;
}

pub type EmbedFn = Arc<
    dyn Fn(Vec<String>, TextPurpose) -> ModelFuture<'static, Result<Vec<Vec<f64>>, TextModelError>>
        + Send
        + Sync,
>;
pub type ScoreFn = Arc<
    dyn Fn(String, Vec<String>) -> ModelFuture<'static, Result<Vec<f64>, TextModelError>>
        + Send
        + Sync,
>;

#[derive(Clone)]
pub struct FnEmbedder {
    provider: String,
    model_id: String,
    dimensions: usize,
    run: EmbedFn,
}

impl FnEmbedder {
    pub fn new(
        provider: impl Into<String>,
        model_id: impl Into<String>,
        dimensions: usize,
        run: EmbedFn,
    ) -> Self {
        Self {
            provider: provider.into(),
            model_id: model_id.into(),
            dimensions,
            run,
        }
    }
}

impl TextEmbedder for FnEmbedder {
    fn provider(&self) -> String {
        self.provider.clone()
    }

    fn model_id(&self) -> String {
        self.model_id.clone()
    }

    fn dimensions(&self) -> usize {
        self.dimensions
    }

    fn embed(
        &self,
        texts: Vec<String>,
        purpose: TextPurpose,
    ) -> ModelFuture<'_, Result<Vec<Vec<f64>>, TextModelError>> {
        (self.run)(texts, purpose)
    }
}

#[derive(Clone)]
pub struct FnReranker {
    model_id: String,
    run: ScoreFn,
}

impl FnReranker {
    pub fn new(model_id: impl Into<String>, run: ScoreFn) -> Self {
        Self {
            model_id: model_id.into(),
            run,
        }
    }
}

impl TextReranker for FnReranker {
    fn model_id(&self) -> String {
        self.model_id.clone()
    }

    fn score(
        &self,
        query: String,
        documents: Vec<String>,
    ) -> ModelFuture<'_, Result<Vec<f64>, TextModelError>> {
        (self.run)(query, documents)
    }
}

struct FixedModels {
    embedder: Option<Arc<dyn TextEmbedder>>,
    reranker: Option<Arc<dyn TextReranker>>,
}

impl TextModelSource for FixedModels {
    fn embedder(&self) -> ModelFuture<'_, Option<Arc<dyn TextEmbedder>>> {
        let embedder = self.embedder.clone();
        Box::pin(async move { embedder })
    }

    fn reranker(&self) -> ModelFuture<'_, Option<Arc<dyn TextReranker>>> {
        let reranker = self.reranker.clone();
        Box::pin(async move { reranker })
    }
}

#[derive(Clone)]
pub struct TextModels {
    source: Option<Arc<dyn TextModelSource>>,
    configured_embedding: bool,
}

impl fmt::Debug for TextModels {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("TextModels")
            .field("installed", &self.source.is_some())
            .field("configured_embedding", &self.configured_embedding)
            .finish()
    }
}

impl Default for TextModels {
    fn default() -> Self {
        Self {
            source: None,
            configured_embedding: true,
        }
    }
}

impl TextModels {
    pub fn none() -> Self {
        Self::default()
    }

    pub fn from_source(source: Arc<dyn TextModelSource>) -> Self {
        Self {
            source: Some(source),
            configured_embedding: true,
        }
    }

    pub fn fixed(
        embedder: Option<Arc<dyn TextEmbedder>>,
        reranker: Option<Arc<dyn TextReranker>>,
    ) -> Self {
        Self::from_source(Arc::new(FixedModels { embedder, reranker }))
    }

    pub fn with_configured_embedding(mut self, enabled: bool) -> Self {
        self.configured_embedding = enabled;
        self
    }

    pub fn is_installed(&self) -> bool {
        self.source.is_some()
    }

    pub async fn embedder(&self) -> Option<Arc<dyn TextEmbedder>> {
        match &self.source {
            Some(source) => source.embedder().await,
            None => None,
        }
    }

    pub async fn reranker(&self) -> Option<Arc<dyn TextReranker>> {
        match &self.source {
            Some(source) => source.reranker().await,
            None => None,
        }
    }

    pub async fn has_embedder(&self) -> bool {
        self.configured_embedding_active() || self.embedder().await.is_some()
    }

    pub async fn active_embedding(&self) -> Option<EmbeddingIndexContract> {
        if self.configured_embedding {
            if let Some(Ok(configured)) = ConfiguredEmbedder::from_env() {
                return Some(configured.contract());
            }
        }
        let embedder = self.embedder().await?;
        Some(EmbeddingIndexContract::from_semantic(
            embedder.provider(),
            embedder.model_id(),
            embedder.dimensions(),
        ))
    }

    fn configured_embedding_active(&self) -> bool {
        self.configured_embedding && ConfiguredEmbedder::from_env().is_some()
    }

    pub async fn embed(
        &self,
        texts: &[String],
        purpose: TextPurpose,
    ) -> Result<TextEmbeddings, TextModelError> {
        self.embed_items(&[], texts, purpose).await
    }

    /// [`TextModels::embed`] for texts of the graph, with the node or chunk that each one is of.
    pub async fn embed_items(
        &self,
        items: &[String],
        texts: &[String],
        purpose: TextPurpose,
    ) -> Result<TextEmbeddings, TextModelError> {
        if self.configured_embedding {
            if let Some(configured) = ConfiguredEmbedder::from_env() {
                let configured =
                    configured.map_err(|error| TextModelError::failed(error.to_string(), false))?;
                let batch = configured
                    .embed(texts)
                    .await
                    .map_err(|error| TextModelError::failed(error.to_string(), false))?;
                return checked(batch.contract, batch.vectors, texts.len());
            }
        }
        let Some(embedder) = self.embedder().await else {
            return Err(TextModelError::Unavailable(EMBEDDING_UNAVAILABLE.into()));
        };
        let dimension = embedder.dimensions();
        let contract = EmbeddingIndexContract::from_semantic(
            embedder.provider(),
            embedder.model_id(),
            dimension,
        );
        if texts.is_empty() {
            return Ok(TextEmbeddings {
                contract,
                vectors: Vec::new(),
            });
        }
        let vectors = if items.is_empty() {
            embedder.embed(texts.to_vec(), purpose).await?
        } else {
            let named = embedder.embed_items(items.to_vec(), texts.to_vec(), purpose);
            named.await?
        };
        checked(contract, vectors, texts.len())
    }

    pub async fn rerank(
        &self,
        query: &str,
        documents: &[String],
    ) -> Result<TextScores, TextModelError> {
        let Some(reranker) = self.reranker().await else {
            return Err(TextModelError::Unavailable(RERANKER_UNAVAILABLE.into()));
        };
        let scores = reranker
            .score(query.to_string(), documents.to_vec())
            .await?;
        if scores.len() != documents.len() {
            return Err(TextModelError::failed(
                format!(
                    "reranker returned {} scores for {} documents",
                    scores.len(),
                    documents.len()
                ),
                false,
            ));
        }
        if scores.iter().any(|score| !score.is_finite()) {
            return Err(TextModelError::failed(
                "reranker score is not a finite number",
                false,
            ));
        }
        Ok(TextScores {
            model_id: reranker.model_id(),
            scores,
        })
    }
}

fn checked(
    contract: EmbeddingIndexContract,
    vectors: Vec<Vec<f64>>,
    expected: usize,
) -> Result<TextEmbeddings, TextModelError> {
    if contract.model_id.trim().is_empty() || contract.dimension == 0 {
        return Err(TextModelError::failed(
            "embedding model reported no model id or dimension",
            false,
        ));
    }
    if vectors.len() != expected {
        return Err(TextModelError::failed(
            format!(
                "embedding model returned {} vectors for {expected} texts",
                vectors.len()
            ),
            false,
        ));
    }
    for row in &vectors {
        if row.len() != contract.dimension || row.iter().any(|value| !value.is_finite()) {
            return Err(TextModelError::failed(
                format!(
                    "embedding model returned a vector that is not {} finite floats",
                    contract.dimension
                ),
                false,
            ));
        }
    }
    Ok(TextEmbeddings { contract, vectors })
}

#[cfg(test)]
#[path = "text_models_tests.rs"]
mod tests;

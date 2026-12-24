use std::sync::Arc;

use lattice_base::inference::embedding_contract::EmbeddingIndexContract;
use lattice_egress::text_models::{
    ModelFuture, TextEmbedder, TextModelError, TextPurpose, TextReranker,
};
use lattice_harness_api::retrieval::EmbedKind;
use lattice_harness_api::HarnessError;

use crate::embed::IndexedEmbedder;
use crate::onnx::OrtReranker;

pub fn model_error(error: HarnessError) -> TextModelError {
    match error {
        HarnessError::Unsupported { .. } => TextModelError::Unavailable(error.to_string()),
        other => TextModelError::failed(other.to_string(), other.is_transient()),
    }
}

#[derive(Clone)]
pub struct IndexedTextEmbedder {
    inner: Arc<dyn IndexedEmbedder>,
}

impl IndexedTextEmbedder {
    pub fn new(inner: Arc<dyn IndexedEmbedder>) -> Self {
        Self { inner }
    }
}

impl TextEmbedder for IndexedTextEmbedder {
    fn provider(&self) -> String {
        if self.inner.is_hash_fallback() {
            return "hash".into();
        }
        EmbeddingIndexContract::infer_provider(&self.inner.index_model_id())
    }

    fn model_id(&self) -> String {
        self.inner.index_model_id()
    }

    fn dimensions(&self) -> usize {
        self.inner.dimensions()
    }

    fn embed(
        &self,
        texts: Vec<String>,
        purpose: TextPurpose,
    ) -> ModelFuture<'_, Result<Vec<Vec<f64>>, TextModelError>> {
        let kind = match purpose {
            TextPurpose::Query => EmbedKind::Query,
            TextPurpose::Passage => EmbedKind::Document,
        };
        Box::pin(async move {
            let rows = self.inner.embed(texts, kind).await.map_err(model_error)?;
            Ok(rows
                .into_iter()
                .map(|row| row.into_iter().map(f64::from).collect())
                .collect())
        })
    }
}

#[derive(Clone, Debug)]
pub struct NativeTextReranker {
    inner: OrtReranker,
}

impl NativeTextReranker {
    pub fn new(inner: OrtReranker) -> Self {
        Self { inner }
    }
}

impl TextReranker for NativeTextReranker {
    fn model_id(&self) -> String {
        format!("onnx:{}", self.inner.manifest().name)
    }

    fn score(
        &self,
        query: String,
        documents: Vec<String>,
    ) -> ModelFuture<'_, Result<Vec<f64>, TextModelError>> {
        let inner = self.inner.clone();
        Box::pin(async move {
            if documents.is_empty() {
                return Ok(Vec::new());
            }
            let scores = lattice_base::resource::tasks::spawn_cpu(
                "onnx.rerank",
                lattice_base::resource::WorkClass::current_or(
                    lattice_base::resource::WorkClass::Interactive,
                ),
                move || inner.score_blocking(&query, &documents),
            )
            .await
            .map_err(|error| TextModelError::failed(format!("onnx rerank task: {error}"), true))?
            .map_err(model_error)?;
            Ok(scores.into_iter().map(f64::from).collect())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::embed::HashEmbedder;
    use lattice_egress::text_models::TextModels;

    #[tokio::test]
    async fn indexed_embedders_keep_their_index_identity() {
        let embedder = IndexedTextEmbedder::new(Arc::new(HashEmbedder::new(8)));
        assert_eq!(embedder.provider(), "hash");
        assert_eq!(embedder.model_id(), "lattice-local-hash-v1:8");
        assert_eq!(embedder.dimensions(), 8);
        let models =
            TextModels::fixed(Some(Arc::new(embedder)), None).with_configured_embedding(false);
        let batch = models
            .embed(&["kiln".to_string()], TextPurpose::Passage)
            .await
            .expect("embed");
        assert!(batch.is_hash_fallback());
        assert_eq!(batch.vectors[0].len(), 8);
    }

    #[test]
    fn harness_errors_keep_their_transient_flag() {
        assert!(model_error(HarnessError::unsupported("none")).is_unavailable());
        assert!(model_error(HarnessError::backend("embedding", "busy", true)).is_transient());
        assert!(!model_error(HarnessError::invalid("bad")).is_transient());
    }
}

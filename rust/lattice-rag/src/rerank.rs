use std::collections::BTreeMap;

use lattice_core::text_models::TextModels;
use lattice_harness_api::retrieval::{ChannelScore, Reranker, RetrievalChannel, RetrievedChunk};
use lattice_harness_api::{BoxFuture, HarnessError, HarnessResult};
use lattice_retrieval_engine::rerank::{rerank_matches, RerankConfig, RERANK_UNAVAILABLE};
use serde_json::{json, Value};

#[derive(Debug, Clone)]
pub struct ModelsReranker {
    models: TextModels,
    config: RerankConfig,
}

impl ModelsReranker {
    pub fn new(models: TextModels, config: RerankConfig) -> Self {
        Self { models, config }
    }

    pub fn config(&self) -> &RerankConfig {
        &self.config
    }
}

fn outcome_error(reason: &str, timeout_ms: u64) -> Option<HarnessError> {
    if reason.starts_with("rerank_timeout") {
        return Some(HarnessError::Timeout {
            operation: "rerank".into(),
            millis: timeout_ms,
        });
    }
    if reason == "rerank_disabled" || reason == RERANK_UNAVAILABLE {
        return Some(HarnessError::unsupported(reason));
    }
    if reason.starts_with("rerank_failed") {
        return Some(HarnessError::backend("rerank", reason, true));
    }
    if reason.starts_with("rerank_invalid") {
        return Some(HarnessError::backend("rerank", reason, false));
    }
    None
}

impl Reranker for ModelsReranker {
    fn rerank<'a>(
        &'a self,
        query: &'a str,
        chunks: Vec<RetrievedChunk>,
        top_k: usize,
    ) -> BoxFuture<'a, HarnessResult<Vec<RetrievedChunk>>> {
        Box::pin(async move {
            let mut matches: Vec<Value> = chunks
                .iter()
                .map(|chunk| {
                    json!({
                        "id": chunk.chunk_id.as_str(),
                        "title": chunk.context_header,
                        "text": chunk.text,
                    })
                })
                .collect();
            let outcome = rerank_matches(&self.models, query, &mut matches, &self.config).await;
            if !outcome.applied {
                let reason = outcome.reason.unwrap_or_default();
                let timeout_ms = u64::try_from(self.config.timeout.as_millis()).unwrap_or(u64::MAX);
                if let Some(error) = outcome_error(&reason, timeout_ms) {
                    return Err(error);
                }
                let mut unchanged = chunks;
                unchanged.truncate(top_k.max(1));
                return Ok(unchanged);
            }
            let mut by_id: BTreeMap<String, RetrievedChunk> = chunks
                .into_iter()
                .map(|chunk| (chunk.chunk_id.as_str().to_string(), chunk))
                .collect();
            let mut out = Vec::with_capacity(matches.len());
            for (position, item) in matches.iter().enumerate() {
                let Some(id) = item.get("id").and_then(Value::as_str) else {
                    continue;
                };
                let Some(mut chunk) = by_id.remove(id) else {
                    continue;
                };
                if let Some(score) = item.get("rerank_score").and_then(Value::as_f64) {
                    chunk.channel_scores.push(ChannelScore {
                        channel: RetrievalChannel::Rerank,
                        rank: u32::try_from(position + 1).unwrap_or(u32::MAX),
                        score: score as f32,
                    });
                }
                out.push(chunk);
            }
            out.truncate(top_k.max(1));
            Ok(out)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rerank_reasons_map_to_truthful_errors() {
        assert!(matches!(
            outcome_error("rerank_timeout_after_50ms", 50),
            Some(HarnessError::Timeout { millis: 50, .. })
        ));
        assert!(outcome_error("rerank_failed: session busy", 1)
            .expect("error")
            .is_transient());
        assert!(!outcome_error("rerank_invalid: bad", 1)
            .expect("error")
            .is_transient());
        assert!(matches!(
            outcome_error(RERANK_UNAVAILABLE, 1),
            Some(HarnessError::Unsupported { .. })
        ));
        assert!(outcome_error("rerank_too_few_candidates", 1).is_none());
    }
}

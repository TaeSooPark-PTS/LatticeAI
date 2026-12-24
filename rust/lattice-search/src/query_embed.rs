use std::sync::Arc;
use std::time::Duration;

use lattice_base::embeddings::QueryEmbeddingPlan;
use lattice_base::inference::embedding_contract::EmbeddingIndexContract;
use lattice_base::pytext::clean_text;
use lattice_base::store::Store;
use lattice_egress::text_models::{TextModelError, TextModels, TextPurpose};
use lattice_graph_store::graph_write::GraphWriter;
use rusqlite::Connection;

use crate::bm25::QueryVectorOverride;
use crate::fresh_chunks::{embed_fresh_chunks, pending_chunks};
use crate::policy::{resolve_policy, rewrite_query};
use crate::service::Scope;
use crate::vector_alignment::inspect_stored_embedding_models;

pub const DEFAULT_QUERY_EMBED_TIMEOUT_MS: u64 = 1_500;
pub const QUERY_EMBED_TIMEOUT_ENV: &str = "LATTICEAI_QUERY_EMBED_TIMEOUT_MS";

#[derive(Debug, Clone, Default)]
pub struct QueryEmbedResolution {
    pub semantic_contract: Option<EmbeddingIndexContract>,
    pub query_vector: Option<QueryVectorOverride>,
    pub degraded_reason: Option<String>,
}

impl QueryEmbedResolution {}

pub fn active_semantic_contract(conn: &Connection) -> Option<EmbeddingIndexContract> {
    if let Some(contract) = GraphWriter::read_index_contract(conn) {
        if contract.is_semantic() && !contract.model_id.is_empty() && contract.dimension > 0 {
            return Some(contract);
        }
        return None;
    }
    let stored = inspect_stored_embedding_models(conn).ok()?;
    let semantic = stored.into_iter().find(|row| {
        row.row_count > 0 && row.dim > 0 && !EmbeddingIndexContract::is_hash_model_id(&row.model_id)
    })?;
    Some(EmbeddingIndexContract::from_semantic(
        "semantic",
        &semantic.model_id,
        semantic.dim as usize,
    ))
}

pub fn effective_hybrid_query(query: &str, has_pinned_weights: bool) -> String {
    let trimmed = query.trim();
    if trimmed.is_empty() || has_pinned_weights {
        return trimmed.to_string();
    }
    let policy = resolve_policy(trimmed);
    if !policy.search_query.is_empty() && policy.search_query != trimmed {
        policy.search_query
    } else {
        trimmed.to_string()
    }
}

pub fn effective_graphrag_query(query: &str) -> String {
    let cleaned = clean_text(query);
    let (rewritten, _) = rewrite_query(&cleaned);
    if rewritten.trim().is_empty() {
        cleaned
    } else {
        rewritten
    }
}

fn query_embed_timeout() -> Duration {
    let ms = std::env::var(QUERY_EMBED_TIMEOUT_ENV)
        .ok()
        .and_then(|raw| raw.trim().parse::<u64>().ok())
        .unwrap_or(DEFAULT_QUERY_EMBED_TIMEOUT_MS)
        .clamp(50, 15_000);
    Duration::from_millis(ms)
}

fn degraded(contract: EmbeddingIndexContract, reason: String) -> QueryEmbedResolution {
    QueryEmbedResolution {
        semantic_contract: Some(contract),
        query_vector: None,
        degraded_reason: Some(reason),
    }
}

/// What the store says about its embeddings when a query starts.
#[derive(Debug, Clone, Default)]
pub struct SemanticIndex {
    contract: Option<EmbeddingIndexContract>,
    pending: Vec<(String, String)>,
}

impl SemanticIndex {
    pub fn read(conn: &Connection, scope: &Scope) -> Self {
        let contract = active_semantic_contract(conn);
        let pending = match contract {
            Some(_) => pending_chunks(conn, scope).unwrap_or_default(),
            None => Vec::new(),
        };
        Self { contract, pending }
    }
}

pub async fn resolve_query_embedding_in(
    index: SemanticIndex,
    models: &TextModels,
    query: &str,
) -> QueryEmbedResolution {
    let trimmed = query.trim().to_string();
    if trimmed.is_empty() {
        return QueryEmbedResolution::default();
    }
    let contract = match QueryEmbeddingPlan::for_contract(index.contract.as_ref()) {
        QueryEmbeddingPlan::Neural(active) => active,
        QueryEmbeddingPlan::LocalFallback(_) => return QueryEmbedResolution::default(),
    };
    let timeout = query_embed_timeout();
    let texts = [trimmed];
    let batch = match tokio::time::timeout(timeout, models.embed(&texts, TextPurpose::Query)).await
    {
        Err(_) => {
            return degraded(
                contract,
                format!("query_embed_timeout_after_{}ms", timeout.as_millis()),
            )
        }
        Ok(Err(TextModelError::Unavailable(_))) => {
            return degraded(contract, "query_embed_unavailable".into())
        }
        Ok(Err(error)) => return degraded(contract, format!("query_embed_failed: {error}")),
        Ok(Ok(batch)) => batch,
    };
    let is_hash_fallback = batch.is_hash_fallback();
    let model_id = batch.model_id().to_string();
    let Some(vector) = batch.vectors.into_iter().next() else {
        return degraded(contract, "query_embed_empty_vectors".into());
    };
    if let Some(reason) = contract.query_vector_mismatch(&model_id, vector.len()) {
        return degraded(contract, format!("query_embed_contract_mismatch: {reason}"));
    }
    let mut query_vector = QueryVectorOverride {
        model_id,
        vector,
        is_hash_fallback,
        fresh: Vec::new(),
    };
    embed_fresh_chunks(models, index.pending, &mut query_vector).await;
    QueryEmbedResolution {
        semantic_contract: Some(contract),
        query_vector: Some(query_vector),
        degraded_reason: None,
    }
}

/// Resolves the query vector and embeds the newest chunks of the scope that have none yet.
pub async fn resolve_query_embedding(
    store: &Arc<Store>,
    models: &TextModels,
    query: &str,
    scope: &Scope,
) -> QueryEmbedResolution {
    let trimmed = query.trim().to_string();
    if trimmed.is_empty() {
        return QueryEmbedResolution::default();
    }
    let store_ref = Arc::clone(store);
    let scope = scope.clone();
    let index = tokio::task::spawn_blocking(move || {
        store_ref.with_read_conn(|conn| Ok(SemanticIndex::read(conn, &scope)))
    })
    .await
    .ok()
    .and_then(Result::ok)
    .unwrap_or_default();

    resolve_query_embedding_in(index, models, &trimmed).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_or_hash_store_reports_no_semantic_contract() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("kg.sqlite");
        let store = Arc::new(Store::open(&db).unwrap());
        let _writer = GraphWriter::open(Arc::clone(&store), dir.path().join("blobs")).unwrap();
        let hash = EmbeddingIndexContract::from_hash("lattice-local-hash-v1", 384);
        let conn = Connection::open(&db).unwrap();
        conn.execute(
            "INSERT OR REPLACE INTO graph_meta(key, value) VALUES (?, ?)",
            rusqlite::params![
                "embedding_index_contract",
                serde_json::to_string(&hash).unwrap()
            ],
        )
        .unwrap();
        drop(conn);
        store
            .with_read_conn(|conn| {
                assert!(active_semantic_contract(conn).is_none());
                Ok(())
            })
            .unwrap();
    }

    #[test]
    fn semantic_contract_in_graph_meta_is_detected() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("kg.sqlite");
        let store = Arc::new(Store::open(&db).unwrap());
        let _writer = GraphWriter::open(Arc::clone(&store), dir.path().join("blobs")).unwrap();
        let gemma = EmbeddingIndexContract::from_semantic(
            "huggingface",
            "huggingface:google/embeddinggemma-2:768",
            768,
        );
        let conn = Connection::open(&db).unwrap();
        conn.execute(
            "INSERT OR REPLACE INTO graph_meta(key, value) VALUES (?, ?)",
            rusqlite::params![
                "embedding_index_contract",
                serde_json::to_string(&gemma).unwrap()
            ],
        )
        .unwrap();
        drop(conn);
        store
            .with_read_conn(|conn| {
                let detected = active_semantic_contract(conn).expect("semantic");
                assert_eq!(detected.model_id, gemma.model_id);
                assert_eq!(detected.dimension, 768);
                Ok(())
            })
            .unwrap();
    }
}

use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::{Duration, Instant};

use lattice_harness_api::retrieval::{
    CodeGraph, EmbedKind, Reranker, RetrievalChannel, RetrievalQuery, RetrievalResult,
    RetrievedChunk, Retriever,
};
use lattice_harness_api::{BoxFuture, HarnessResult};
use lattice_search::service::Scope;

use crate::channels::{search, DenseQuery, SearchPlan};
use crate::chunk::{apply_token_budget, Candidate};
use crate::embed::IndexedEmbedder;
use crate::rrf::ChannelRanking;
use crate::store::GraphSource;

const SYMBOL_TERMS: usize = 8;

pub fn query_scope(query: &RetrievalQuery) -> Scope {
    let workspace = query
        .workspace_id
        .as_deref()
        .map(str::trim)
        .filter(|id| !id.is_empty());
    let viewer = query
        .viewer
        .as_deref()
        .and_then(lattice_graph_store::viewer_scope::normalize_viewer);
    match (workspace, viewer) {
        (Some(id), viewer) => Scope {
            allowed_workspaces: lattice_graph_store::workspace_scope(Some(id), viewer.as_deref()),
            include_legacy_global: false,
        },
        (None, Some(viewer)) => Scope {
            allowed_workspaces: Some(lattice_graph_store::with_viewer(
                BTreeSet::from([lattice_graph_store::DEFAULT_WORKSPACE_ID.to_string()]),
                Some(&viewer),
            )),
            include_legacy_global: true,
        },
        (None, None) => Scope::default(),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HybridConfig {
    pub default_top_k: usize,
    pub candidate_pool: usize,
    pub rerank_timeout: Duration,
}

impl Default for HybridConfig {
    fn default() -> Self {
        Self {
            default_top_k: 10,
            candidate_pool: 50,
            rerank_timeout: Duration::from_millis(2_000),
        }
    }
}

#[derive(Clone)]
pub struct HybridRetriever {
    source: GraphSource,
    embedder: Option<Arc<dyn IndexedEmbedder>>,
    reranker: Option<Arc<dyn Reranker>>,
    code_graph: Option<Arc<dyn CodeGraph>>,
    config: HybridConfig,
}

impl HybridRetriever {
    pub fn new(source: GraphSource) -> Self {
        Self {
            source,
            embedder: None,
            reranker: None,
            code_graph: None,
            config: HybridConfig::default(),
        }
    }

    pub fn with_embedder(mut self, embedder: Arc<dyn IndexedEmbedder>) -> Self {
        self.embedder = Some(embedder);
        self
    }

    pub fn with_reranker(mut self, reranker: Arc<dyn Reranker>) -> Self {
        self.reranker = Some(reranker);
        self
    }

    pub fn with_code_graph(mut self, graph: Arc<dyn CodeGraph>) -> Self {
        self.code_graph = Some(graph);
        self
    }

    pub fn with_config(mut self, config: HybridConfig) -> Self {
        self.config = config;
        self
    }

    async fn dense_query(&self, text: &str) -> Option<DenseQuery> {
        let embedder = self.embedder.as_ref()?;
        let rows = embedder
            .embed(vec![text.to_string()], EmbedKind::Query)
            .await
            .ok()?;
        let row = rows.into_iter().next().filter(|row| !row.is_empty())?;
        Some(DenseQuery {
            model_id: embedder.index_model_id(),
            vector: row.into_iter().map(f64::from).collect(),
            hash_fallback: embedder.is_hash_fallback(),
        })
    }

    async fn symbol_ranking(&self, text: &str) -> Option<(ChannelRanking, Vec<Candidate>)> {
        let graph = self.code_graph.as_ref()?;
        let mut terms: Vec<String> = Vec::new();
        for term in text.split(|c: char| !(c.is_alphanumeric() || c == '_')) {
            if term.chars().count() >= 3 && !terms.iter().any(|seen| seen == term) {
                terms.push(term.to_string());
            }
        }
        terms.truncate(SYMBOL_TERMS);
        let mut ranking = ChannelRanking::new(RetrievalChannel::Symbol);
        let mut candidates = Vec::new();
        for term in &terms {
            let definitions = graph.definitions(term).await.ok()?;
            for symbol in definitions {
                let id = format!("symbol:{}:{}:{}", symbol.file, symbol.line, symbol.name);
                if candidates.iter().any(|c: &Candidate| c.id == id) {
                    continue;
                }
                ranking.push(id.clone(), 1.0);
                candidates.push(Candidate {
                    id,
                    parent_id: None,
                    title: symbol.file.clone(),
                    section: symbol.name.clone(),
                    text: symbol.signature.clone(),
                    source: format!("{}:{}", symbol.file, symbol.line),
                    node_type: "Symbol".into(),
                    metadata: Default::default(),
                });
            }
        }
        Some((ranking, candidates))
    }

    async fn rerank(
        &self,
        text: &str,
        chunks: Vec<RetrievedChunk>,
        top_k: usize,
        degraded: &mut BTreeSet<String>,
    ) -> Vec<RetrievedChunk> {
        let Some(reranker) = self.reranker.as_ref() else {
            degraded.insert("rerank".into());
            return chunks;
        };
        if chunks.len() < 2 {
            return chunks;
        }
        let call = reranker.rerank(text, chunks.clone(), top_k.max(chunks.len()));
        match tokio::time::timeout(self.config.rerank_timeout, call).await {
            Ok(Ok(reranked)) if !reranked.is_empty() => reranked,
            _ => {
                degraded.insert("rerank".into());
                chunks
            }
        }
    }
}

fn normalized_channels(query: &RetrievalQuery) -> (Vec<RetrievalChannel>, bool) {
    let mut channels: Vec<RetrievalChannel> = Vec::new();
    let mut rerank = query.rerank;
    for channel in &query.channels {
        if *channel == RetrievalChannel::Rerank {
            rerank = true;
        } else if !channels.contains(channel) {
            channels.push(*channel);
        }
    }
    if channels.is_empty() {
        channels = vec![RetrievalChannel::Bm25, RetrievalChannel::Dense];
    }
    (channels, rerank)
}

impl Retriever for HybridRetriever {
    fn retrieve<'a>(
        &'a self,
        query: RetrievalQuery,
    ) -> BoxFuture<'a, HarnessResult<RetrievalResult>> {
        Box::pin(async move {
            let started = Instant::now();
            let text = query.text.trim().to_string();
            if text.is_empty() {
                return Ok(RetrievalResult {
                    chunks: Vec::new(),
                    degraded: Vec::new(),
                    latency_ms: 0,
                });
            }
            let top_k = if query.top_k == 0 {
                self.config.default_top_k
            } else {
                query.top_k
            };
            let (channels, wants_rerank) = normalized_channels(&query);
            let mut degraded = BTreeSet::new();
            let dense = if channels.contains(&RetrievalChannel::Dense) {
                self.dense_query(&text).await
            } else {
                None
            };
            let mut extra = Vec::new();
            if channels.contains(&RetrievalChannel::Symbol) {
                match self.symbol_ranking(&text).await {
                    Some(found) => extra.push(found),
                    None => {
                        degraded.insert("symbol".to_string());
                    }
                }
            }
            let scope = query_scope(&query);
            let plan = SearchPlan {
                text: text.clone(),
                scope,
                channels,
                dense,
                pool: self.config.candidate_pool.max(top_k),
                filters: query.filters.clone(),
                expand_parents: query.expand_parents,
                extra,
            };
            let outcome = self.source.run(move |conn| search(conn, &plan)).await?;
            degraded.extend(outcome.degraded);
            let mut chunks = outcome.chunks;
            if wants_rerank {
                chunks = self.rerank(&text, chunks, top_k, &mut degraded).await;
            }
            chunks.truncate(top_k);
            let chunks = apply_token_budget(chunks, query.token_budget);
            Ok(RetrievalResult {
                chunks,
                degraded: degraded.into_iter().collect(),
                latency_ms: u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX),
            })
        })
    }
}

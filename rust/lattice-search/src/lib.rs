#![allow(clippy::needless_lifetimes, clippy::result_large_err)]

pub fn build_pattern(pattern: &str) -> fancy_regex::Regex {
    fancy_regex::Regex::new(pattern).expect("ported pattern must compile")
}

pub mod bm25;
mod channels;
pub mod clock;
pub mod communities;
pub mod context;
pub mod context_budget;
pub mod context_parents;
pub mod docgen;
pub mod docgen_context;
#[cfg(feature = "eval")]
pub mod eval;
pub mod expansion;
pub mod fresh_chunks;
pub mod graph_layout;
pub mod graph_reads;
pub mod grounding;
pub mod history;
pub mod hnsw;
pub mod hybrid;
pub mod keyword;
mod linked;
pub mod mmr;
pub mod native_hnsw;
pub mod neighborhood_synthesis;
mod neighbours;
pub mod policy;
pub mod query_embed;
pub mod query_plan;
pub mod rerank;
pub mod route;
pub mod self_model;
pub mod self_rag;
pub mod service;
pub mod service_hybrid;
pub mod shape;
pub mod state;
pub mod temporal;
mod trigrams;
pub mod vector;
pub mod vector_alignment;
pub mod vector_hnsw;

pub use bm25::{
    bm25f_graphrag_enabled, bm25f_score_nodes, bm25f_search, bm25f_search_with_options,
    cached_sidecar_stats, expand_knowledge_graph, expand_knowledge_graph_with_sidecar,
    expand_knowledge_graph_with_snapshot, global_bm25_sidecar_pool,
    hybrid_bm25_vector_graph_search, load_scoped_corpus, load_scoped_corpus_records,
    load_scoped_corpus_with_options, with_bm25_sidecar, with_bm25_sidecar_full_snapshot,
    with_bm25_sidecar_snapshot, Bm25SidecarIndex, Bm25fParams, Bm25fScoredNode, CorpusLoadOptions,
    GlobalBm25MemoryConsumer, GraphRagConfig, GraphRagOptions, GraphStructuralHit,
    KnowledgeLifecycleStatus, PostingEntry, QueryVectorOverride, ScopedNodeRecord,
    SidecarCachePool, SidecarCacheStats, DEFAULT_MAX_CACHE_BYTES, MAX_CACHED_SIDECARS,
};
pub use context::{assemble_context, ContextRequest};
pub use docgen::{context_for_query, multi_hop_context, search_for_document_generation};
pub use docgen_context::{
    format_sources_footnote, retrieve_context_for_generation, DocumentContextRequest,
};
pub use graph_reads::{relationship_search, traverse, RelationshipQuery, TraverseOptions};
pub use history::{history, HistoryScope};
pub use hybrid::{hybrid_search, HybridOptions};
pub use keyword::search;
pub use policy::{class_weights, classify_query, resolve_policy, rewrite_query, Policy};
pub use self_model::summary_for_prompt;
pub use service::{graph_search, vector_search_aligned_service, GraphSearchOptions};
pub use service_hybrid::{service_hybrid_search, LeaveOut, ServiceHybridOptions};
pub use vector::{
    vector_search, vector_search_aligned, StoredEmbeddingSummary, VectorProviderStatus,
    VectorQueryInput, VectorSearchOptions,
};

pub mod archive_limits;
pub mod bm25_stats;
pub mod cloud_budget;
pub mod correction_signals;
pub mod embed_http;
pub mod embedding_registry;
pub mod embeddings;
#[path = "entity_resolution.rs"]
pub mod entity_resolution;
#[path = "entity_resolution/mod.rs"]
pub mod entity_resolution_ext;
pub mod extract;
pub mod graph_integrity;
pub mod graph_write;
pub mod intern;
pub mod learning_loop;
pub mod numeric;
pub mod read;
pub mod scenario;
pub mod scenario_store;
pub mod task_spec;
pub mod temporal;
pub mod temporal_state;
pub mod text_models;
pub mod viewer_scope;

pub use embeddings::{FallbackTextEmbedder, LocalEmbeddingModel, DEFAULT_FALLBACK_DIM};
pub use graph_write::{
    read_lifecycle_from_metadata, IngestStatus, KnowledgeLifecycleMetadata,
    KnowledgeLifecycleState, KnowledgeLifecycleUpdate, LifecycleHistoryEntry,
};
pub use read::{
    column_json, filter_scoped_nodes, scoped_workspace_visible, sql_json, workspace_is_default,
    workspace_membership_sql, workspaces_of, NodeRow, VectorRow, DEFAULT_WORKSPACE_ID,
};
pub use viewer_scope::{scope_viewer, with_viewer, workspace_scope};

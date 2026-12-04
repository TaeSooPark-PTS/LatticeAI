pub mod archive_limits;
pub mod bm25_stats;
pub mod chat_layout;
pub mod cloud_budget;
pub mod correction_signals;
pub mod db;
pub mod embed_http;
pub mod embedding_contract;
pub mod embedding_registry;
pub mod embeddings;
#[path = "entity_resolution.rs"]
pub mod entity_resolution;
#[path = "entity_resolution/mod.rs"]
pub mod entity_resolution_ext;
pub mod graph_write;
pub mod integrity;
pub mod intern;
pub mod learning_loop;
pub mod llm_http;
pub mod messages;
pub mod numeric;
pub mod paths;
pub mod pytext;
pub mod read;
pub mod redact;
pub mod scenario;
pub mod scenario_store;
pub mod task_spec;
pub mod temporal;
pub mod temporal_state;
pub mod text_models;
pub mod viewer_scope;
pub mod worker;

pub use db::{open_read_only, CoreError};
pub use embeddings::{
    EmbeddingIndexContract, FallbackTextEmbedder, LocalEmbeddingModel, DEFAULT_FALLBACK_DIM,
};
pub use graph_write::pyaux::{sha256_bytes, sha256_text};
pub use graph_write::{
    read_lifecycle_from_metadata, IngestStatus, KnowledgeLifecycleMetadata,
    KnowledgeLifecycleState, KnowledgeLifecycleUpdate, LifecycleHistoryEntry,
};
pub use lattice_base::tokens;
pub use paths::{data_dir, graph_db_path, resolve_data_dir, DB_FILE_NAME};
pub use pytext::{clean_text, parse_iso, recency_score, round6, safe_loads, truncate_chars};
pub use read::{
    column_json, filter_scoped_nodes, scoped_workspace_visible, sql_json, workspace_is_default,
    workspace_membership_sql, workspaces_of, NodeRow, VectorRow, DEFAULT_WORKSPACE_ID,
};
pub use redact::{
    detect_sensitive_findings, is_secret_key, redact_pii_and_secrets, redact_pii_and_secrets_value,
    redact_pii_text, redact_secret_text, redact_secrets, redact_structure, SensitiveFinding,
    PII_REDACTION, REDACTION,
};
pub use viewer_scope::{scope_viewer, with_viewer, workspace_scope};

pub mod extract;

//! The knowledge graph's tables: the single writer, scoped reads, history and repair.

pub mod as_of;
pub mod bm25_stats;
pub mod cag;
pub mod cloud_budget;
pub mod correction_signals;
pub mod decision_store;
pub mod embedding_registry;
#[path = "entity_resolution.rs"]
pub mod entity_resolution;
#[path = "entity_resolution/mod.rs"]
pub mod entity_resolution_ext;
pub mod export_guard;
pub mod graph_integrity;
pub mod graph_write;
pub mod impact;
pub mod learning_loop;
pub mod node_terms;
pub mod read;
pub mod scenario_store;
pub mod task_spec_store;
pub mod temporal;
pub mod temporal_state;
pub mod viewer_scope;
pub mod withdrawals;

pub use graph_write::{
    capture_fence, graph_revision, inspect_seal, is_touch_trigger, prune_expired_outbox,
    prune_outbox, read_epoch, read_lineage, read_outbox, regenerate_lineage,
    register_graph_writer_functions, remove_touch_guards, serve_lineage, SealReport,
    EMBEDDINGS_TABLE,
};
pub use read::{
    column_json, filter_scoped_nodes, scoped_workspace_visible, sql_json, workspace_is_default,
    workspace_membership_sql, workspaces_of, NodeRow, VectorRow, DEFAULT_WORKSPACE_ID,
};
pub use viewer_scope::{scope_viewer, with_viewer, workspace_scope};
pub use withdrawals::{record_mark, retire_withdrawn};

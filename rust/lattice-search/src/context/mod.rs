use std::collections::{BTreeMap, BTreeSet};

use lattice_base::embeddings::LocalEmbeddingModel;
use lattice_base::pytext::truncate_chars;
use lattice_base::store::CoreError;
use lattice_base::tokens::{estimate_tokens, truncate_to_tokens};
use lattice_graph_store::graph_write::chunk_parents::ChunkParentRow;
use rusqlite::Connection;
use serde_json::{Map, Value};

use crate::history::{recent_chat, RecentChatOptions};
use crate::service::Scope;
use crate::service_hybrid::{service_hybrid_search, ServiceHybridOptions};
use crate::shape::truthy;

mod assemble;
mod citations;
mod evidence;
mod window;

pub use assemble::*;
pub use citations::*;
pub use window::*;

#[derive(Debug, Clone, Default)]
pub struct RecentRequest {
    pub limit: Option<i64>,
    pub include_image_missing_replies: Option<bool>,
    pub user_email: Option<String>,
    pub conversation_id: Option<String>,
    pub workspace_id: Option<String>,
}

#[derive(Debug, Clone, Default)]
pub struct ContextRequest {
    pub query: String,
    pub budget: i64,
    pub memory_limit: i64,
    pub knowledge_limit: i64,
    pub memories: Option<Value>,
    pub artifacts: Option<Value>,
    pub knowledge: bool,
    pub notes: Option<String>,
    pub recent: Option<RecentRequest>,
    pub user_email: Option<String>,
    pub conversation_id: Option<String>,
    pub workspace_id: Option<String>,
    pub viewer: Option<String>,
    pub now_secs: f64,
    pub query_embedding: Option<crate::bm25::QueryVectorOverride>,
    pub semantic_degraded: Option<String>,
    pub knowledge_payload: Option<Value>,
    pub density_aware: bool,
    pub temporal: Option<crate::temporal::TemporalRanking>,
    pub as_of: Option<String>,
    pub sub_queries: Vec<String>,
    pub annotate_temporal: bool,
    /// Records that count as if they were not there.
    pub leave_out: Option<crate::LeaveOut>,
}

pub const SUB_QUERY_WEIGHT: f64 = 0.9;

pub const EVIDENCE_RULES: &str = "Evidence rules: each item below carries [updated | status]. Prefer the newest item whose status is active. Treat superseded items as history, never as current fact. When items conflict, answer from the newest active one and say what changed and when.";

#[cfg(test)]
mod tests;

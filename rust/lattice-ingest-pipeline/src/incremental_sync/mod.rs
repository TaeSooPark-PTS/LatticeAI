mod diff;
mod reconcile;
pub use diff::{plan_incremental_sync, IncrementalSyncPlan};
pub use reconcile::{commit_incremental_sync, reconcile_deleted_uris};

use lattice_base::inference::embedding_contract::EmbeddingIndexContract;
use lattice_base::store::CoreError;
use lattice_graph_store::graph_write::GraphWriter;
use lattice_store_api::graph::ChunkPiece;
use serde_json::{Map, Value};

use crate::parts::DocumentParts;

#[derive(Debug, Clone)]
pub struct IncrementalSyncRequest {
    pub title: String,
    pub text: String,
    pub source_uri: String,
    pub moved_from_uri: Option<String>,
    pub workspace_id: Option<String>,
    pub owner: Option<String>,
    pub modified_at: Option<String>,
    pub metadata: Map<String, Value>,
    /// Chunks of the tables parsed from the file, next to those cut from its text.
    pub table_chunks: Vec<ChunkPiece>,
    pub parts: DocumentParts,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IncrementalSyncReceipt {
    pub node_id: String,
    pub previous_node_id: Option<String>,
    pub moved_from_uri: Option<String>,
    pub total_chunks: usize,
    pub reused_chunks: usize,
    pub reembedded_chunks: usize,
    pub removed_chunks: usize,
    pub embedder_calls: usize,
    pub embedded_text_count: usize,
    pub duplicate: bool,
    pub document_version: i64,
    pub purged_chunks: usize,
}

pub const PIPELINE_NAME: &str = "unified-ingestion";
pub const NOTE_SOURCE_TYPE: &str = "note";

pub const DOCUMENT_VERSION_FIELD: &str = "document_version";

pub fn sync_document_incremental<F>(
    writer: &GraphWriter,
    req: &IncrementalSyncRequest,
    contract: &EmbeddingIndexContract,
    mut embed_texts: F,
) -> Result<IncrementalSyncReceipt, CoreError>
where
    F: FnMut(&[String]) -> Result<Vec<Vec<f64>>, String>,
{
    let plan = plan_incremental_sync(writer, req, contract)?;
    if plan.is_duplicate() {
        return commit_incremental_sync(writer, plan, contract, None);
    }
    let computed = if plan.texts_to_embed().is_empty() {
        None
    } else {
        Some(embed_texts(plan.texts_to_embed()).map_err(CoreError::InvalidRequest)?)
    };
    commit_incremental_sync(writer, plan, contract, computed)
}

#[cfg(test)]
mod tests;

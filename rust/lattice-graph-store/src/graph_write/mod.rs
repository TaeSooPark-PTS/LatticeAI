pub mod canvas;
pub mod chunk_parents;
pub mod clock;
pub mod curator;
pub mod device_sync;
pub mod dump;
pub mod erase;
pub mod frontmatter;
pub mod identity;
pub mod lifecycle;
pub mod meetings;
pub mod outbox;
pub mod pyaux;
pub mod references;
pub mod schema;
pub mod seal;
pub mod share_import;
pub mod spatial;
pub mod spatial_schema;
pub mod taxonomy;
pub mod upgrade;

mod clauses;
mod curation;
mod documents;
mod ingest;
mod port;
mod primitives;
mod projection_v2;
mod provenance;
mod revision;
mod vectors;
mod vectors_contract;

use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use lattice_base::embeddings::LocalEmbeddingModel;
use lattice_base::store::{CoreError, Store};
use rusqlite::{Connection, Transaction, TransactionBehavior};

use crate::node_terms;

pub use clauses::ClauseRevision;
pub use clock::{Clock, FrozenClock, SystemClock};
pub use outbox::{
    capture_fence, migrate_ladder, prune_expired_outbox, prune_outbox, read_epoch, read_lineage,
    read_outbox, regenerate_lineage, serve_lineage, MigrationReport,
};
pub use revision::{RevisionOutcome, RevisionReplace};
pub use seal::{
    inspect_seal, install_touch_triggers, is_touch_trigger, register_graph_writer_functions,
    register_shared_writer_functions, remove_touch_guards, touch_graph, SealReport,
    EMBEDDINGS_TABLE, TRACKED_TABLES,
};
pub use spatial_schema::graph_revision;
pub use upgrade::{restore_upgrade_backup, upgrade_backups, RestoredUpgrade, UpgradeBackup};

#[derive(Debug, Clone)]
pub struct BrainIngestEvent {
    pub node_id: String,
    pub title: String,
    pub source_type: String,
    pub workspace_id: String,
    pub owner: Option<String>,
    pub visibility: String,
    pub duplicate: bool,
}

pub fn ingest_visibility(
    node_type: &str,
    metadata: &serde_json::Map<String, serde_json::Value>,
) -> String {
    if lattice_store_api::graph::normalize_visibility(
        metadata
            .get("visibility")
            .and_then(serde_json::Value::as_str),
    )
    .as_deref()
        == Some("private")
    {
        return "private".into();
    }
    let from_conversation = metadata
        .get("source_node")
        .and_then(serde_json::Value::as_str)
        .is_some_and(|source| {
            crate::viewer_scope::CONVERSATION_SOURCE_PREFIXES
                .iter()
                .any(|prefix| source.starts_with(prefix))
        });
    if from_conversation || crate::viewer_scope::CONVERSATION_NODE_TYPES.contains(&node_type) {
        "private".into()
    } else {
        "workspace".into()
    }
}

pub type IngestListener = Arc<dyn Fn(&BrainIngestEvent) + Send + Sync>;

#[derive(Clone)]
struct ListenerHandle(IngestListener);

impl fmt::Debug for ListenerHandle {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("IngestListener(..)")
    }
}

#[derive(Debug, Clone)]
pub struct GraphWriter {
    store: Arc<Store>,
    blob_dir: PathBuf,
    embedder: LocalEmbeddingModel,
    clock: Arc<dyn Clock>,
    default_workspace: Option<String>,
    persist_bm25_sidecar: bool,
    ingest_listener: Option<ListenerHandle>,
}

impl GraphWriter {
    pub fn open(store: Arc<Store>, blob_dir: impl Into<PathBuf>) -> Result<Self, CoreError> {
        let mut writer = Self::with_parts(
            store,
            blob_dir,
            LocalEmbeddingModel::from_env(),
            Arc::new(SystemClock),
        )?;
        writer.default_workspace = Some(crate::read::DEFAULT_WORKSPACE_ID.to_string());
        writer.persist_bm25_sidecar = true;
        writer.ensure_bm25_sidecar_schema()?;
        Ok(writer)
    }

    pub fn with_parts(
        store: Arc<Store>,
        blob_dir: impl Into<PathBuf>,
        embedder: LocalEmbeddingModel,
        clock: Arc<dyn Clock>,
    ) -> Result<Self, CoreError> {
        let blob_dir = blob_dir.into();
        std::fs::create_dir_all(&blob_dir).map_err(|err| {
            CoreError::Io(format!(
                "cannot create the blob directory {}: {err}",
                blob_dir.display()
            ))
        })?;
        let writer = Self {
            store,
            blob_dir,
            embedder,
            clock,
            default_workspace: None,
            persist_bm25_sidecar: false,
            ingest_listener: None,
        };
        writer.bootstrap()?;
        Ok(writer)
    }

    pub fn with_ingest_listener(mut self, listener: IngestListener) -> Self {
        self.ingest_listener = Some(ListenerHandle(listener));
        self
    }

    pub(crate) fn notify_ingest(&self, event: BrainIngestEvent) {
        if let Some(listener) = &self.ingest_listener {
            (listener.0)(&event);
        }
    }

    pub fn bootstrap(&self) -> Result<(), CoreError> {
        let now = self.clock.now_iso();
        self.store.with_write_conn(|conn| {
            register_graph_writer_functions(conn)?;
            let txn = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let backup = upgrade::set_aside(&txn)?;
            schema::bootstrap(&txn, &now)?;
            node_terms::catch_up(&txn, node_terms::PER_COMMIT)?;
            let lineage = read_lineage(&txn)?;
            txn.commit()?;
            if let Some(backup) = backup {
                backup.keep(lineage);
            }
            Ok(())
        })
    }

    /// Runs `work` in an immediate transaction on a sealed writer connection.
    ///
    /// Prefer this to `store().with_write_txn`: the pool opens unregistered connections after
    /// maintenance, and this registers them and migrates a store that was restored underneath.
    /// When this returns, prompts cached from anything the commit withdrew can no longer be used.
    pub fn write_txn<T, F>(&self, work: F) -> Result<T, CoreError>
    where
        F: FnOnce(&Transaction<'_>) -> Result<T, CoreError>,
    {
        self.store.with_write_conn(|conn| self.commit(conn, work))
    }

    fn commit<T, F>(&self, conn: &mut Connection, work: F) -> Result<T, CoreError>
    where
        F: FnOnce(&Transaction<'_>) -> Result<T, CoreError>,
    {
        let fresh = register_graph_writer_functions(conn)?;
        let txn = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let mut backup = None;
        if fresh && !inspect_seal(&txn)?.is_sealed() {
            backup = upgrade::set_aside(&txn)?;
            schema::bootstrap(&txn, &self.clock.now_iso())?;
        }
        let lineage = match &backup {
            Some(_) => read_lineage(&txn)?,
            None => None,
        };
        let value = work(&txn)?;
        node_terms::catch_up(&txn, node_terms::PER_COMMIT)?;
        references::follow(&txn, &self.clock.now_iso())?;
        txn.commit()?;
        if crate::withdrawals::retire_withdrawn(conn).is_err() {
            lattice_base::runtime::epoch::retire_every_workspace();
        }
        if let Some(backup) = backup {
            backup.keep(lineage);
        }
        Ok(value)
    }

    pub fn ensure_bm25_sidecar_schema(&self) -> Result<(), CoreError> {
        self.write_txn(|txn| crate::bm25_stats::ensure_bm25_node_stats_schema(txn))
    }

    pub(crate) fn should_persist_bm25_sidecar(&self, txn: &rusqlite::Transaction<'_>) -> bool {
        self.persist_bm25_sidecar || crate::bm25_stats::bm25_node_stats_exists(txn)
    }

    pub fn store(&self) -> &Arc<Store> {
        &self.store
    }

    pub fn blob_dir(&self) -> &Path {
        &self.blob_dir
    }

    pub fn embedder(&self) -> &LocalEmbeddingModel {
        &self.embedder
    }

    pub fn clock(&self) -> &Arc<dyn Clock> {
        &self.clock
    }

    pub(crate) fn resolve_workspace(&self, requested: Option<&str>) -> Option<String> {
        requested
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_string)
            .or_else(|| self.default_workspace.clone())
    }
}

#[cfg(test)]
mod ingest_visibility_tests {
    #[test]
    fn conversation_nodes_stay_private_and_documents_are_workspace_visible() {
        for node_type in crate::viewer_scope::CONVERSATION_NODE_TYPES {
            assert_eq!(
                super::ingest_visibility(node_type, &Default::default()),
                "private"
            );
        }
        let mut metadata = serde_json::Map::new();
        assert_eq!(super::ingest_visibility("Document", &metadata), "workspace");
        metadata.insert("source_node".into(), "message:1".into());
        assert_eq!(super::ingest_visibility("Document", &metadata), "private");
    }
}

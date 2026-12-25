//! Conversations that a model server can continue after a restart, and the graph's say in them.

use std::path::Path;
use std::sync::Arc;

use lattice_base::store::Store;
use lattice_graph_store::withdrawals;
use lattice_harness::kv_store::{
    KvKeeper, KvSessionStore, LogPosition, WithdrawalLog, DEFAULT_KV_CACHE_BUDGET_BYTES,
};
use lattice_store_api::epoch::GraphEpoch;

use super::runtime_api::NativeRuntime;

struct GraphLog(Arc<Store>);

impl WithdrawalLog for GraphLog {
    fn follow(&self) -> Option<LogPosition> {
        let reached = self.0.with_read_conn(withdrawals::follow);
        let reached = reached.unwrap_or_else(|error| {
            tracing::warn!("withdrawn records could not be read: {error}");
            None
        })?;
        Some(LogPosition {
            lineage: reached.lineage,
            seq: reached.seq,
        })
    }

    fn holds(&self, since: LogPosition, workspace: u64) -> bool {
        let since = GraphEpoch {
            lineage: since.lineage,
            seq: since.seq,
        };
        self.0
            .with_read_conn(|conn| withdrawals::holds(conn, since, workspace))
            .unwrap_or(false)
    }
}

/// The kept prompts of the open data folder.
#[derive(Clone)]
pub struct KeptPrompts {
    store: Arc<KvSessionStore>,
    keeper: Option<Arc<KvKeeper>>,
}

impl KeptPrompts {
    pub fn open(data_dir: &Path, graph: &Arc<Store>) -> Self {
        let store = Arc::new(KvSessionStore::new(data_dir, DEFAULT_KV_CACHE_BUDGET_BYTES));
        let log = Arc::new(GraphLog(Arc::clone(graph)));
        Self {
            keeper: KvKeeper::open(Arc::clone(&store), log),
            store,
        }
    }

    pub fn serve(&self, runtime: &NativeRuntime) {
        if let Some(keeper) = self.keeper.clone() {
            runtime.models.install_slot_keeper(keeper);
        }
    }

    /// Deletes what a withdrawal, its age or a lost key has ended.
    pub fn tidy(&self) {
        if let Some(Err(error)) = self.keeper.as_ref().map(|keeper| keeper.tidy()) {
            tracing::error!("kept prompts were not cleaned up: {error}");
        }
    }

    pub fn forget_workspace(&self, workspace: &str) {
        if let Err(error) = self.store.purge_workspace(workspace) {
            tracing::error!("kept prompts of a workspace were not deleted: {error}");
        }
    }
}

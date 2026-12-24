use lattice_base::store::CoreError;
use lattice_store_api::mutation::{
    AppliedMutation, CommitReceipt, GraphMutation, GraphWritePort, MutationBatch, StoreError,
};
use rusqlite::Transaction;

use super::documents::delete_node_subgraph;
use super::lifecycle::update_lifecycle_in_txn;
use super::outbox::read_epoch;
use super::GraphWriter;

impl GraphWriter {
    fn apply(
        &self,
        txn: &Transaction<'_>,
        mutation: &GraphMutation,
    ) -> Result<AppliedMutation, CoreError> {
        let (id, changed) = match mutation {
            GraphMutation::UpsertNode { node } => (self.upsert_node(txn, node)?, true),
            GraphMutation::UpsertEdge { edge } => (self.upsert_edge(txn, edge)?, true),
            GraphMutation::DeleteNode { node_id } => {
                let id = node_id.trim();
                if id.is_empty() {
                    return Err(CoreError::InvalidRequest("a delete needs a node id".into()));
                }
                (id.to_string(), delete_node_subgraph(txn, id, true)?.0)
            }
            GraphMutation::UpdateLifecycle { node_id, update } => (
                node_id.trim().to_string(),
                update_lifecycle_in_txn(self, txn, node_id, update)?.is_some(),
            ),
        };
        Ok(AppliedMutation { id, changed })
    }
}

fn store_error(error: CoreError) -> StoreError {
    match error {
        CoreError::InvalidRequest(detail) => StoreError::Rejected(detail),
        other => StoreError::Unavailable(other.to_string()),
    }
}

impl GraphWritePort for GraphWriter {
    fn commit(&self, batch: &MutationBatch) -> Result<CommitReceipt, StoreError> {
        self.write_txn(|txn| {
            let applied = batch
                .mutations
                .iter()
                .map(|mutation| self.apply(txn, mutation))
                .collect::<Result<Vec<_>, _>>()?;
            let epoch = read_epoch(txn)?
                .ok_or_else(|| CoreError::Runtime("the graph store has no epoch".into()))?;
            Ok(CommitReceipt { epoch, applied })
        })
        .map_err(store_error)
    }
}

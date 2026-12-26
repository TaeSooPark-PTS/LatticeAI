use std::fmt;

use serde::{Deserialize, Serialize};

use crate::epoch::{GraphEpoch, ReadFence};
use crate::graph::{EdgeSpec, NodeSpec};
use crate::lifecycle::KnowledgeLifecycleUpdate;

/// One change to the graph.
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum GraphMutation {
    UpsertNode {
        node: NodeSpec,
    },
    UpsertEdge {
        edge: EdgeSpec,
    },
    /// Removes a node with its edges, chunks and vectors.
    DeleteNode {
        node_id: String,
    },
    UpdateLifecycle {
        node_id: String,
        update: KnowledgeLifecycleUpdate,
    },
}

/// Changes that become visible together or not at all, applied in order.
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
pub struct MutationBatch {
    pub mutations: Vec<GraphMutation>,
}

impl MutationBatch {
    /// Nodes first, so that every edge finds both of its ends.
    pub fn overlay(
        nodes: impl IntoIterator<Item = NodeSpec>,
        edges: impl IntoIterator<Item = EdgeSpec>,
    ) -> Self {
        let nodes = nodes
            .into_iter()
            .map(|node| GraphMutation::UpsertNode { node });
        let edges = edges
            .into_iter()
            .map(|edge| GraphMutation::UpsertEdge { edge });
        Self {
            mutations: nodes.chain(edges).collect(),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.mutations.is_empty()
    }
}

/// What one mutation did.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
pub struct AppliedMutation {
    /// The stored id, which the store may have chosen itself.
    pub id: String,
    /// False when there was nothing to change, such as deleting a node that is already gone.
    pub changed: bool,
}

/// Proof that a batch was committed, and where.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
pub struct CommitReceipt {
    /// The position from which every reader sees the batch.
    pub epoch: GraphEpoch,
    /// One entry for each mutation, in the batch's order.
    pub applied: Vec<AppliedMutation>,
}

impl CommitReceipt {
    /// A fence that keeps a reader of `scope` from being served an older state.
    pub fn fence(&self, scope: &str) -> ReadFence {
        ReadFence {
            lineage: self.epoch.lineage,
            scope: scope.to_string(),
            min_seq: self.epoch.seq,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StoreError {
    /// The batch itself is wrong; sending it again fails again.
    Rejected(String),
    /// The store could not take it now.
    Unavailable(String),
}

impl fmt::Display for StoreError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Rejected(detail) => write!(f, "the graph refused the change: {detail}"),
            Self::Unavailable(detail) => write!(f, "the graph store failed: {detail}"),
        }
    }
}

impl std::error::Error for StoreError {}

/// The one way to change the graph from a crate that does not own its storage.
pub trait GraphWritePort: Send + Sync {
    /// Commits the whole batch in one transaction, or none of it.
    fn commit(&self, batch: &MutationBatch) -> Result<CommitReceipt, StoreError>;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_receipt_fences_readers_at_its_commit() {
        let receipt = CommitReceipt {
            epoch: GraphEpoch {
                lineage: [7; 16],
                seq: 9,
            },
            applied: Vec::new(),
        };
        let fence = receipt.fence("w1");
        assert!(fence.is_satisfied_by(&receipt.epoch));
        assert!(!fence.is_satisfied_by(&GraphEpoch {
            lineage: [7; 16],
            seq: 8
        }));
        assert!(!fence.is_satisfied_by(&GraphEpoch {
            lineage: [8; 16],
            seq: 90
        }));
    }

    #[test]
    fn a_mutation_names_its_kind_on_the_wire() {
        let wire = serde_json::to_value(GraphMutation::DeleteNode {
            node_id: "n".into(),
        })
        .expect("json");
        assert_eq!(
            wire,
            serde_json::json!({"kind": "delete_node", "node_id": "n"})
        );
    }
}

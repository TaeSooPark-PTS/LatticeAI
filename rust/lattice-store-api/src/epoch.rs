use serde::{Deserialize, Serialize};

/// Scope recorded when a change cannot be attributed to one workspace. It affects every reader.
pub const GLOBAL_SCOPE: &str = "*";

/// One tracked table and workspace scope changed by a write transaction.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct GraphTouch {
    pub kind: String,
    pub scope: String,
    /// Whether a record was withdrawn: it was deleted, or who may see it changed. What was cached
    /// from the scope before this commit must not be used again.
    #[serde(default)]
    pub visibility_changed: bool,
    /// Marks of the nodes the withdrawn records belong to, never their names. Empty for a withdrawal means that the change
    /// could not be attributed, so it concerns everything in the scope.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub records: Vec<String>,
}

impl GraphTouch {
    pub fn affects(&self, scope: &str) -> bool {
        self.scope == GLOBAL_SCOPE || scope == GLOBAL_SCOPE || self.scope == scope
    }
}

/// A committed write transaction, in commit order.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GraphOutboxEntry {
    pub seq: u64,
    pub at_ms: i64,
    pub effects: Vec<GraphTouch>,
}

impl GraphOutboxEntry {
    pub fn affects(&self, scope: &str) -> bool {
        self.effects.iter().any(|touch| touch.affects(scope))
    }
}

/// The commit position of a store. Positions are only comparable within one lineage.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct GraphEpoch {
    pub lineage: [u8; 16],
    pub seq: u64,
}

/// The oldest store state a reader of `scope` may be served from.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReadFence {
    pub lineage: [u8; 16],
    pub scope: String,
    pub min_seq: u64,
}

impl ReadFence {
    /// Whether an index that applied everything up to `epoch` satisfies this fence.
    ///
    /// An epoch from another lineage never does, however large its sequence is.
    pub fn is_satisfied_by(&self, epoch: &GraphEpoch) -> bool {
        self.lineage == epoch.lineage && epoch.seq >= self.min_seq
    }
}

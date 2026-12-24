//! Process-wide values that every prompt-cache key carries.
//!
//! A change to either one makes prompts cached before it unreachable.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;

static POLICY: AtomicU64 = AtomicU64::new(0);
static LINEAGE: Mutex<[u8; 16]> = Mutex::new([0; 16]);

/// The policy epoch and graph lineage a cached prompt belongs to.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct CacheEpoch {
    pub policy: u64,
    pub lineage: [u8; 16],
}

/// The epoch new cache entries must be written under.
pub fn current() -> CacheEpoch {
    CacheEpoch {
        policy: policy(),
        lineage: *super::lock(&LINEAGE),
    }
}

/// The current policy epoch.
pub fn policy() -> u64 {
    POLICY.load(Ordering::SeqCst)
}

/// Starts a new policy epoch. Call after a role, membership or governance policy changes.
pub fn advance_policy() -> u64 {
    POLICY.fetch_add(1, Ordering::SeqCst) + 1
}

/// Records the lineage of the graph now being served. Call when it is opened or restored.
///
/// A store without a lineage starts a new policy epoch instead, so old entries still expire.
pub fn adopt_lineage(lineage: Option<[u8; 16]>) {
    match lineage {
        Some(lineage) => *super::lock(&LINEAGE) = lineage,
        None => {
            advance_policy();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_policy_change_or_another_graph_starts_a_new_epoch() {
        let first = current();
        assert_eq!(advance_policy(), first.policy + 1);
        let second = current();
        assert_ne!(second, first);
        adopt_lineage(Some([7; 16]));
        let third = current();
        assert_eq!(third.lineage, [7; 16]);
        assert_ne!(third, second);
        adopt_lineage(Some([7; 16]));
        assert_eq!(current(), third);
        adopt_lineage(None);
        assert_ne!(current(), third);
    }
}

//! Process-wide values that every prompt-cache key carries.
//!
//! A change to any of them makes prompts cached before it unreachable.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use sha2::{Digest, Sha256};

const KEY_VERSION: &str = "v1";

static POLICY: AtomicU64 = AtomicU64::new(0);
static LINEAGE: Mutex<[u8; 16]> = Mutex::new([0; 16]);
static EVERY_WORKSPACE: AtomicU64 = AtomicU64::new(0);
static WORKSPACES: Mutex<BTreeMap<u64, u64>> = Mutex::new(BTreeMap::new());

type PolicyListener = Arc<dyn Fn(u64) + Send + Sync>;

static LISTENERS: Mutex<Vec<PolicyListener>> = Mutex::new(Vec::new());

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
///
/// Every listener has returned when this does.
pub fn advance_policy() -> u64 {
    let epoch = POLICY.fetch_add(1, Ordering::SeqCst) + 1;
    let listeners = super::lock(&LISTENERS).clone();
    for listener in listeners {
        listener(epoch);
    }
    epoch
}

/// Calls `listener` with every new policy epoch, for as long as the process runs.
///
/// Epochs that begin at the same moment may arrive out of order, so a listener keeps the highest.
pub fn on_policy_change(listener: impl Fn(u64) + Send + Sync + 'static) {
    super::lock(&LISTENERS).push(Arc::new(listener));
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

/// The number that stands for `workspace` in keys and file names.
pub fn workspace_tag(workspace: &str) -> u64 {
    let digest = Sha256::digest(workspace.as_bytes());
    digest[..8]
        .iter()
        .fold(0, |tag, byte| (tag << 8) | u64::from(*byte))
}

fn workspace_epoch(tag: u64) -> u64 {
    let own = super::lock(&WORKSPACES).get(&tag).copied().unwrap_or(0);
    own + EVERY_WORKSPACE.load(Ordering::SeqCst)
}

/// Makes every prompt cached for `workspace` unreachable. Call when something in it was deleted
/// or when who may read it changed.
pub fn retire_workspace(workspace: &str) {
    *super::lock(&WORKSPACES)
        .entry(workspace_tag(workspace))
        .or_insert(0) += 1;
}

/// Makes the cached prompts of all workspaces unreachable, for a change that belongs to no single
/// one.
pub fn retire_every_workspace() {
    EVERY_WORKSPACE.fetch_add(1, Ordering::SeqCst);
}

/// The scope of one cached prompt, with the epochs it was written under.
///
/// Its text form is what a backend receives as its cache key. Asking whether a key still holds
/// costs one map lookup, whatever the number of cached prompts.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct ScopedKey {
    workspace: u64,
    workspace_epoch: u64,
    epoch: CacheEpoch,
    digest: [u8; 32],
}

impl ScopedKey {
    /// A key for `fields` (who asks, in which session, for which prompt) in `workspace`, as of
    /// now.
    pub fn new(workspace: &str, fields: &[&str]) -> Self {
        Self::at(workspace, fields, current())
    }

    fn at(workspace: &str, fields: &[&str], epoch: CacheEpoch) -> Self {
        let tag = workspace_tag(workspace);
        let mut hash = Sha256::new();
        for field in std::iter::once(&workspace).chain(fields) {
            hash.update((field.len() as u64).to_le_bytes());
            hash.update(field.as_bytes());
        }
        Self {
            workspace: tag,
            workspace_epoch: workspace_epoch(tag),
            epoch,
            digest: hash.finalize().into(),
        }
    }

    /// Reads a key back from its text form. Anything else is no scoped key.
    pub fn parse(text: &str) -> Option<Self> {
        let mut parts = text.split('.');
        if parts.next() != Some(KEY_VERSION) {
            return None;
        }
        let mut number = || u64::from_str_radix(parts.next()?, 16).ok();
        let (workspace, workspace_epoch, policy) = (number()?, number()?, number()?);
        let key = Self {
            workspace,
            workspace_epoch,
            epoch: CacheEpoch {
                policy,
                lineage: super::from_hex(parts.next()?)?,
            },
            digest: super::from_hex(parts.next()?)?,
        };
        parts.next().is_none().then_some(key)
    }

    /// The workspace, as [`workspace_tag`] gives it.
    pub fn workspace(&self) -> u64 {
        self.workspace
    }

    /// Who asked for which prompt, without the epochs. The same in every run of the program.
    pub fn digest(&self) -> &[u8; 32] {
        &self.digest
    }

    /// Whether nothing was withdrawn since the key was written: same policy, same graph, and no
    /// withdrawal in its workspace.
    pub fn is_current(&self) -> bool {
        self.epoch == current() && self.workspace_epoch == workspace_epoch(self.workspace)
    }
}

impl std::fmt::Display for ScopedKey {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            formatter,
            "{KEY_VERSION}.{:016x}.{:x}.{:x}.{}.{}",
            self.workspace,
            self.workspace_epoch,
            self.epoch.policy,
            super::hex_lower(&self.epoch.lineage),
            super::hex_lower(&self.digest)
        )
    }
}

/// Tests that read or change the process-wide epochs take turns.
#[cfg(test)]
pub(crate) mod testing {
    static TURN: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

    pub(crate) fn hold() -> tokio::sync::MutexGuard<'static, ()> {
        TURN.blocking_lock()
    }

    pub(crate) async fn hold_async() -> tokio::sync::MutexGuard<'static, ()> {
        TURN.lock().await
    }
}

#[cfg(test)]
mod tests {
    use super::testing::hold;
    use super::*;

    #[test]
    fn a_withdrawal_ends_the_keys_of_its_own_workspace_only() {
        let _guard = hold();
        let of = |workspace: &str| ScopedKey::new(workspace, &["ann", "session", "prefix"]);
        let (left, right) = (of("epoch-left"), of("epoch-right"));
        assert!(left.is_current() && right.is_current());
        retire_workspace("epoch-left");
        assert!(!left.is_current());
        assert!(right.is_current());
        assert_ne!(of("epoch-left"), left);
        assert!(of("epoch-left").is_current());
        retire_every_workspace();
        assert!(!right.is_current());
        let fresh = of("epoch-right");
        advance_policy();
        assert!(!fresh.is_current());
    }

    #[test]
    fn a_policy_change_or_a_restored_graph_gives_another_key() {
        let at = |policy, lineage| {
            ScopedKey::at("epoch-at", &["prefix"], CacheEpoch { policy, lineage }).to_string()
        };
        assert_ne!(at(1, [1; 16]), at(2, [1; 16]));
        assert_ne!(at(1, [1; 16]), at(1, [2; 16]));
    }

    #[test]
    fn a_key_survives_its_text_form_and_nothing_else_reads_as_one() {
        let _guard = hold();
        let key = ScopedKey::new("epoch-text", &["ann", "session", "prefix"]);
        let text = key.to_string();
        assert_eq!(ScopedKey::parse(&text), Some(key.clone()));
        assert_ne!(
            ScopedKey::new("epoch-text", &["ann", "sessionp", "refix"]),
            key
        );
        for other in [
            "",
            "prefix",
            "v1",
            &text[..text.len() - 1],
            &format!("{text}.0"),
        ] {
            assert_eq!(ScopedKey::parse(other), None, "{other}");
        }
    }

    #[test]
    fn a_listener_has_heard_of_a_new_epoch_when_the_change_returns() {
        let _guard = hold();
        let heard = Arc::new(AtomicU64::new(0));
        let writer = Arc::clone(&heard);
        on_policy_change(move |epoch| {
            writer.fetch_max(epoch, Ordering::SeqCst);
        });
        for _ in 0..3 {
            assert_eq!(advance_policy(), heard.load(Ordering::SeqCst));
        }
    }

    #[test]
    fn a_policy_change_or_another_graph_starts_a_new_epoch() {
        let _guard = hold();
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

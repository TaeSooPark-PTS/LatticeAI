use std::collections::HashMap;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

mod claims;
mod deps;

pub use claims::ClaimBuffer;
pub use deps::ContextDeps;

/// How long a revocation waits for publications already in progress.
pub const DRAIN_LIMIT: Duration = Duration::from_millis(5);

const CLOSED: u64 = 1;
const EPOCH_STEP: u64 = 2;
const PRUNE_ABOVE: usize = 1024;

/// How generated text reaches a reader, from least to most restrictive.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub enum PublicationMode {
    /// Tokens are published as they arrive. Sentences with numbers are published whole.
    #[default]
    TokenStreaming,
    /// Whole sentences are checked, then published.
    ClaimBuffered,
    /// The complete answer is checked, then published.
    FullBuffered,
    /// Text is never published.
    NoPublication,
}

impl PublicationMode {
    /// The default for a turn. Only a cloud turn without workspace or graph context streams tokens.
    pub fn for_turn(in_workspace: bool, local_only: bool, uses_context: bool) -> Self {
        if in_workspace || local_only || uses_context {
            Self::ClaimBuffered
        } else {
            Self::TokenStreaming
        }
    }

    #[must_use]
    pub fn at_least(self, floor: Self) -> Self {
        self.max(floor)
    }
}

/// Why nothing more may be published.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Revoked {
    /// A scope was revoked or closed after the permit was issued.
    Scope,
    /// The caller lost access to the workspace.
    Workspace,
    /// Something in the prompt was deleted, moved or hidden from the caller.
    Context,
    /// Access could not be checked.
    Unverifiable,
}

impl Revoked {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Scope => "scope_revoked",
            Self::Workspace => "workspace_access_revoked",
            Self::Context => "context_access_revoked",
            Self::Unverifiable => "access_unverifiable",
        }
    }
}

impl std::fmt::Display for Revoked {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(self.as_str())
    }
}

impl std::error::Error for Revoked {}

/// Revocation state of one scope: `state = (epoch << 1) | closed`.
#[derive(Debug, Default)]
#[repr(align(64))]
pub struct ScopeSlot {
    state: AtomicU64,
    inflight: AtomicU32,
}

impl ScopeSlot {
    fn enter(&self, expected: u64) -> bool {
        self.inflight.fetch_add(1, Ordering::SeqCst);
        if self.state.load(Ordering::SeqCst) == expected {
            return true;
        }
        self.leave();
        false
    }

    fn leave(&self) {
        self.inflight.fetch_sub(1, Ordering::SeqCst);
    }

    fn close(&self) {
        let mut current = self.state.load(Ordering::SeqCst);
        while let Err(actual) = self.state.compare_exchange(
            current,
            current.wrapping_add(EPOCH_STEP) | CLOSED,
            Ordering::SeqCst,
            Ordering::SeqCst,
        ) {
            current = actual;
        }
    }

    fn drain(&self, limit: Duration) -> bool {
        let started = Instant::now();
        while self.inflight.load(Ordering::SeqCst) != 0 {
            if started.elapsed() >= limit {
                return false;
            }
            std::thread::yield_now();
        }
        true
    }

    fn receipt(&self) -> RevocationReceipt {
        let drained = self.drain(DRAIN_LIMIT);
        RevocationReceipt {
            epoch: self.state.load(Ordering::SeqCst) >> 1,
            drained,
        }
    }
}

/// Outcome of a revocation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RevocationReceipt {
    pub epoch: u64,
    /// When true, no permit issued before the revocation can publish any more. When false, a
    /// publication that had already been admitted was still finishing.
    pub drained: bool,
}

/// Ordering barrier between revoking access and publishing generated text.
///
/// A publisher announces itself, then reads the scope state. A revoker changes the state, then
/// waits for announced publishers. With sequentially consistent operations at least one of the
/// two sees the other, so nothing is published under an old permit once a revocation has drained.
#[derive(Debug, Default)]
pub struct PublicationGate {
    slots: Mutex<HashMap<String, Arc<ScopeSlot>>>,
}

impl PublicationGate {
    pub fn workspace_scope(workspace_id: Option<&str>) -> String {
        let id = workspace_id
            .filter(|id| !id.is_empty())
            .unwrap_or(lattice_graph_store::DEFAULT_WORKSPACE_ID);
        format!("workspace:{id}")
    }

    pub fn user_scope(user: Option<&str>) -> String {
        format!("user:{}", user.unwrap_or("").trim().to_lowercase())
    }

    pub fn conversation_scope(user: Option<&str>, conversation_id: &str) -> String {
        format!(
            "conversation:{}\u{1f}{conversation_id}",
            user.unwrap_or("").trim().to_lowercase()
        )
    }

    fn slots(&self) -> MutexGuard<'_, HashMap<String, Arc<ScopeSlot>>> {
        self.slots
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn slot(&self, scope: &str) -> Arc<ScopeSlot> {
        let mut slots = self.slots();
        if slots.len() >= PRUNE_ABOVE {
            slots.retain(|_, slot| {
                Arc::strong_count(slot) > 1 || slot.state.load(Ordering::SeqCst) & CLOSED == CLOSED
            });
        }
        Arc::clone(slots.entry(scope.to_string()).or_default())
    }

    /// Issues a permit for the current state of every scope. Take it before reading any context.
    pub fn permit(&self, scopes: &[String]) -> Result<PublicationPermit, Revoked> {
        let mut held = Vec::with_capacity(scopes.len());
        for scope in scopes {
            let slot = self.slot(scope);
            let state = slot.state.load(Ordering::SeqCst);
            if state & CLOSED == CLOSED {
                return Err(Revoked::Scope);
            }
            held.push((slot, state));
        }
        Ok(PublicationPermit { slots: held })
    }

    /// Invalidates every permit issued for the scope. New permits can be issued at once.
    pub fn revoke(&self, scope: &str) -> RevocationReceipt {
        let slot = self.slot(scope);
        slot.state.fetch_add(EPOCH_STEP, Ordering::SeqCst);
        slot.receipt()
    }

    /// Invalidates every permit of every scope.
    pub fn revoke_all(&self) -> bool {
        let slots: Vec<Arc<ScopeSlot>> = self.slots().values().cloned().collect();
        for slot in &slots {
            slot.state.fetch_add(EPOCH_STEP, Ordering::SeqCst);
        }
        let undrained = slots.iter().filter(|slot| !slot.drain(DRAIN_LIMIT)).count();
        undrained == 0
    }

    /// Revokes the scope and refuses new permits until `reopen`.
    pub fn close(&self, scope: &str) -> RevocationReceipt {
        let slot = self.slot(scope);
        slot.close();
        slot.receipt()
    }

    /// Accepts new permits again. Permits issued before the closure stay invalid.
    pub fn reopen(&self, scope: &str) {
        self.slot(scope).state.fetch_and(!CLOSED, Ordering::SeqCst);
    }
}

/// The right to publish under the scope states that held when it was issued.
#[derive(Debug, Clone)]
pub struct PublicationPermit {
    slots: Vec<(Arc<ScopeSlot>, u64)>,
}

impl PublicationPermit {
    /// Admits one publication. Hand the text over while the guard lives, without blocking.
    pub fn enter(&self) -> Result<PublicationGuard<'_>, Revoked> {
        let mut guard = PublicationGuard {
            slots: &self.slots,
            entered: 0,
        };
        for (slot, state) in &self.slots {
            if !slot.enter(*state) {
                return Err(Revoked::Scope);
            }
            guard.entered += 1;
        }
        Ok(guard)
    }

    pub fn check(&self) -> Result<(), Revoked> {
        self.enter().map(drop)
    }
}

/// Holds a revocation back while one publication is handed over.
#[derive(Debug)]
pub struct PublicationGuard<'a> {
    slots: &'a [(Arc<ScopeSlot>, u64)],
    entered: usize,
}

impl Drop for PublicationGuard<'_> {
    fn drop(&mut self) {
        for (slot, _) in &self.slots[..self.entered] {
            slot.leave();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicBool;

    #[test]
    fn slots_do_not_share_a_cache_line() {
        assert_eq!(std::mem::align_of::<ScopeSlot>(), 64);
        assert_eq!(std::mem::size_of::<ScopeSlot>(), 64);
    }

    #[test]
    fn a_revocation_ends_old_permits_and_only_those_of_its_scope() {
        let gate = PublicationGate::default();
        let scopes = ["workspace:a".to_string(), "user:u".to_string()];
        let old = gate.permit(&scopes).unwrap();
        let other = gate.permit(&["workspace:b".to_string()]).unwrap();
        assert!(old.check().is_ok());
        assert!(gate.revoke("user:u").drained);
        assert_eq!(old.check(), Err(Revoked::Scope));
        assert!(other.check().is_ok());
        assert!(gate.permit(&scopes).unwrap().check().is_ok());
        assert!(gate.revoke_all());
        assert_eq!(other.check(), Err(Revoked::Scope));
    }

    #[test]
    fn a_closed_scope_issues_nothing_and_reopening_does_not_revive_old_permits() {
        let gate = PublicationGate::default();
        let scope = PublicationGate::workspace_scope(None);
        assert_eq!(scope, "workspace:personal");
        let old = gate.permit(std::slice::from_ref(&scope)).unwrap();
        gate.close(&scope);
        gate.revoke(&scope);
        assert!(gate.permit(std::slice::from_ref(&scope)).is_err());
        gate.reopen(&scope);
        assert!(old.check().is_err());
        assert!(gate.permit(&[scope]).unwrap().check().is_ok());
    }

    #[test]
    fn a_refused_entry_leaves_nothing_in_flight() {
        let gate = PublicationGate::default();
        let scopes = ["a".to_string(), "b".to_string()];
        let permit = gate.permit(&scopes).unwrap();
        gate.revoke("b");
        assert!(permit.enter().is_err());
        assert!(gate.revoke("a").drained);
        assert!(gate.revoke("b").drained);
    }

    #[test]
    fn a_stuck_publisher_is_reported_and_cannot_block_a_revocation() {
        let gate = PublicationGate::default();
        let permit = gate.permit(&["a".to_string()]).unwrap();
        let guard = permit.enter().unwrap();
        assert!(!gate.revoke("a").drained);
        drop(guard);
        assert!(gate.revoke("a").drained);
    }

    #[test]
    fn unheld_open_scopes_are_forgotten_but_closed_ones_are_not() {
        let gate = PublicationGate::default();
        gate.close("closed");
        for index in 0..PRUNE_ABOVE + 8 {
            gate.revoke(&format!("s{index}"));
        }
        assert!(gate.slots().len() < PRUNE_ABOVE);
        assert!(gate.permit(&["closed".to_string()]).is_err());
    }

    #[test]
    fn nothing_is_published_after_a_drained_revocation() {
        for _ in 0..200 {
            let gate = Arc::new(PublicationGate::default());
            let revoked = Arc::new(AtomicBool::new(false));
            let scopes = ["w".to_string(), "u".to_string()];
            let publishers: Vec<_> = (0..4)
                .map(|_| {
                    let permit = gate.permit(&scopes).unwrap();
                    let revoked = Arc::clone(&revoked);
                    std::thread::spawn(move || {
                        while let Ok(_guard) = permit.enter() {
                            assert!(
                                !revoked.load(Ordering::SeqCst),
                                "published after revocation"
                            );
                        }
                    })
                })
                .collect();
            std::thread::yield_now();
            if gate.revoke("u").drained {
                revoked.store(true, Ordering::SeqCst);
            }
            for publisher in publishers {
                publisher.join().unwrap();
            }
        }
    }

    #[test]
    fn modes_only_get_stricter() {
        use PublicationMode::*;
        assert_eq!(PublicationMode::for_turn(true, false, false), ClaimBuffered);
        assert_eq!(PublicationMode::for_turn(false, true, false), ClaimBuffered);
        assert_eq!(PublicationMode::for_turn(false, false, true), ClaimBuffered);
        assert_eq!(
            PublicationMode::for_turn(false, false, false),
            TokenStreaming
        );
        assert_eq!(ClaimBuffered.at_least(TokenStreaming), ClaimBuffered);
        assert_eq!(ClaimBuffered.at_least(NoPublication), NoPublication);
    }
}

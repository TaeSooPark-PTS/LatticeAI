use std::collections::BTreeMap;
use std::time::Duration;

use crate::sync::atomic::{fence, AtomicU32, AtomicU64, Ordering};
use crate::sync::{Arc, Mutex, MutexGuard, Patience};

/// How long a revocation waits for publications already in progress.
pub const DRAIN_LIMIT: Duration = Duration::from_millis(5);

const CLOSED: u64 = 1;
const EPOCH_STEP: u64 = 2;
pub(super) const PRUNE_ABOVE: usize = 1024;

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
        self.inflight.fetch_add(1, Ordering::AcqRel);
        fence(Ordering::SeqCst);
        if self.state.load(Ordering::Acquire) == expected {
            return true;
        }
        self.leave();
        false
    }

    fn leave(&self) {
        self.inflight.fetch_sub(1, Ordering::Release);
    }

    fn close(&self) {
        let mut current = self.state.load(Ordering::Acquire);
        while let Err(actual) = self.state.compare_exchange(
            current,
            current.wrapping_add(EPOCH_STEP) | CLOSED,
            Ordering::AcqRel,
            Ordering::Acquire,
        ) {
            current = actual;
        }
        fence(Ordering::SeqCst);
    }

    fn end_epoch(&self) {
        self.state.fetch_add(EPOCH_STEP, Ordering::AcqRel);
        fence(Ordering::SeqCst);
    }

    fn drain(&self, limit: Duration) -> bool {
        let mut patience = Patience::new(limit);
        while self.inflight.load(Ordering::Acquire) != 0 {
            if !patience.wait() {
                return false;
            }
        }
        true
    }

    fn receipt(&self) -> RevocationReceipt {
        let drained = self.drain(DRAIN_LIMIT);
        RevocationReceipt {
            epoch: self.state.load(Ordering::Acquire) >> 1,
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
/// waits for announced publishers. A sequentially consistent fence between the two steps of each
/// side makes at least one of them see the other, so nothing is published under an old permit once a revocation has drained.
#[derive(Debug, Default)]
pub struct PublicationGate {
    slots: Mutex<BTreeMap<String, Arc<ScopeSlot>>>,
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

    pub(super) fn slots(&self) -> MutexGuard<'_, BTreeMap<String, Arc<ScopeSlot>>> {
        self.slots
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn slot(&self, scope: &str) -> Arc<ScopeSlot> {
        let mut slots = self.slots();
        if slots.len() >= PRUNE_ABOVE {
            slots.retain(|_, slot| {
                Arc::strong_count(slot) > 1 || slot.state.load(Ordering::Acquire) & CLOSED == CLOSED
            });
        }
        Arc::clone(slots.entry(scope.to_string()).or_default())
    }

    /// Issues a permit for the current state of every scope. Take it before reading any context.
    pub fn permit(&self, scopes: &[String]) -> Result<PublicationPermit, Revoked> {
        let mut held = Vec::with_capacity(scopes.len());
        for scope in scopes {
            let slot = self.slot(scope);
            let state = slot.state.load(Ordering::Acquire);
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
        slot.end_epoch();
        slot.receipt()
    }

    /// Invalidates every permit of every scope.
    pub fn revoke_all(&self) -> bool {
        let slots: Vec<Arc<ScopeSlot>> = self.slots().values().cloned().collect();
        for slot in &slots {
            slot.end_epoch();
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
        self.slot(scope).state.fetch_and(!CLOSED, Ordering::AcqRel);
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

#[cfg(kani)]
#[path = "gate/proofs.rs"]
mod proofs;

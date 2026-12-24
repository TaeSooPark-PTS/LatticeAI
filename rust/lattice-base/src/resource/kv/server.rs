//! The numbered slots of a model server that keeps the tokens of each slot to itself.

use std::sync::{Arc, Mutex};

use tokio::sync::Notify;

use super::{EngineIdentity, PrefixKey, SlotState, SlotTable};
use crate::runtime::{epoch::ScopedKey, lock};

/// What to tell the server about one request.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SlotUse {
    pub id: u32,
    /// Whether the server may continue what the slot holds. Off when somebody else, or an earlier
    /// run of the program, may have left it there.
    pub cache_prompt: bool,
}

struct Inner {
    engine: EngineIdentity,
    table: Mutex<SlotTable>,
    freed: Notify,
}

/// Hands out the slots of one running model server so that a prompt is only ever continued by a
/// request with the same scope.
#[derive(Clone)]
pub struct ServerSlots(Arc<Inner>);

impl std::fmt::Debug for ServerSlots {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_tuple("ServerSlots")
            .field(&*lock(&self.0.table))
            .finish()
    }
}

impl PartialEq for ServerSlots {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

impl Eq for ServerSlots {}

impl ServerSlots {
    pub fn new(engine: EngineIdentity, count: usize) -> Self {
        Self(Arc::new(Inner {
            engine,
            table: Mutex::new(SlotTable::new(count.max(1))),
            freed: Notify::new(),
        }))
    }

    /// Waits for a slot. The server would make the request wait as well, but might then put it on
    /// a slot that another scope still counts on.
    ///
    /// Text that isn't a scoped key gets a slot too, and nothing of it is continued later.
    pub async fn lease(&self, cache_key: &str) -> SlotLease {
        let key = ScopedKey::parse(cache_key).map(|scope| PrefixKey {
            engine: self.0.engine,
            scope,
        });
        loop {
            let freed = self.0.freed.notified();
            tokio::pin!(freed);
            freed.as_mut().enable();
            if let Some(granted) = self.grant(key.as_ref()) {
                return SlotLease {
                    slots: self.clone(),
                    granted,
                    key,
                    settled: false,
                };
            }
            freed.await;
        }
    }

    fn grant(&self, key: Option<&PrefixKey>) -> Option<SlotUse> {
        let mut table = lock(&self.0.table);
        for (slot, _) in table.sweep() {
            table.advance(slot, SlotState::Evicting);
            table.advance(slot, SlotState::Vacant);
        }
        let bound = key.and_then(|key| {
            let slot = table.bound(key)?;
            table.claim(slot, key).map(|_| slot)
        });
        let (slot, cache_prompt) = match bound {
            Some(slot) => (slot, true),
            None => {
                let slot = table.reserve().or_else(|| {
                    let (slot, _) = table.least_needed(None)?;
                    table.advance(slot, SlotState::Evicting);
                    table.advance(slot, SlotState::Vacant);
                    table.reserve()
                })?;
                table.advance(slot, SlotState::Ready);
                (slot, false)
            }
        };
        table.advance(slot, SlotState::InFlight);
        Some(SlotUse {
            id: u32::try_from(slot).unwrap_or(u32::MAX),
            cache_prompt,
        })
    }

    pub fn count(&self, state: SlotState) -> usize {
        lock(&self.0.table).count(state)
    }
}

/// One slot for the length of one request.
#[derive(Debug)]
pub struct SlotLease {
    slots: ServerSlots,
    granted: SlotUse,
    key: Option<PrefixKey>,
    settled: bool,
}

impl SlotLease {
    pub fn granted(&self) -> SlotUse {
        self.granted
    }

    /// Says that the server accepted the request, so the slot now holds this scope's prompt.
    pub fn accepted(&mut self) {
        self.settled = true;
    }
}

impl Drop for SlotLease {
    fn drop(&mut self) {
        let slot = self.granted.id as usize;
        let mut table = lock(&self.slots.0.table);
        let kept = self.settled
            && table.park(slot, 0, self.key.take(), Vec::new(), false) == SlotState::Idle;
        if !kept {
            table.advance(slot, SlotState::Evicting);
            table.advance(slot, SlotState::Vacant);
        }
        drop(table);
        self.slots.0.freed.notify_waiters();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::runtime::epoch::{retire_workspace, testing::hold_async};
    use std::time::Duration;

    fn slots(count: usize) -> ServerSlots {
        ServerSlots::new(EngineIdentity::new("m", "t", "c", "f16"), count)
    }

    fn scope(workspace: &str, who: &str) -> String {
        ScopedKey::new(workspace, &[who]).to_string()
    }

    async fn used(slots: &ServerSlots, scope: &str) -> SlotUse {
        let mut lease = slots.lease(scope).await;
        lease.accepted();
        lease.granted()
    }

    #[tokio::test]
    async fn only_the_scope_that_filled_a_slot_continues_it() {
        let _guard = hold_async().await;
        let slots = slots(2);
        let (ann, bob) = (scope("server-a", "ann"), scope("server-a", "bob"));
        let first = used(&slots, &ann).await;
        assert!(!first.cache_prompt);
        let other = used(&slots, &bob).await;
        assert!(!other.cache_prompt && other.id != first.id);
        assert_eq!(
            used(&slots, &ann).await,
            SlotUse {
                id: first.id,
                cache_prompt: true
            }
        );
        let third = used(&slots, &scope("server-b", "ann")).await;
        assert_eq!((third.id, third.cache_prompt), (other.id, false));
        assert!(!used(&slots, &bob).await.cache_prompt);
        for _ in 0..2 {
            assert!(!used(&slots, "not a scoped key").await.cache_prompt);
        }
    }

    #[tokio::test]
    async fn a_withdrawal_and_a_refused_request_end_what_a_slot_may_offer() {
        let _guard = hold_async().await;
        let slots = slots(1);
        used(&slots, &scope("server-c", "ann")).await;
        retire_workspace("server-c");
        let after = scope("server-c", "ann");
        assert!(!used(&slots, &after).await.cache_prompt);
        assert!(used(&slots, &after).await.cache_prompt);
        drop(slots.lease(&after).await);
        assert!(!used(&slots, &after).await.cache_prompt);
    }

    #[tokio::test]
    async fn a_request_waits_while_every_slot_is_busy() {
        let _guard = hold_async().await;
        let slots = slots(1);
        let ann = scope("server-d", "ann");
        let busy = slots.lease(&ann).await;
        let waiting = tokio::time::timeout(Duration::from_millis(20), slots.lease(&ann)).await;
        assert!(waiting.is_err());
        let next = tokio::spawn({
            let slots = slots.clone();
            async move { slots.lease(&ann).await.granted().id }
        });
        tokio::task::yield_now().await;
        drop(busy);
        assert_eq!(next.await.unwrap(), 0);
        assert_eq!(slots.count(SlotState::Vacant), 1);
    }
}

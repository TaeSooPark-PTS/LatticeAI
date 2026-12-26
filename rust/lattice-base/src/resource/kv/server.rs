//! The numbered slots of a model server that keeps the tokens of each slot to itself.

use std::sync::{Arc, Mutex};

use tokio::sync::Notify;

use super::keep::{Keeping, REST};
use super::{EngineIdentity, PrefixKey, SlotKeeper, SlotPort, SlotState, SlotTable};
use crate::resource::{tasks, WorkClass};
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
    keeping: Option<Keeping>,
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
        Self::build(engine, count, None)
    }

    /// Slots that also survive a restart of the server, through `keeper`.
    pub fn with_keeping(
        engine: EngineIdentity,
        count: usize,
        keeper: Arc<dyn SlotKeeper>,
        port: Arc<dyn SlotPort>,
    ) -> Self {
        Self::build(engine, count, Some(Keeping::new(keeper, port)))
    }

    fn build(engine: EngineIdentity, count: usize, keeping: Option<Keeping>) -> Self {
        Self(Arc::new(Inner {
            engine,
            table: Mutex::new(SlotTable::new(count.max(1))),
            freed: Notify::new(),
            keeping,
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
                let mut lease = SlotLease {
                    slots: self.clone(),
                    granted,
                    key,
                    settled: false,
                    leaving: false,
                };
                lease.recall().await;
                return lease;
            }
            freed.await;
        }
    }

    fn grant(&self, key: Option<&PrefixKey>) -> Option<SlotUse> {
        let mut table = lock(&self.0.table);
        if let (Some(keeping), Some(key)) = (&self.0.keeping, key) {
            if keeping.is_leaving(key) {
                return None;
            }
        }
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

    /// Writes out every slot that changed since it was last written. Call before the server
    /// stops.
    pub async fn keep_all(&self) {
        let Some(keeping) = &self.0.keeping else {
            return;
        };
        for (slot, turn) in keeping.waiting() {
            self.keep(slot, turn).await;
        }
    }

    async fn keep(&self, slot: usize, turn: u64) -> bool {
        let Some(keeping) = &self.0.keeping else {
            return false;
        };
        let Some((lease, key)) = self.take_out(keeping, slot, turn) else {
            return false;
        };
        let id = lease.granted.id;
        keeping.keep(id, key, move || drop(lease)).await
    }

    fn take_out(
        &self,
        keeping: &Keeping,
        slot: usize,
        turn: u64,
    ) -> Option<(SlotLease, PrefixKey)> {
        let mut table = lock(&self.0.table);
        let key = keeping.unchanged_since(slot, turn)?;
        table.claim(slot, &key)?;
        table.advance(slot, SlotState::InFlight);
        keeping.forget(slot);
        keeping.leave(&key);
        let lease = SlotLease {
            slots: self.clone(),
            granted: SlotUse {
                id: u32::try_from(slot).unwrap_or(u32::MAX),
                cache_prompt: true,
            },
            key: Some(key.clone()),
            settled: true,
            leaving: true,
        };
        Some((lease, key))
    }

    /// Writes the slot out once nobody has continued it for a while.
    fn keep_later(&self, slot: usize, turn: u64) {
        if tokio::runtime::Handle::try_current().is_err() {
            return;
        }
        let slots = Arc::downgrade(&self.0);
        tasks::spawn_service("kv.keep", WorkClass::Background, async move {
            tokio::time::sleep(REST).await;
            if let Some(slots) = slots.upgrade() {
                Self(slots).keep(slot, turn).await;
            }
        });
    }
}

/// One slot for the length of one request.
#[derive(Debug)]
pub struct SlotLease {
    slots: ServerSlots,
    granted: SlotUse,
    key: Option<PrefixKey>,
    settled: bool,
    /// The slot is only being written out, so its content stays as it was.
    leaving: bool,
}

impl SlotLease {
    async fn recall(&mut self) {
        if self.granted.cache_prompt {
            return;
        }
        if let (Some(keeping), Some(key)) = (&self.slots.0.keeping, &self.key) {
            self.granted.cache_prompt = keeping.recall(self.granted.id, key).await;
        }
    }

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
        let key = self.key.take();
        let mut later = None;
        let mut table = lock(&self.slots.0.table);
        let kept =
            self.settled && table.park(slot, 0, key.clone(), Vec::new(), false) == SlotState::Idle;
        if !kept {
            table.advance(slot, SlotState::Evicting);
            table.advance(slot, SlotState::Vacant);
        }
        if let (Some(keeping), Some(key)) = (&self.slots.0.keeping, key) {
            if self.leaving {
                keeping.left(&key);
            } else if kept {
                later = Some(keeping.change(slot, key));
            } else {
                keeping.forget(slot);
            }
        }
        drop(table);
        self.slots.0.freed.notify_waiters();
        if let Some(turn) = later {
            self.slots.keep_later(slot, turn);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::Transfer;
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

    /// A keeper and a server that hold each slot as the name of who filled it.
    struct Shelf {
        folder: tempfile::TempDir,
        kept: Mutex<Vec<(PrefixKey, Vec<u8>)>>,
        slots: Mutex<Vec<String>>,
        log: Mutex<Vec<String>>,
    }

    impl Shelf {
        fn new() -> Arc<Self> {
            Arc::new(Self {
                folder: tempfile::tempdir().unwrap(),
                kept: Mutex::default(),
                slots: Mutex::new(vec![String::new(); 4]),
                log: Mutex::default(),
            })
        }

        fn slots(self: &Arc<Self>, count: usize) -> ServerSlots {
            let engine = EngineIdentity::new("m", "t", "c", "f16");
            *lock(&self.slots) = vec![String::new(); 4];
            ServerSlots::with_keeping(engine, count, self.clone(), self.clone())
        }

        fn note(&self, what: &str, slot: u32) {
            lock(&self.log).push(format!("{what} {slot}"));
        }

        fn log(&self) -> Vec<String> {
            std::mem::take(&mut *lock(&self.log))
        }
    }

    impl SlotKeeper for Shelf {
        fn folder(&self) -> &std::path::Path {
            self.folder.path()
        }

        fn keep(&self, key: &PrefixKey, file: &str) -> bool {
            let bytes = std::fs::read(self.folder().join(file)).unwrap();
            let mut kept = lock(&self.kept);
            kept.retain(|(held, _)| held != key);
            kept.push((key.clone(), bytes));
            true
        }

        fn recall(&self, key: &PrefixKey, file: &str) -> bool {
            let kept = lock(&self.kept);
            let found = kept.iter().find(|(held, _)| held == key);
            found.is_some_and(|(_, bytes)| std::fs::write(self.folder().join(file), bytes).is_ok())
        }
    }

    impl SlotPort for Shelf {
        fn save<'a>(&'a self, slot: u32, file: &'a str) -> Transfer<'a, Option<u64>> {
            Box::pin(async move {
                self.note("save", slot);
                tokio::time::sleep(Duration::from_millis(5)).await;
                let text = lock(&self.slots)[slot as usize].clone();
                std::fs::write(self.folder().join(file), &text).unwrap();
                Some(if text == "short" { 10 } else { 1_000 })
            })
        }

        fn restore<'a>(&'a self, slot: u32, file: &'a str) -> Transfer<'a, bool> {
            Box::pin(async move {
                self.note("restore", slot);
                let text = std::fs::read_to_string(self.folder().join(file)).unwrap();
                lock(&self.slots)[slot as usize] = text;
                true
            })
        }
    }

    async fn fill(shelf: &Shelf, slots: &ServerSlots, scope: &str, text: &str) -> SlotUse {
        let mut lease = slots.lease(scope).await;
        lease.accepted();
        lock(&shelf.slots)[lease.granted().id as usize] = text.into();
        lease.granted()
    }

    #[tokio::test(start_paused = true)]
    async fn a_rested_slot_is_written_out_and_found_again_after_a_restart() {
        let _guard = hold_async().await;
        let (shelf, ann) = (Shelf::new(), scope("server-e", "ann"));
        let slots = shelf.slots(2);
        for text in ["one", "two"] {
            fill(&shelf, &slots, &ann, text).await;
            tokio::time::sleep(REST / 2).await;
        }
        assert_eq!(shelf.log(), Vec::<String>::new());
        while lock(&shelf.kept).is_empty() {
            tokio::time::sleep(REST / 4).await;
        }
        assert_eq!(shelf.log(), ["save 0"]);
        slots.keep_all().await;
        assert_eq!(shelf.log(), Vec::<String>::new());
        assert!(fill(&shelf, &slots, &ann, "three").await.cache_prompt);
        assert!(slots.0.keeping.as_ref().unwrap().waiting().len() == 1);
        slots.keep_all().await;
        assert_eq!(shelf.log(), ["save 0"]);

        let next = shelf.slots(2);
        let bob = fill(&shelf, &next, &scope("server-e", "bob"), "short").await;
        assert!(!bob.cache_prompt);
        let mut lease = next.lease(&ann).await;
        lease.accepted();
        assert!(lease.granted().cache_prompt);
        assert_eq!(lock(&shelf.slots)[lease.granted().id as usize], "three");
        drop(lease);
        assert_eq!(shelf.log(), ["restore 1"]);
        next.keep_all().await;
        assert_eq!(lock(&shelf.kept).len(), 1, "a short prompt is not kept");
        assert_eq!(std::fs::read_dir(shelf.folder.path()).unwrap().count(), 0);
    }

    #[tokio::test]
    async fn a_request_waits_for_its_own_prompt_while_that_is_written_out() {
        let _guard = hold_async().await;
        let (shelf, ann) = (Shelf::new(), scope("server-f", "ann"));
        let slots = shelf.slots(2);
        let first = fill(&shelf, &slots, &ann, "one").await;
        let writing = tokio::spawn({
            let slots = slots.clone();
            async move { slots.keep_all().await }
        });
        while shelf.log().is_empty() {
            tokio::task::yield_now().await;
        }
        assert!(!used(&slots, &scope("server-f", "bob")).await.cache_prompt);
        let next = used(&slots, &ann).await;
        assert_eq!((next.id, next.cache_prompt), (first.id, true));
        writing.await.unwrap();
        retire_workspace("server-f");
        slots.keep_all().await;
        assert_eq!(shelf.log(), Vec::<String>::new());
    }
}

use std::collections::HashMap;
use std::time::Instant;

use super::token::{Chain, Tag};
use super::{Budget, Refusal};
use crate::Clock;

const FIRST_SWEEP: usize = 1024;

#[derive(Default)]
struct Entry {
    used: Budget,
    revoked: bool,
    expires_ms: u64,
}

/// What this authority remembers about the tokens in use. Entries go when their token expires.
pub(super) struct Ledger {
    pub epoch: u64,
    clock: SteadyClock,
    entries: HashMap<Tag, Entry>,
    sweep_at: usize,
}

impl Ledger {
    pub fn new(epoch: u64, clock: Clock) -> Self {
        Self {
            epoch,
            clock: SteadyClock::new(clock),
            entries: HashMap::new(),
            sweep_at: FIRST_SWEEP,
        }
    }

    pub fn now_ms(&mut self) -> u64 {
        self.clock.now_ms()
    }

    pub fn advance(&mut self, epoch: u64) {
        if epoch > self.epoch {
            self.epoch = epoch;
            self.entries.clear();
        }
    }

    pub fn live(&mut self, chain: &Chain) -> Result<(), Refusal> {
        if chain.origin.policy_epoch != self.epoch {
            return Err(Refusal::OldEpoch);
        }
        let now = self.now_ms();
        if chain.links.iter().any(|link| now >= link.expires_ms) {
            return Err(Refusal::Expired);
        }
        let revoked = chain
            .links
            .iter()
            .any(|link| self.entries.get(&link.tag).is_some_and(|e| e.revoked));
        if revoked {
            return Err(Refusal::Revoked);
        }
        Ok(())
    }

    /// What the token may still use, given what its parents and their other children used.
    pub fn left(&self, chain: &Chain) -> Budget {
        chain
            .links
            .iter()
            .map(|link| {
                self.entries
                    .get(&link.tag)
                    .map_or(link.limit, |entry| link.limit.minus(&entry.used))
            })
            .reduce(|least, next| least.least(&next))
            .unwrap_or_default()
    }

    /// Charges the token and every token it came from, or none of them.
    pub fn charge(&mut self, chain: &Chain, cost: &Budget) -> Result<(), Refusal> {
        if !cost.within(&self.left(chain)) {
            return Err(Refusal::Budget);
        }
        for link in &chain.links {
            let entry = self.entry(link.tag, link.expires_ms);
            entry.used = entry.used.plus(cost).ok_or(Refusal::Budget)?;
        }
        Ok(())
    }

    pub fn revoke(&mut self, tag: Tag, expires_ms: u64) {
        self.entry(tag, expires_ms).revoked = true;
    }

    fn entry(&mut self, tag: Tag, expires_ms: u64) -> &mut Entry {
        if self.entries.len() >= self.sweep_at {
            let now = self.now_ms();
            self.entries.retain(|_, entry| entry.expires_ms > now);
            self.sweep_at = FIRST_SWEEP.max(self.entries.len() * 2);
        }
        self.entries.entry(tag).or_insert_with(|| Entry {
            expires_ms,
            ..Entry::default()
        })
    }

    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.entries.len()
    }
}

/// Wall time that never goes back, so turning the clock back revives no token. The wall clock
/// keeps counting while the machine sleeps; the monotonic one may not.
struct SteadyClock {
    wall: Clock,
    base_ms: u64,
    started: Instant,
    latest_ms: u64,
}

impl SteadyClock {
    fn new(wall: Clock) -> Self {
        let base_ms = wall_ms(&wall);
        Self {
            wall,
            base_ms,
            started: Instant::now(),
            latest_ms: base_ms,
        }
    }

    fn now_ms(&mut self) -> u64 {
        let elapsed = u64::try_from(self.started.elapsed().as_millis()).unwrap_or(u64::MAX);
        self.latest_ms = self
            .latest_ms
            .max(wall_ms(&self.wall))
            .max(self.base_ms.saturating_add(elapsed));
        self.latest_ms
    }
}

fn wall_ms(clock: &Clock) -> u64 {
    (clock.now() * 1_000.0) as u64
}

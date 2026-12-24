//! The states of prompt slots and the choice of what a new request may continue.

use super::{PrefixKey, PrefixTree, BLOCK_TOKENS};

/// Where a slot is between two uses.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SlotState {
    /// Holds nothing.
    Vacant,
    /// Reserved while the engine makes the sequence.
    Loading,
    /// The engine is reading a prompt into it.
    Prefilling,
    /// Owned by a request that isn't generating.
    Ready,
    /// Owned by a request that is generating.
    InFlight,
    /// Owned by nobody; the prompt in it may be continued under the same key.
    Idle,
    /// Something it was made from was withdrawn. Never continued.
    Stale,
    /// The engine was told to drop it and hasn't confirmed.
    Evicting,
    /// The engine could not drop it. Never used again.
    Quarantined,
}

impl SlotState {
    pub fn may_become(self, next: Self) -> bool {
        use SlotState::{
            Evicting, Idle, InFlight, Loading, Prefilling, Quarantined, Ready, Stale, Vacant,
        };
        matches!(
            (self, next),
            (Vacant, Loading)
                | (Loading, Prefilling | Ready | Evicting | Vacant)
                | (Prefilling, Ready | Evicting)
                | (Ready, Prefilling | InFlight | Idle | Stale | Evicting)
                | (InFlight, Ready | Idle | Stale | Evicting)
                | (Idle, Ready | Stale | Evicting)
                | (Stale, Evicting)
                | (Evicting, Vacant | Quarantined)
        )
    }
}

#[derive(Debug)]
struct Slot {
    state: SlotState,
    key: Option<PrefixKey>,
    sequence: u64,
    tokens: Vec<u32>,
    checkpoint: bool,
    used: u64,
}

impl Slot {
    fn vacant() -> Self {
        Self {
            state: SlotState::Vacant,
            key: None,
            sequence: 0,
            tokens: Vec::new(),
            checkpoint: false,
            used: 0,
        }
    }
}

/// An idle slot a prompt can continue.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Reuse {
    pub slot: usize,
    pub sequence: u64,
    /// Leading tokens of the prompt it already holds.
    pub shared: usize,
    /// Whether it holds tokens after those, which have to be taken back first.
    pub rewinds: bool,
    /// Whether it was put aside to start many prompts, so that a copy should be used.
    pub checkpoint: bool,
}

/// All slots of one loaded model.
#[derive(Debug)]
pub struct SlotTable {
    slots: Vec<Slot>,
    idle: PrefixTree<PrefixKey>,
    clock: u64,
}

impl SlotTable {
    pub fn new(count: usize) -> Self {
        Self {
            slots: (0..count).map(|_| Slot::vacant()).collect(),
            idle: PrefixTree::default(),
            clock: 0,
        }
    }

    pub fn state(&self, slot: usize) -> SlotState {
        self.slots[slot].state
    }

    pub fn count(&self, state: SlotState) -> usize {
        self.slots.iter().filter(|slot| slot.state == state).count()
    }

    pub fn checkpoints(&self) -> usize {
        self.slots.iter().filter(|slot| slot.checkpoint).count()
    }

    /// The checkpoint used last among the idle ones, with the sequence it holds and its key.
    pub fn idle_checkpoint(&self) -> Option<(usize, u64, PrefixKey)> {
        self.slots
            .iter()
            .enumerate()
            .filter(|(_, slot)| slot.checkpoint && slot.state == SlotState::Idle)
            .max_by_key(|(_, slot)| slot.used)
            .and_then(|(at, slot)| Some((at, slot.sequence, slot.key.clone()?)))
    }

    /// Distinct prompt blocks held by idle slots.
    pub fn idle_blocks(&self) -> usize {
        self.idle.blocks()
    }

    /// Moves a slot on, unless its state doesn't allow that.
    pub fn advance(&mut self, slot: usize, next: SlotState) -> bool {
        let from = self.slots[slot].state;
        if !from.may_become(next) {
            return false;
        }
        if from == SlotState::Idle {
            let held = &self.slots[slot];
            if let Some(key) = &held.key {
                self.idle.remove(key, slot, &held.tokens);
            }
        }
        if next == SlotState::Vacant {
            self.slots[slot] = Slot::vacant();
        }
        self.slots[slot].state = next;
        true
    }

    /// Takes a vacant slot, if there is one.
    pub fn reserve(&mut self) -> Option<usize> {
        let slot = self
            .slots
            .iter()
            .position(|slot| slot.state == SlotState::Vacant)?;
        self.advance(slot, SlotState::Loading).then_some(slot)
    }

    /// Leaves a finished prompt for later requests under the same key.
    ///
    /// Returns the state it ends in: `Stale` when it may not be continued any more.
    pub fn park(
        &mut self,
        slot: usize,
        sequence: u64,
        key: Option<PrefixKey>,
        tokens: Vec<u32>,
        checkpoint: bool,
    ) -> SlotState {
        let current = key.as_ref().is_some_and(PrefixKey::is_current);
        let next = if current {
            SlotState::Idle
        } else {
            SlotState::Stale
        };
        if !self.advance(slot, next) {
            return self.slots[slot].state;
        }
        self.clock += 1;
        if let (true, Some(key)) = (current, &key) {
            self.idle.insert(key.clone(), slot, &tokens);
        }
        self.slots[slot] = Slot {
            state: next,
            key,
            sequence,
            tokens,
            checkpoint,
            used: self.clock,
        };
        next
    }

    /// Marks every idle slot whose scope was withdrawn and returns those to drop.
    pub fn sweep(&mut self) -> Vec<(usize, u64)> {
        for at in 0..self.slots.len() {
            let slot = &self.slots[at];
            let withdrawn = slot.key.as_ref().is_none_or(|key| !key.is_current());
            if slot.state == SlotState::Idle && withdrawn {
                self.advance(at, SlotState::Stale);
            }
        }
        self.slots
            .iter()
            .enumerate()
            .filter(|(_, slot)| slot.state == SlotState::Stale)
            .map(|(at, slot)| (at, slot.sequence))
            .collect()
    }

    /// The idle slot under `key` that spares the most work for `prompt`.
    ///
    /// At least one token is always left to evaluate. Unless `rewindable`, only a slot whose
    /// whole content starts the prompt counts. `checkpoints` says whether checkpoints may be used.
    pub fn best(
        &self,
        key: &PrefixKey,
        prompt: &[u32],
        rewindable: bool,
        checkpoints: bool,
    ) -> Option<Reuse> {
        if !key.is_current() || prompt.is_empty() {
            return None;
        }
        self.idle
            .sharing(key, prompt)
            .into_iter()
            .filter_map(|(at, known)| {
                let slot = &self.slots[at];
                if slot.checkpoint && !checkpoints {
                    return None;
                }
                let same = slot.tokens[known..]
                    .iter()
                    .zip(&prompt[known..])
                    .take_while(|(held, asked)| held == asked)
                    .count();
                let shared = (known + same).min(prompt.len() - 1);
                let rewinds = shared < slot.tokens.len();
                let worth = if rewinds {
                    rewindable && shared >= BLOCK_TOKENS
                } else {
                    shared > 0
                };
                worth.then_some((
                    (shared, !rewinds, slot.used),
                    Reuse {
                        slot: at,
                        sequence: slot.sequence,
                        shared,
                        rewinds,
                        checkpoint: slot.checkpoint,
                    },
                ))
            })
            .max_by_key(|(rank, _)| *rank)
            .map(|(_, reuse)| reuse)
    }

    /// Hands an idle slot to a request under `key` and returns the tokens it holds.
    ///
    /// Refused, whatever `best` said before, when the key differs or was withdrawn since.
    pub fn claim(&mut self, slot: usize, key: &PrefixKey) -> Option<Vec<u32>> {
        let held = &self.slots[slot];
        if held.state != SlotState::Idle || held.key.as_ref() != Some(key) || !key.is_current() {
            return None;
        }
        self.advance(slot, SlotState::Ready)
            .then(|| self.slots[slot].tokens.clone())
    }

    /// The slot last bound to `key`, for a server that keeps the tokens to itself.
    pub fn bound(&self, key: &PrefixKey) -> Option<usize> {
        self.slots
            .iter()
            .enumerate()
            .filter(|(_, slot)| slot.state == SlotState::Idle && slot.key.as_ref() == Some(key))
            .max_by_key(|(_, slot)| slot.used)
            .map(|(at, _)| at)
    }

    /// The idle slot to give up first: the least recently used, checkpoints last. `keep` is never
    /// chosen.
    pub fn least_needed(&self, keep: Option<usize>) -> Option<(usize, u64)> {
        self.slots
            .iter()
            .enumerate()
            .filter(|(at, slot)| slot.state == SlotState::Idle && Some(*at) != keep)
            .min_by_key(|(_, slot)| (slot.checkpoint, slot.used))
            .map(|(at, slot)| (at, slot.sequence))
    }
}

#[cfg(test)]
mod tests {
    use super::super::testing::key;
    use super::*;
    use crate::runtime::epoch::{retire_workspace, testing::hold};

    fn run(token: u32, len: usize) -> Vec<u32> {
        vec![token; len]
    }

    fn parked(table: &mut SlotTable, key: &PrefixKey, tokens: Vec<u32>, checkpoint: bool) -> usize {
        let slot = table.reserve().unwrap();
        assert!(table.advance(slot, SlotState::Ready));
        assert!(table.advance(slot, SlotState::InFlight));
        let state = table.park(
            slot,
            slot as u64 + 10,
            Some(key.clone()),
            tokens,
            checkpoint,
        );
        assert_eq!(state, SlotState::Idle);
        slot
    }

    #[test]
    fn states_only_move_along_the_machine() {
        use SlotState::*;
        for (from, next) in [
            (Vacant, Ready),
            (Vacant, Idle),
            (Stale, Idle),
            (Stale, Ready),
            (Stale, InFlight),
            (Evicting, Idle),
            (Evicting, Ready),
            (Quarantined, Vacant),
            (Quarantined, Loading),
            (Idle, InFlight),
        ] {
            assert!(!from.may_become(next), "{from:?} -> {next:?}");
        }
        let mut table = SlotTable::new(1);
        for next in [Loading, Prefilling, Ready, InFlight, Stale, Evicting] {
            assert!(table.advance(0, next), "{next:?}");
        }
        assert!(!table.advance(0, Idle));
        assert_eq!(table.state(0), Evicting);
        assert!(table.advance(0, Quarantined));
        assert_eq!(table.reserve(), None);
    }

    #[test]
    fn a_prompt_continues_the_slot_that_spares_the_most() {
        let _guard = hold();
        let who = key("slots-best", "ann");
        let mut table = SlotTable::new(4);
        let short = parked(&mut table, &who, run(1, 200), false);
        let mut other = run(1, 300);
        other.extend(run(9, 50));
        let long = parked(&mut table, &who, other, false);
        let mut prompt = run(1, 400);
        prompt.extend(run(2, 10));
        let rewound = table.best(&who, &prompt, true, true).unwrap();
        assert_eq!(
            (rewound.slot, rewound.shared, rewound.rewinds),
            (long, 300, true)
        );
        let appended = table.best(&who, &prompt, false, true).unwrap();
        assert_eq!(
            (appended.slot, appended.shared, appended.rewinds),
            (short, 200, false)
        );
        let same = table.best(&who, &run(1, 200), true, true).unwrap();
        assert_eq!((same.shared, same.rewinds), (199, true));
        assert_eq!(table.best(&who, &run(1, 200), false, true), None);
        assert_eq!(table.best(&who, &run(3, 400), true, true), None);
        assert_eq!(table.best(&who, &[], true, true), None);
    }

    #[test]
    fn nobody_else_and_no_other_model_continues_a_prompt() {
        let _guard = hold();
        let who = key("slots-owner", "ann");
        let mut table = SlotTable::new(2);
        let slot = parked(&mut table, &who, run(1, 500), false);
        let mut model = who.clone();
        model.engine = super::super::EngineIdentity::new("model", "tokenizer", "chatml", "q8");
        for other in [
            key("slots-owner", "bob"),
            key("slots-elsewhere", "ann"),
            model,
        ] {
            assert_eq!(table.best(&other, &run(1, 600), true, true), None);
            assert_eq!(table.claim(slot, &other), None);
            assert_eq!(table.bound(&other), None);
        }
        assert_eq!(table.claim(slot, &who), Some(run(1, 500)));
        assert_eq!(table.claim(slot, &who), None);
    }

    #[test]
    fn a_withdrawn_slot_is_never_continued() {
        let _guard = hold();
        let who = key("slots-withdrawn", "ann");
        let mut table = SlotTable::new(3);
        let slot = parked(&mut table, &who, run(1, 500), false);
        let running = table.reserve().unwrap();
        table.advance(running, SlotState::Ready);
        table.advance(running, SlotState::InFlight);
        let seen = table.best(&who, &run(1, 600), true, true).unwrap();
        retire_workspace("slots-withdrawn");
        let again = key("slots-withdrawn", "ann");
        assert_eq!(table.best(&who, &run(1, 600), true, true), None);
        assert_eq!(table.best(&again, &run(1, 600), true, true), None);
        assert_eq!(table.claim(seen.slot, &who), None);
        assert_eq!(table.claim(seen.slot, &again), None);
        assert_eq!(
            table.park(running, 5, Some(who), run(1, 700), false),
            SlotState::Stale
        );
        assert_eq!(table.sweep(), vec![(slot, slot as u64 + 10), (running, 5)]);
        assert_eq!(table.idle_blocks(), 0);
        assert_eq!(table.count(SlotState::Idle), 0);
    }

    #[test]
    fn checkpoints_are_given_up_last_and_only_used_when_allowed() {
        let _guard = hold();
        let who = key("slots-checkpoint", "ann");
        let mut table = SlotTable::new(3);
        let system = parked(&mut table, &who, run(1, 256), true);
        let talk = parked(&mut table, &who, run(1, 300), false);
        assert_eq!(table.least_needed(None), Some((talk, talk as u64 + 10)));
        assert_eq!(
            table.least_needed(Some(talk)),
            Some((system, system as u64 + 10))
        );
        let mut prompt = run(1, 280);
        prompt.extend(run(2, 40));
        let reuse = table.best(&who, &prompt, false, true).unwrap();
        assert!(reuse.checkpoint && reuse.slot == system && reuse.shared == 256);
        assert_eq!(table.best(&who, &prompt, false, false), None);
        assert_eq!(table.checkpoints(), 1);
        assert!(table.advance(system, SlotState::Evicting));
        assert!(table.advance(system, SlotState::Vacant));
        assert_eq!(table.checkpoints(), 0);
    }

    #[test]
    fn finding_a_long_prompt_among_many_slots_is_quick() {
        let _guard = hold();
        let who = key("slots-speed", "ann");
        let mut table = SlotTable::new(16);
        let prompt: Vec<u32> = (0..32_768).collect();
        for at in 0..16_usize {
            let mut held = prompt[..2_000 * (at + 1)].to_vec();
            held.push(u32::MAX);
            parked(&mut table, &who, held, false);
        }
        let round = || {
            let mut times: Vec<_> = (0..200)
                .map(|_| {
                    let start = std::time::Instant::now();
                    let reuse = table.best(&who, &prompt, true, true).unwrap();
                    assert_eq!(reuse.shared, 32_000);
                    start.elapsed()
                })
                .collect();
            times.sort();
            times[189]
        };
        // WHY: other tests share the processor, and what they take only ever adds to a time.
        let p95 = (0..5).map(|_| round()).min().unwrap();
        println!("cag lookup p95 {p95:?}");
        assert!(p95 < std::time::Duration::from_millis(5), "{p95:?}");
    }
}

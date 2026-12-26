//! What holds for every content of all eight slots, also one that no worker would write.
//!
//! These are proofs about one process at a time. That the guard and the worker see each other
//! in time is a question of memory order, which the models under `tests/models` answer.

use super::*;

fn any_slot() -> HeldSlot {
    HeldSlot {
        state: AtomicU32::new(kani::any()),
        gesture: AtomicU32::new(kani::any()),
        code: AtomicU32::new(kani::any()),
        reserved: AtomicU32::new(0),
        seq: AtomicU64::new(kani::any()),
        lease_generation: AtomicU64::new(kani::any()),
        heartbeat_ms: AtomicU64::new(kani::any()),
        x: AtomicU64::new(kani::any()),
        y: AtomicU64::new(kani::any()),
    }
}

fn any_ledger() -> HeldInputLedger {
    let abort_epoch: u64 = kani::any();
    kani::assume(abort_epoch < u64::MAX);
    HeldInputLedger {
        magic: AtomicU64::new(kani::any()),
        boot_high: AtomicU64::new(kani::any()),
        boot_low: AtomicU64::new(kani::any()),
        abort_epoch: AtomicU64::new(abort_epoch),
        worker_pid: AtomicU64::new(kani::any()),
        worker_start: AtomicU64::new(kani::any()),
        needs_review: AtomicU64::new(kani::any()),
        guard_beat_ms: AtomicU64::new(kani::any()),
        slots: std::array::from_fn(|_| any_slot()),
    }
}

fn any_gesture() -> Gesture {
    match kani::any::<u8>() {
        0 => Gesture::Press,
        1 => Gesture::Drag,
        _ => Gesture::Key,
    }
}

fn states(ledger: &HeldInputLedger) -> [u32; SLOTS] {
    std::array::from_fn(|index| ledger.slots[index].state.load(Ordering::Acquire))
}

#[kani::proof]
#[kani::unwind(9)]
fn only_one_side_ever_claims_a_release() {
    let ledger = any_ledger();
    let before = states(&ledger);
    let slot: usize = kani::any();
    let first = ledger.claim_release(slot);
    let claimable = slot < SLOTS && matches!(before[slot], INTENT | POSTED);
    assert_eq!(first.is_ok(), claimable);
    assert!(ledger.claim_release(slot).is_err());
    assert!(ledger.posted(slot).is_err());
    ledger.withdraw(slot);
    let after = states(&ledger);
    let any: usize = kani::any_where(|index| *index < SLOTS);
    let expected = if any == slot && claimable {
        RELEASING
    } else {
        before[any]
    };
    assert_eq!(after[any], expected);
    kani::cover!(first.is_ok());
}

#[kani::proof]
#[kani::unwind(9)]
fn a_press_is_written_down_in_a_free_slot_or_refused() {
    let ledger = any_ledger();
    let before = states(&ledger);
    let epoch: u64 = kani::any();
    let gesture = any_gesture();
    let (code, at): (u32, (f64, f64)) = (kani::any(), (kani::any(), kani::any()));
    let answer = ledger.intend(gesture, code, at, kani::any(), kani::any(), epoch);
    let after = states(&ledger);
    let any: usize = kani::any_where(|index| *index < SLOTS);
    match answer {
        Ok(slot) => {
            assert_eq!(epoch, ledger.abort_epoch());
            assert_eq!(before[slot], FREE);
            assert_eq!(after[slot], INTENT);
            assert!(any == slot || after[any] == before[any]);
            let kept = &ledger.slots[slot];
            assert_eq!(
                Gesture::decode(kept.gesture.load(Ordering::Relaxed)),
                gesture
            );
            assert_eq!(kept.code.load(Ordering::Relaxed), code);
            assert_eq!(kept.x.load(Ordering::Relaxed), at.0.to_bits());
            assert_eq!(kept.y.load(Ordering::Relaxed), at.1.to_bits());
        }
        Err(HoldError::Aborted) => {
            assert_ne!(epoch, ledger.abort_epoch());
            assert_eq!(after[any], before[any]);
        }
        Err(error) => {
            assert_eq!(error, HoldError::Full);
            assert_ne!(before[any], FREE);
            assert_eq!(after[any], before[any]);
        }
    }
    kani::cover!(answer == Ok(SLOTS - 1));
    kani::cover!(answer == Err(HoldError::Full));
}

#[kani::proof]
#[kani::unwind(9)]
fn the_guard_steps_in_exactly_when_it_has_to() {
    let ledger = any_ledger();
    let (alive, now): (bool, u64) = (kani::any(), kani::any());
    let mut expected = false;
    for slot in &ledger.slots {
        let down = !matches!(slot.state.load(Ordering::Acquire), FREE | CLAIMING);
        let beat = slot.heartbeat_ms.load(Ordering::Acquire);
        expected |= down && (!alive || (now >= beat && now - beat >= HANG_MS));
    }
    assert_eq!(ledger.needs_recovery(alive, now), expected);
    kani::cover!(expected && alive);
}

#[kani::proof]
#[kani::unwind(17)]
fn a_record_of_another_boot_is_never_taken_over() {
    let ledger = any_ledger();
    let (ours, asked): ([u8; 16], [u8; 16]) = (kani::any(), kani::any());
    let (pid, start): (u32, u64) = (kani::any(), kani::any());
    ledger.open_session(ours, pid, start);
    assert_eq!(ledger.belongs_to(asked), ours == asked);
    assert_eq!(ledger.worker(), (pid, start));
    assert!(!ledger.needs_review());
    assert!(!ledger.needs_recovery(false, kani::any()));
}

/// A desktop that answers every question in any way it likes and checks what it is told to do.
struct AnyDesktop<'a> {
    ledger: &'a HeldInputLedger,
    epoch: u64,
    ended: Option<bool>,
    down: Option<usize>,
    a_persons: Option<usize>,
    escaped: Option<usize>,
    let_go: [bool; SLOTS],
    stuck: [bool; SLOTS],
}

impl GuardPlatform for AnyDesktop<'_> {
    fn end_worker(&mut self, _: u32, _: u64) -> bool {
        assert_eq!(self.ledger.abort_epoch(), self.epoch + 1);
        let ended = kani::any();
        self.ended = Some(ended);
        ended
    }

    fn is_down(&mut self, input: &HeldInput) -> bool {
        assert_eq!(self.ended, Some(true));
        let down: bool = kani::any();
        self.down = down.then_some(input.slot);
        down
    }

    fn is_physically_down(&mut self, input: &HeldInput) -> bool {
        let held: bool = kani::any();
        self.a_persons = held.then_some(input.slot);
        held
    }

    fn press_escape(&mut self) -> bool {
        self.escaped = self.down;
        kani::any()
    }

    fn drag_cancelled(&mut self, _: &HeldInput) -> bool {
        kani::any()
    }

    fn release(&mut self, input: &HeldInput) -> bool {
        assert_eq!(self.down, Some(input.slot));
        assert_ne!(self.a_persons, Some(input.slot));
        assert!(input.gesture != Gesture::Drag || self.escaped == Some(input.slot));
        assert!(!self.let_go[input.slot]);
        self.let_go[input.slot] = true;
        let done = kani::any();
        self.stuck[input.slot] = !done;
        done
    }
}

/// Every slot state at once, in one fixed order. What the slots hold and what the desktop answers
/// is arbitrary.
#[kani::proof]
#[kani::unwind(9)]
fn the_guard_lets_go_of_everything_and_of_nothing_a_person_holds() {
    let before = [
        INTENT, POSTED, RELEASING, CLAIMING, FREE, POSTED, INTENT, RELEASING,
    ];
    let mut ledger = any_ledger();
    for (slot, state) in ledger.slots.iter_mut().zip(before) {
        slot.state = AtomicU32::new(state);
    }
    let mut desktop = AnyDesktop {
        ledger: &ledger,
        epoch: ledger.abort_epoch(),
        ended: None,
        down: None,
        a_persons: None,
        escaped: None,
        let_go: [false; SLOTS],
        stuck: [false; SLOTS],
    };
    let answer = recover(&ledger, &mut desktop);
    let after = states(&ledger);
    let any: usize = kani::any_where(|index| *index < SLOTS);
    let was_held = !matches!(before[any], FREE | CLAIMING);
    match &answer {
        Ok(_) => {
            assert!(!was_held || ledger.needs_review());
            if was_held && !desktop.stuck[any] {
                assert_eq!(after[any], FREE);
            } else if was_held {
                assert!(!matches!(after[any], FREE | CLAIMING));
            } else {
                assert_eq!(after[any], before[any]);
                assert!(!desktop.let_go[any]);
            }
        }
        Err(_) => {
            assert_eq!(desktop.ended, Some(false));
            assert_eq!(after[any], before[any]);
            assert!(!desktop.let_go[any]);
        }
    }
    kani::cover!(answer.is_ok() && desktop.let_go[0] && desktop.let_go[SLOTS - 1]);
    kani::cover!(answer.is_ok() && desktop.stuck[any]);
    std::mem::forget(answer);
}

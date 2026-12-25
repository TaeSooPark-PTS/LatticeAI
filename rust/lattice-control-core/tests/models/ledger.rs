use loom::sync::atomic::{AtomicU32, Ordering};
use loom::sync::Arc;
use loom::thread;

use crate::held::{
    recover, Gesture, GuardPlatform, HeldInput, HeldInputLedger, HoldError, Outcome,
};
use crate::port::Holds;
use crate::sync::WITHOUT_FENCES;
use lattice_harness_api::computer::LogicalPoint;
use lattice_harness_api::HarnessError;

fn opened() -> Arc<HeldInputLedger> {
    let ledger = HeldInputLedger::default();
    ledger.open_session([1; 16], 1, 1);
    Arc::new(ledger)
}

fn intend(ledger: &HeldInputLedger, code: u32) -> Result<usize, HoldError> {
    let at = (f64::from(code), f64::from(code));
    ledger.intend(Gesture::Key, code, at, 1, 10, 0)
}

fn an_abort_against_a_press() {
    let ledger = opened();
    let worker = {
        let ledger = ledger.clone();
        thread::spawn(move || intend(&ledger, 3))
    };
    ledger.raise_abort();
    let seen = ledger.held();
    if let Ok(slot) = worker.join().unwrap() {
        assert_eq!(seen.len(), 1, "a press that the abort did not see");
        assert_eq!((seen[0].slot, seen[0].code, seen[0].x), (slot, 3, 3.0));
    } else {
        assert!(ledger.held().is_empty());
    }
    assert_eq!(intend(&ledger, 4), Err(HoldError::Aborted));
}

#[test]
fn a_press_is_refused_or_seen_by_whoever_raised_the_abort() {
    loom::model(an_abort_against_a_press);
}

#[test]
#[should_panic(expected = "a press that the abort did not see")]
fn the_check_finds_the_race_when_the_fences_are_left_out() {
    WITHOUT_FENCES.set(true);
    loom::model(an_abort_against_a_press);
}

#[test]
fn two_presses_never_share_or_mix_a_slot() {
    loom::model(|| {
        let ledger = opened();
        let other = {
            let ledger = ledger.clone();
            thread::spawn(move || intend(&ledger, 1).unwrap())
        };
        let here = intend(&ledger, 2).unwrap();
        for input in ledger.held() {
            assert_eq!(f64::from(input.code), input.x);
            assert_eq!(f64::from(input.code), input.y);
        }
        assert_ne!(other.join().unwrap(), here);
        let mut codes: Vec<_> = ledger.held().iter().map(|input| input.code).collect();
        codes.sort_unstable();
        assert_eq!(codes, [1, 2]);
    });
}

#[test]
fn the_worker_and_the_guard_never_both_let_go() {
    loom::model(|| {
        let ledger = opened();
        let slot = intend(&ledger, 1).unwrap();
        ledger.posted(slot).unwrap();
        let released = Arc::new(AtomicU32::new(0));
        let guard = {
            let (ledger, released) = (ledger.clone(), released.clone());
            thread::spawn(move || {
                if ledger.claim_release(slot).is_ok() {
                    released.fetch_add(1, Ordering::Relaxed);
                }
            })
        };
        if ledger.claim_release(slot).is_ok() {
            released.fetch_add(1, Ordering::Relaxed);
        }
        guard.join().unwrap();
        assert_eq!(released.load(Ordering::Relaxed), 1);
    });
}

struct Desk {
    worker: Option<thread::JoinHandle<bool>>,
    down: Arc<AtomicU32>,
}

impl GuardPlatform for Desk {
    fn end_worker(&mut self, _: u32, _: u64) -> bool {
        self.worker
            .take()
            .is_none_or(|worker| worker.join().is_ok())
    }

    fn is_down(&mut self, _: &HeldInput) -> bool {
        self.down.load(Ordering::Acquire) == 1
    }

    fn is_physically_down(&mut self, _: &HeldInput) -> bool {
        false
    }

    fn press_escape(&mut self) -> bool {
        true
    }

    fn drag_cancelled(&mut self, _: &HeldInput) -> bool {
        true
    }

    fn release(&mut self, _: &HeldInput) -> bool {
        self.down.store(0, Ordering::Release);
        true
    }
}

fn press_and_leave(ledger: &HeldInputLedger, down: &AtomicU32, fails: bool) -> bool {
    let now = || 10;
    let holds = Holds::new(ledger, 1, &now);
    let at = LogicalPoint { x: 1.0, y: 1.0 };
    let pressed = holds.press(Gesture::Key, 5, at, || {
        if fails {
            return Err(HarnessError::invalid("no event"));
        }
        down.store(1, Ordering::Release);
        Ok(())
    });
    pressed.is_ok()
}

fn nothing_stays_down(fails: bool) {
    loom::model(move || {
        let ledger = opened();
        let down = Arc::new(AtomicU32::new(0));
        let worker = {
            let (ledger, down) = (ledger.clone(), down.clone());
            thread::spawn(move || press_and_leave(&ledger, &down, fails))
        };
        let mut desk = Desk {
            worker: Some(worker),
            down: down.clone(),
        };
        let outcomes = recover(&ledger, &mut desk).unwrap();
        assert_eq!(down.load(Ordering::Acquire), 0, "an input was left down");
        assert!(ledger.held().is_empty());
        assert!(outcomes
            .iter()
            .all(|(_, outcome)| *outcome != Outcome::Stuck));
    });
}

#[test]
fn whatever_an_ended_worker_pressed_is_let_go() {
    nothing_stays_down(false);
}

#[test]
fn a_press_that_failed_leaves_nothing_for_the_guard() {
    nothing_stays_down(true);
}

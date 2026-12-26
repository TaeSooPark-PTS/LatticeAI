use loom::sync::atomic::{AtomicU32, Ordering};
use loom::sync::Arc;
use loom::thread;

use crate::action::*;
use crate::actor::{LeaseActor, PermitRefusal, StopHandle};
use crate::clock::BootMs;
use crate::lease::{ActionLease, LeaseBudget};
use crate::permit::{dispatch, Actuator, DispatchRefusal, LiveState};
use crate::predicates::{Grounding, StabilityEvidence};
use crate::sink::{HostClass, TextSinkProof};
use crate::target::{ProcessIdentity, SurfacePin, TargetPin};
use crate::word::{LeaseWord, ReserveError};
use lattice_harness_api::computer::InputEvent;

#[path = "../common/fixtures.rs"]
mod fixtures;
use fixtures::*;

const GENERATION: u32 = 7;
const NO_LIMIT: u16 = u16::MAX;

fn spend(word: &LeaseWord, used: bool) -> bool {
    let reserved = word.reserve(GENERATION, NO_LIMIT).is_ok();
    if reserved {
        word.settle(GENERATION, used);
    }
    reserved
}

#[test]
fn one_action_is_never_spent_twice() {
    loom::model(|| {
        let word = Arc::new(LeaseWord::new(GENERATION, 1));
        let others: Vec<_> = (0..2)
            .map(|_| {
                let word = word.clone();
                thread::spawn(move || spend(&word, true))
            })
            .collect();
        let here = spend(&word, true);
        let spent = others.into_iter().map(|other| other.join().unwrap());
        assert_eq!(spent.filter(|spent| *spent).count() + usize::from(here), 1);
        let end = word.load();
        assert_eq!((end.remaining, end.inflight), (0, 0));
    });
}

#[test]
fn an_unused_action_comes_back_once() {
    loom::model(|| {
        let word = Arc::new(LeaseWord::new(GENERATION, 2));
        let other = {
            let word = word.clone();
            thread::spawn(move || spend(&word, false))
        };
        assert!(spend(&word, true));
        assert!(other.join().unwrap());
        let end = word.load();
        assert_eq!((end.remaining, end.inflight), (1, 0));
    });
}

#[test]
fn nothing_is_reserved_or_refunded_after_a_revocation() {
    loom::model(|| {
        let word = Arc::new(LeaseWord::new(GENERATION, 2));
        let revoked = Arc::new(AtomicU32::new(0));
        let other = {
            let (word, revoked) = (word.clone(), revoked.clone());
            thread::spawn(move || {
                let known = revoked.load(Ordering::Acquire) == 1;
                let answer = word.reserve(GENERATION, NO_LIMIT);
                if known {
                    assert_eq!(answer, Err(ReserveError::Revoked));
                }
                answer.is_ok()
            })
        };
        assert_eq!(word.revoke(), GENERATION + 1);
        revoked.store(1, Ordering::Release);
        let left = word.load().remaining;
        let reserved = other.join().unwrap();
        assert_eq!(word.load().remaining, left);
        assert_eq!(left, 2 - u32::from(reserved));
        if reserved {
            word.settle(GENERATION, false);
        }
        let end = word.load();
        assert_eq!((end.remaining, end.inflight), (left, 0));
    });
}

#[test]
fn no_more_run_at_once_than_allowed() {
    loom::model(|| {
        let word = Arc::new(LeaseWord::new(GENERATION, 5));
        let running = Arc::new(AtomicU32::new(0));
        let act = |word: &LeaseWord, running: &AtomicU32| {
            if word.reserve(GENERATION, 1).is_ok() {
                assert_eq!(running.fetch_add(1, Ordering::Relaxed), 0);
                running.fetch_sub(1, Ordering::Relaxed);
                word.settle(GENERATION, true);
            }
        };
        let others: Vec<_> = (0..2)
            .map(|_| {
                let (word, running) = (word.clone(), running.clone());
                thread::spawn(move || act(&word, &running))
            })
            .collect();
        act(&word, &running);
        for other in others {
            other.join().unwrap();
        }
    });
}

struct Hand {
    stopped: Arc<AtomicU32>,
    performed: u32,
}

impl Actuator for Hand {
    type Error = ();

    fn actuate(&mut self, _: &InputEvent, allowed: &dyn Fn() -> bool) -> Result<(), ()> {
        for _ in 0..2 {
            let known = self.stopped.load(Ordering::Acquire) == 1;
            let allowed = allowed();
            assert!(!(known && allowed), "allowed after the stop had returned");
            if !allowed {
                return Err(());
            }
            self.performed += 1;
        }
        Ok(())
    }
}

fn stopper(stop: StopHandle, stopped: Arc<AtomicU32>) -> thread::JoinHandle<()> {
    thread::spawn(move || {
        stop.stop();
        stopped.store(1, Ordering::Release);
    })
}

#[test]
fn a_stop_is_never_missed_by_a_permit_or_a_running_action() {
    loom::model(|| {
        let mut actor = LeaseActor::activate(lease(), at(0)).unwrap();
        let mut hand = Hand {
            stopped: Arc::new(AtomicU32::new(0)),
            performed: 0,
        };
        let stopping = stopper(actor.stop_handle(), hand.stopped.clone());
        let known = hand.stopped.load(Ordering::Acquire) == 1;
        let permit = actor.permit(press(), &grounding(), at(1));
        assert!(!(known && permit.is_ok()));
        let budget = lease().budget.actions;
        let spent = match permit {
            Ok((permit, _)) => {
                let done = dispatch(permit, &live(2), &mut hand);
                match done {
                    Ok(_) => assert_eq!(hand.performed, 2),
                    Err(DispatchRefusal::Aborted) => assert_eq!(hand.performed, 0),
                    Err(error) => assert_eq!(error, DispatchRefusal::Actuator(())),
                }
                hand.performed > 0
            }
            Err(refusal) => {
                assert_eq!(refusal, PermitRefusal::Revoked);
                false
            }
        };
        stopping.join().unwrap();
        let late = actor.permit(press(), &grounding(), at(3)).unwrap_err();
        assert_eq!(late, PermitRefusal::Revoked);
        let end = actor.snapshot(at(3));
        assert!(!end.active);
        assert!(!spent || end.actions_left < budget);
    });
}

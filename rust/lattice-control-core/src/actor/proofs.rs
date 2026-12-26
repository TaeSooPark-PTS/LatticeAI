//! What holds for one permit, whatever state it was given for and whatever state it finds.

use lattice_harness_api::computer::InputEvent;

use super::*;
use crate::action::{EffectEvidence, EffectSet, Mechanism};
use crate::permit::{dispatch, Actuator, DispatchRefusal, LiveState};
use crate::sink::HostClass;
use crate::sync::atomic::AtomicU8;
use crate::target::{ProcessIdentity, SurfacePin};

static DIGEST: AtomicU8 = AtomicU8::new(0);

/// Stands in for the hash, which is taken as given: some value that depends on the action alone.
fn digest_of(_: &PreparedAction) -> Result<[u8; 32], serde_json::Error> {
    Ok([DIGEST.load(Ordering::Relaxed); 32])
}

fn action(event: bool) -> PreparedAction {
    PreparedAction {
        surface: SurfacePin::Native {
            process: ProcessIdentity {
                pid: 1,
                started: 1,
                signature: String::new(),
            },
            window: 1,
            element: [0; 32],
        },
        mechanism: Mechanism::Activate,
        event: event.then(|| InputEvent::AxAction {
            element_id: String::new(),
            action: String::new(),
        }),
        effects: EffectSet::EMPTY,
        evidence: EffectEvidence::AppPack { id: String::new() },
        flow: None,
        host: HostClass::Ordinary,
        protected_surface: false,
    }
}

/// Is asked once, may be stopped in the middle and may fail.
struct AnyHand {
    stop: StopHandle,
    asked: u32,
}

impl Actuator for AnyHand {
    type Error = ();

    fn actuate(&mut self, _: &InputEvent, still_allowed: &dyn Fn() -> bool) -> Result<(), ()> {
        self.asked += 1;
        assert!(still_allowed());
        if kani::any() {
            self.stop.stop();
            assert!(!still_allowed());
        }
        if kani::any() {
            Ok(())
        } else {
            Err(())
        }
    }
}

#[kani::proof]
#[kani::unwind(33)]
#[kani::stub(PreparedAction::digest, digest_of)]
fn a_permit_acts_once_on_the_state_it_was_given_for_or_not_at_all() {
    DIGEST.store(kani::any(), Ordering::Relaxed);
    let stop = StopHandle::new(kani::any(), kani::any());
    let before = stop.word().load();
    kani::assume(before.remaining > 0);
    assert!(stop.word().reserve(before.generation, MAX_INFLIGHT).is_ok());
    let has_event: bool = kani::any();
    let permit = ActuationPermit {
        action: action(has_event),
        action_digest: [kani::any(); 32],
        surface_generation: kani::any(),
        policy_epoch: kani::any(),
        abort_epoch: stop.abort_epoch(),
        deadline: BootMs::new([kani::any(); 16], kani::any()),
        reservation: BudgetReservation::new(stop.clone(), before.generation),
    };
    let live = LiveState {
        now: BootMs::new([kani::any(); 16], kani::any()),
        surface_generation: kani::any(),
        policy_epoch: kani::any(),
    };
    let stopped: bool = kani::any();
    if stopped {
        stop.stop();
    }
    let honored = live.now.boot_id[0] == permit.deadline.boot_id[0]
        && live.now.ms < permit.deadline.ms
        && live.surface_generation == permit.surface_generation
        && live.policy_epoch == permit.policy_epoch
        && permit.action_digest[0] == DIGEST.load(Ordering::Relaxed)
        && has_event
        && !stopped;
    let mut hand = AnyHand {
        stop: stop.clone(),
        asked: 0,
    };
    let answer = dispatch(permit, &live, &mut hand);
    assert_eq!(hand.asked, u32::from(honored));
    let reached = matches!(answer, Ok(_) | Err(DispatchRefusal::Actuator(())));
    assert_eq!(reached, honored);
    let after = stop.word().load();
    assert_eq!(after.inflight, 0);
    let given_back = !honored && !stopped;
    assert_eq!(after.remaining, before.remaining - u32::from(!given_back));
    kani::cover!(answer.is_ok());
    kani::cover!(matches!(answer, Err(DispatchRefusal::Aborted)));
}

use lattice_control_core::held::{Gesture, HeldInputLedger};
use lattice_control_core::port::Holds;
use lattice_harness_api::computer::LogicalPoint;
use lattice_harness_api::HarnessError;
use std::cell::RefCell;

const AT: LogicalPoint = LogicalPoint { x: 1.0, y: 2.0 };

#[test]
fn a_press_is_written_down_before_it_is_posted_and_cleared_after_release() {
    let ledger = HeldInputLedger::default();
    ledger.open_session([1; 16], 1, 1);
    let now = || 10;
    let holds = Holds::new(&ledger, 0, &now);
    let seen = RefCell::new(Vec::new());
    let press = holds
        .press(Gesture::Press, 0, AT, || {
            seen.borrow_mut()
                .push((ledger.held().len(), ledger.held()[0].posted));
            Ok(())
        })
        .expect("press");
    assert_eq!(*seen.borrow(), [(1, false)]);
    assert!(ledger.held()[0].posted);
    press.release(|| seen.borrow_mut().push((0, true)));
    assert_eq!(seen.borrow().len(), 2);
    assert!(ledger.held().is_empty());
}

#[test]
fn a_failed_post_leaves_nothing_held_and_an_abort_refuses_the_next_press() {
    let ledger = HeldInputLedger::default();
    ledger.open_session([1; 16], 1, 1);
    let now = || 10;
    let holds = Holds::new(&ledger, 0, &now);
    assert!(holds
        .press(Gesture::Key, 3, AT, || Err(HarnessError::invalid(
            "no event"
        )))
        .is_err());
    assert!(ledger.held().is_empty());
    ledger.raise_abort();
    assert!(holds.aborted());
    assert!(holds.press(Gesture::Key, 3, AT, || Ok(())).is_err());
}

#[test]
fn the_worker_does_not_release_what_the_guard_already_claimed() {
    let ledger = HeldInputLedger::default();
    ledger.open_session([1; 16], 1, 1);
    let now = || 10;
    let holds = Holds::new(&ledger, 0, &now);
    let press = holds.press(Gesture::Drag, 0, AT, || Ok(())).expect("press");
    ledger.claim_release(0).expect("guard claims");
    press.release(|| panic!("released twice"));
    assert_eq!(ledger.held().len(), 1);
}

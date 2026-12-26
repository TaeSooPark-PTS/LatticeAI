use lattice_control_core::held::{
    recover, Gesture, GuardPlatform, HeldInput, HeldInputLedger, HoldError, Outcome, HANG_MS,
};

const BOOT: [u8; 16] = [3; 16];

#[derive(Default)]
struct Desk {
    calls: Vec<String>,
    down: bool,
    physical: bool,
    cancels: bool,
    unkillable: bool,
}

impl GuardPlatform for Desk {
    fn end_worker(&mut self, pid: u32, start: u64) -> bool {
        self.calls.push(format!("end {pid} {start}"));
        !self.unkillable
    }
    fn is_down(&mut self, _: &HeldInput) -> bool {
        self.down
    }
    fn is_physically_down(&mut self, _: &HeldInput) -> bool {
        self.physical
    }
    fn press_escape(&mut self) -> bool {
        self.calls.push("escape".into());
        true
    }
    fn drag_cancelled(&mut self, _: &HeldInput) -> bool {
        self.calls.push("confirm".into());
        self.cancels
    }
    fn release(&mut self, input: &HeldInput) -> bool {
        self.calls
            .push(format!("release {} {} {}", input.code, input.x, input.y));
        true
    }
}

fn ledger() -> HeldInputLedger {
    let ledger = HeldInputLedger::default();
    ledger.open_session(BOOT, 42, 1_000);
    ledger
}

fn hold(ledger: &HeldInputLedger, gesture: Gesture) -> usize {
    ledger
        .intend(gesture, 1, (5.0, 6.0), 1, 10, ledger.abort_epoch())
        .unwrap()
}

#[test]
fn an_interrupted_drag_is_cancelled_before_the_button_is_let_go() {
    let ledger = ledger();
    let slot = hold(&ledger, Gesture::Drag);
    ledger.posted(slot).unwrap();
    ledger.beat(slot, (8.0, 9.0), 20);
    assert!(!ledger.needs_recovery(true, 21));
    assert!(ledger.needs_recovery(false, 21));
    let mut desk = Desk {
        down: true,
        cancels: true,
        ..Desk::default()
    };
    assert_eq!(
        recover(&ledger, &mut desk).unwrap(),
        [(slot, Outcome::Released)]
    );
    assert_eq!(
        desk.calls,
        ["end 42 1000", "escape", "confirm", "release 1 8 9"]
    );
    assert!(ledger.needs_review());
    assert!(ledger.held().is_empty());
}

#[test]
fn a_crash_before_the_press_releases_nothing() {
    let ledger = ledger();
    let slot = hold(&ledger, Gesture::Drag);
    let mut desk = Desk::default();
    assert_eq!(
        recover(&ledger, &mut desk).unwrap(),
        [(slot, Outcome::NeverPressed)]
    );
    assert_eq!(desk.calls, ["end 42 1000"]);
    assert!(ledger.needs_review());
}

#[test]
fn a_button_the_person_holds_is_left_to_them() {
    let ledger = ledger();
    let slot = hold(&ledger, Gesture::Press);
    ledger.posted(slot).unwrap();
    let mut desk = Desk {
        down: true,
        physical: true,
        ..Desk::default()
    };
    assert_eq!(
        recover(&ledger, &mut desk).unwrap(),
        [(slot, Outcome::LeftToPerson)]
    );
    assert_eq!(desk.calls, ["end 42 1000"]);
}

#[test]
fn a_drag_that_may_have_dropped_is_reported_as_unproven() {
    let ledger = ledger();
    let slot = hold(&ledger, Gesture::Drag);
    ledger.posted(slot).unwrap();
    let mut desk = Desk {
        down: true,
        ..Desk::default()
    };
    assert_eq!(
        recover(&ledger, &mut desk).unwrap(),
        [(slot, Outcome::ReleasedUnproven)]
    );
}

#[test]
fn nothing_is_released_while_the_worker_may_still_press() {
    let ledger = ledger();
    let slot = hold(&ledger, Gesture::Press);
    ledger.posted(slot).unwrap();
    let mut desk = Desk {
        down: true,
        unkillable: true,
        ..Desk::default()
    };
    let epoch = ledger.abort_epoch();
    assert_eq!(recover(&ledger, &mut desk), Err(HoldError::WrongState));
    assert_eq!(desk.calls, ["end 42 1000"]);
    assert_eq!(ledger.held().len(), 1);
    assert_eq!(
        ledger.intend(Gesture::Press, 1, (0.0, 0.0), 1, 1, epoch),
        Err(HoldError::Aborted)
    );
}

#[test]
fn silence_while_holding_counts_as_a_hang_and_only_one_side_releases() {
    let ledger = ledger();
    let slot = hold(&ledger, Gesture::Press);
    ledger.posted(slot).unwrap();
    assert!(!ledger.needs_recovery(true, 10 + HANG_MS - 1));
    assert!(ledger.needs_recovery(true, 10 + HANG_MS));
    ledger.claim_release(slot).unwrap();
    assert_eq!(ledger.claim_release(slot), Err(HoldError::WrongState));
    ledger.free(slot);
    assert!(!ledger.needs_recovery(false, u64::MAX));
}

#[test]
fn a_record_of_another_boot_is_not_trusted_and_slots_run_out() {
    let ledger = ledger();
    assert!(ledger.belongs_to(BOOT));
    assert!(!ledger.belongs_to([4; 16]));
    assert!(!HeldInputLedger::default().belongs_to([0; 16]));
    for _ in 0..8 {
        hold(&ledger, Gesture::Key);
    }
    assert_eq!(
        ledger.intend(Gesture::Key, 1, (0.0, 0.0), 1, 1, 0),
        Err(HoldError::Full)
    );
    ledger.open_session([4; 16], 43, 1);
    assert!(ledger.held().is_empty());
}

#[test]
fn pressing_needs_a_guard_that_answered_recently() {
    let ledger = ledger();
    assert!(!ledger.guard_alive(0));
    ledger.beat_guard(100);
    assert!(ledger.guard_alive(100 + HANG_MS - 1));
    assert!(!ledger.guard_alive(100 + HANG_MS));
}

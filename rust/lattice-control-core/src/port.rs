//! What the control session needs from a desktop, without naming a platform.

use std::any::Any;
use std::sync::Arc;

use lattice_harness_api::computer::{DisplayInfo, InputEvent, LogicalPoint};
use lattice_harness_api::{HarnessError, HarnessResult};
use serde::{Deserialize, Serialize};

use crate::consent::ConsentRequest;
use crate::held::{Gesture, HeldInputLedger, HoldError};
use crate::layout::{DisplaySnapshot, LayoutSignal};
use crate::lease::ActionLease;
use crate::physical::InputOrigin;
use crate::sink::HostClass;
use crate::target::{ProcessIdentity, WindowAtPoint};

/// The window that would receive the next key.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FrontWindow {
    pub app: String,
    pub process: ProcessIdentity,
    pub window: u64,
}

/// What a text field reports about itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TextSinkFacts {
    pub value_settable: bool,
    pub readback_matches: bool,
    pub submits_while_typing: bool,
}

/// What a program and one of its controls are called by their makers.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ControlName {
    pub version: String,
    /// The identifier the program gave the control. Its label is not one.
    pub id: Option<String>,
}

/// One question for the person at the machine.
#[derive(Debug, Clone, PartialEq)]
pub enum Question {
    /// Whether the assistant may act inside this envelope at all.
    Lease(Box<ActionLease>),
    /// Whether this one consequential action may happen.
    Action(Box<ConsentRequest>),
}

/// The answer to a [`Question`] and who gave it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PanelAnswer {
    pub approved: bool,
    pub input: InputOrigin,
}

/// Where the assistant is about to act, for the pointer drawn on screen.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum PointerCue {
    Show(LogicalPoint),
    Hide,
}

/// Receives the marker of each input event the system reports.
pub type InputWatch = Arc<dyn Fn(i64) + Send + Sync>;

/// One desktop. Every call may block, so it never runs on an async thread.
pub trait DesktopPort: Send + Sync + 'static {
    /// Marker carried by every event this process posts.
    fn marker(&self) -> i64;
    fn front(&self) -> HarnessResult<FrontWindow>;
    /// Every display as it is now.
    fn displays(&self) -> HarnessResult<Vec<DisplaySnapshot>>;
    /// Ends the arrangement with `signal` at every change of the displays, until
    /// the returned value is dropped. The displays are also read again before
    /// every event, which is all that a platform without announcements has.
    fn watch_layout(&self, _signal: LayoutSignal) -> HarnessResult<Box<dyn Any + Send + Sync>> {
        Ok(Box::new(()))
    }
    /// Names a control for the reviewed tables. A control without a name is in
    /// none of them.
    fn control_name(
        &self,
        _process: &ProcessIdentity,
        _element_id: &str,
    ) -> HarnessResult<ControlName> {
        Ok(ControlName::default())
    }
    fn windows_at(&self, points: &[LogicalPoint]) -> HarnessResult<Vec<WindowAtPoint>>;
    fn host_class(&self, process: &ProcessIdentity) -> HostClass;
    fn text_sink(&self, element_id: &str) -> HarnessResult<TextSinkFacts>;
    /// Performs `event`, recording in `holds` whatever it presses.
    fn actuate(
        &self,
        event: &InputEvent,
        display: &DisplayInfo,
        holds: &Holds<'_>,
        still_allowed: &dyn Fn() -> bool,
    ) -> HarnessResult<()>;
    fn ask(&self, question: &Question) -> HarnessResult<PanelAnswer>;
    fn cue(&self, cue: PointerCue);
    /// Reports input events until the returned value is dropped.
    fn watch_input(&self, watch: InputWatch) -> HarnessResult<Box<dyn Any + Send + Sync>>;
}

/// Records presses in the shared ledger around the moment they are posted.
pub struct Holds<'a> {
    ledger: &'a HeldInputLedger,
    lease_generation: u64,
    abort_epoch: u64,
    now_ms: &'a dyn Fn() -> u64,
}

impl<'a> Holds<'a> {
    pub fn new(
        ledger: &'a HeldInputLedger,
        lease_generation: u64,
        now_ms: &'a dyn Fn() -> u64,
    ) -> Self {
        Self {
            ledger,
            lease_generation,
            abort_epoch: ledger.abort_epoch(),
            now_ms,
        }
    }

    /// Whether the guard took over since this record was opened.
    pub fn aborted(&self) -> bool {
        self.ledger.abort_epoch() != self.abort_epoch
    }

    /// Posts a press with `post`, written down before it happens.
    pub fn press(
        &self,
        gesture: Gesture,
        code: u32,
        at: LogicalPoint,
        post: impl FnOnce() -> HarnessResult<()>,
    ) -> HarnessResult<HeldPress<'_>> {
        let slot = self
            .ledger
            .intend(
                gesture,
                code,
                (at.x, at.y),
                self.lease_generation,
                (self.now_ms)(),
                self.abort_epoch,
            )
            .map_err(refused)?;
        if let Err(error) = post() {
            self.ledger.free(slot);
            return Err(error);
        }
        self.ledger.posted(slot).map_err(refused)?;
        Ok(HeldPress { holds: self, slot })
    }
}

fn refused(error: HoldError) -> HarnessError {
    HarnessError::denied(
        "input",
        format!("the input guard refused a press: {error:?}"),
    )
}

/// One press that is still down.
#[must_use = "a press stays down until it is released"]
pub struct HeldPress<'a> {
    holds: &'a Holds<'a>,
    slot: usize,
}

impl HeldPress<'_> {
    /// Keeps the guard from stepping in and moves the recorded position.
    pub fn beat(&self, at: LogicalPoint) {
        self.holds
            .ledger
            .beat(self.slot, (at.x, at.y), (self.holds.now_ms)());
    }

    /// Lets go with `post`, unless the guard already claimed the release.
    pub fn release(self, post: impl FnOnce()) {
        if self.holds.ledger.claim_release(self.slot).is_ok() {
            post();
            self.holds.ledger.free(self.slot);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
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
}

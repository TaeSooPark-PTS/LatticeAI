//! What stops when somebody begins to speak, and when it may go on.

use std::time::{Duration, Instant};

use lattice_agent::seam::interruptions::Interruptions;
use lattice_control_core::activity::Activity;
use lattice_control_core::AtomicKillSwitch;

/// How long the words are waited for before a sound counts as no command.
const PATIENCE: Duration = Duration::from_secs(6);

/// Stops the agents of one person and every action on the screen.
///
/// Work that was stopped never goes on by itself. Letting go only allows new work.
#[derive(Debug)]
pub struct Brake {
    interruptions: Interruptions,
    switch: AtomicKillSwitch,
    user: String,
    hold: Option<u64>,
    /// The generation of the speech process that a release has to name.
    epoch: Option<u64>,
    until: Option<Instant>,
}

impl Brake {
    pub fn new(interruptions: Interruptions, switch: AtomicKillSwitch, user: &str) -> Self {
        Self {
            interruptions,
            switch,
            user: user.into(),
            hold: None,
            epoch: None,
            until: None,
        }
    }

    /// Shows what the switch of this brake stops.
    pub fn activity(&self) -> &Activity {
        self.switch.activity()
    }

    /// Whether a person stopped everything, and not only somebody who speaks.
    pub fn is_pulled_by_hand(&self) -> bool {
        self.switch.is_stopped()
    }

    fn pull(&mut self) {
        self.interruptions.interrupt(&self.user);
        if let Some(hold) = self.switch.hold("speech") {
            self.hold = Some(hold);
        }
    }

    /// Somebody began to speak.
    pub fn speech(&mut self, abort_epoch: u64) {
        self.pull();
        self.epoch = Some(abort_epoch);
        self.until = None;
    }

    /// The speech ended. Its words may still follow.
    pub fn quiet(&mut self) {
        if self.epoch.is_some() {
            self.until = Some(Instant::now() + PATIENCE);
        }
    }

    /// They said to stop. Nothing on the screen moves until they let go.
    pub fn stop(&mut self) {
        self.pull();
        self.until = None;
    }

    /// Lets new work begin, and returns the generation to release when there is one.
    pub fn release(&mut self) -> Option<u64> {
        if let Some(hold) = self.hold.take() {
            self.switch.release(hold);
        }
        self.until = None;
        self.epoch.take()
    }

    /// When a sound without words lets go.
    pub fn deadline(&self) -> Option<Instant> {
        self.until
    }

    /// Whether this brake holds the screen because it was told to stop.
    pub fn is_stopped(&self) -> bool {
        self.hold.is_some() && self.until.is_none()
    }
}

#[cfg(test)]
mod tests {
    use lattice_harness_api::computer::KillSwitch;

    use super::*;

    #[test]
    fn speech_stops_the_work_and_only_its_own_hold_is_taken_back() {
        let (interruptions, switch) = (Interruptions::default(), AtomicKillSwitch::new());
        let mut brake = Brake::new(interruptions.clone(), switch.clone(), "kim");
        let (mine, other) = (
            interruptions.ticket(Some("kim")),
            interruptions.ticket(Some("lee")),
        );
        brake.speech(3);
        assert!(mine.is_over() && !other.is_over() && switch.engaged());
        assert!(brake.deadline().is_none());
        brake.quiet();
        assert!(brake.deadline().is_some());
        assert_eq!(brake.release(), Some(3));
        assert!(!switch.engaged() && brake.release().is_none());

        brake.speech(4);
        switch.engage("hotkey");
        brake.release();
        assert!(switch.engaged());
        switch.reset();

        brake.speech(5);
        brake.stop();
        brake.quiet();
        assert!(switch.engaged());
        brake.release();
        assert!(!switch.engaged());
    }
}

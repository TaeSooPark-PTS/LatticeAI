//! Proves that the emergency stop is real: it opens its own contact and it takes the machine down.
//!
//! The owner presses and releases the stop a number of times that is told only when the test begins.
//! A contact that is bridged, a relay that switches by itself and a stop that leaves the machine
//! running all fail.

/// How long the machine may still answer after the stop was pressed.
pub const RUN_DOWN_MS: u64 = 5_000;
/// Time without another change that ends the test.
pub const QUIET_MS: u64 = 2_000;
/// Looks in a row without the answer of a running machine that count as down.
const DOWN: u32 = 3;

/// One look at both devices.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Look {
    pub at_ms: u64,
    /// None when the relay did not answer.
    pub released: Option<bool>,
    /// The machine gave the answer of a running machine.
    pub running: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Failure {
    /// The relay stopped answering.
    NoRelay,
    /// The machine still runs although the stop is pressed.
    StillRunning,
    /// The stop was pressed more often than asked.
    TooOften,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    /// Waits for the machine to run and the stop to be released.
    Ready,
    Press,
    Release,
    Wait,
    Proven,
    Failed(Failure),
}

/// The test. Feed it looks until it is proven or has failed.
#[derive(Debug)]
pub struct Proof {
    wanted: u32,
    pressed: u32,
    step: Step,
    since_ms: u64,
    down: u32,
    unanswered: u32,
}

impl Proof {
    pub fn new(wanted: u32) -> Self {
        Self {
            wanted,
            pressed: 0,
            step: Step::Ready,
            since_ms: 0,
            down: 0,
            unanswered: 0,
        }
    }

    /// Times that the stop took the machine down.
    pub fn pressed(&self) -> u32 {
        self.pressed
    }

    fn go(&mut self, step: Step, at_ms: u64) -> Step {
        self.step = step;
        self.since_ms = at_ms;
        self.down = 0;
        step
    }

    pub fn look(&mut self, look: Look) -> Step {
        if matches!(self.step, Step::Proven | Step::Failed(_)) {
            return self.step;
        }
        let Some(released) = look.released else {
            self.unanswered += 1;
            return if self.unanswered >= DOWN {
                self.go(Step::Failed(Failure::NoRelay), look.at_ms)
            } else {
                self.step
            };
        };
        self.unanswered = 0;
        let time = look.at_ms.saturating_sub(self.since_ms);
        match self.step {
            Step::Ready if released && look.running => self.go(Step::Press, look.at_ms),
            Step::Press if !released => self.go(Step::Release, look.at_ms),
            Step::Release if released && self.down < DOWN => {
                // WHY: a release before the machine was down shows nothing, so the press starts over.
                self.go(Step::Ready, look.at_ms)
            }
            Step::Release if released => {
                self.pressed += 1;
                let next = if self.pressed == self.wanted {
                    Step::Wait
                } else {
                    Step::Ready
                };
                self.go(next, look.at_ms)
            }
            Step::Release => {
                self.down = if look.running { 0 } else { self.down + 1 };
                if look.running && time > RUN_DOWN_MS {
                    self.go(Step::Failed(Failure::StillRunning), look.at_ms)
                } else {
                    self.step
                }
            }
            Step::Wait if !released => self.go(Step::Failed(Failure::TooOften), look.at_ms),
            Step::Wait if time >= QUIET_MS => self.go(Step::Proven, look.at_ms),
            step => step,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Runs a script of (released, running) looks, 200 ms apart, each repeated `times`.
    fn run(wanted: u32, script: &[(Option<bool>, bool, u32)]) -> Step {
        let mut proof = Proof::new(wanted);
        let mut at_ms = 0;
        let mut step = Step::Ready;
        for (released, running, times) in script {
            for _ in 0..*times {
                at_ms += 200;
                step = proof.look(Look {
                    at_ms,
                    released: *released,
                    running: *running,
                });
            }
        }
        step
    }

    const ON: (Option<bool>, bool, u32) = (Some(true), true, 5);
    const OFF: (Option<bool>, bool, u32) = (Some(false), false, 5);
    const QUIET: (Option<bool>, bool, u32) = (Some(true), true, 12);

    #[test]
    fn the_asked_number_of_presses_proves_it() {
        assert_eq!(run(2, &[ON, OFF, ON, OFF, QUIET]), Step::Proven);
        assert_eq!(run(3, &[ON, OFF, ON, OFF, QUIET]), Step::Press);
    }

    #[test]
    fn a_bridged_contact_proves_nothing() {
        assert_eq!(run(2, &[(Some(true), true, 500)]), Step::Press);
    }

    #[test]
    fn a_relay_that_switches_by_itself_fails() {
        let looks = [ON, OFF, ON, OFF, ON, OFF, ON];
        assert_eq!(run(2, &looks), Step::Failed(Failure::TooOften));
    }

    #[test]
    fn a_stop_that_leaves_the_machine_running_fails() {
        let looks = [ON, (Some(false), true, 40)];
        assert_eq!(run(2, &looks), Step::Failed(Failure::StillRunning));
        let brief = [
            ON,
            (Some(false), true, 5),
            ON,
            (Some(false), true, 5),
            QUIET,
        ];
        assert_eq!(run(2, &brief), Step::Press);
    }

    #[test]
    fn a_dead_relay_or_machine_fails() {
        assert_eq!(
            run(2, &[ON, (None, true, 3)]),
            Step::Failed(Failure::NoRelay)
        );
        assert_eq!(run(2, &[(Some(true), false, 500)]), Step::Ready);
    }
}

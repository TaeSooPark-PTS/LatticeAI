//! Deciding whether an action had its intended result.

use serde::{Deserialize, Serialize};

/// Longest burst of target-region frames after an action.
pub const BURST_MS: u64 = 300;
/// Interval of the burst, one frame at 60 Hz.
pub const BURST_FRAME_MS: u64 = 16;

/// The result of one action.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Verdict {
    /// The expected state was read back.
    Verified,
    /// Something changed, but not provably the expected state.
    Ambiguous,
    /// Nothing changed, or the opposite of the expectation was read.
    Failed,
}

/// One observation after the action, in the order it arrived.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Observation {
    /// An accessibility event, with the expectation read again because of it.
    Accessibility { expectation_met: bool },
    /// A frame of the target region against the one before the action.
    Region { changed: bool },
    /// The platform reported that the target no longer exists.
    TargetGone,
}

/// Collects observations until a verdict is certain or the time is up.
#[derive(Debug, Clone)]
pub struct PostVerifier {
    started_ms: u64,
    limit_ms: u64,
    expects_disappearance: bool,
    changed: bool,
    contradicted: bool,
}

impl PostVerifier {
    pub fn new(started_ms: u64, expects_disappearance: bool) -> Self {
        Self {
            started_ms,
            limit_ms: BURST_MS,
            expects_disappearance,
            changed: false,
            contradicted: false,
        }
    }

    /// Records one observation. `Some` ends the wait.
    pub fn observe(&mut self, observation: Observation) -> Option<Verdict> {
        match observation {
            Observation::Accessibility {
                expectation_met: true,
            } => Some(Verdict::Verified),
            Observation::Accessibility {
                expectation_met: false,
            } => {
                self.contradicted = true;
                None
            }
            Observation::Region { changed } => {
                self.changed |= changed;
                None
            }
            Observation::TargetGone if self.expects_disappearance => Some(Verdict::Verified),
            Observation::TargetGone => Some(Verdict::Ambiguous),
        }
    }

    /// Whether another frame may still be taken at `now_ms`.
    pub fn is_open(&self, now_ms: u64) -> bool {
        now_ms.saturating_sub(self.started_ms) < self.limit_ms
    }

    /// The verdict when nothing conclusive arrived in time.
    pub fn close(&self) -> Verdict {
        if self.changed {
            Verdict::Ambiguous
        } else {
            Verdict::Failed
        }
    }

    /// Whether the last accessibility read contradicted the expectation.
    pub fn was_contradicted(&self) -> bool {
        self.contradicted
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pixel_change_alone_is_never_a_success() {
        let mut verifier = PostVerifier::new(0, false);
        assert_eq!(
            verifier.observe(Observation::Region { changed: true }),
            None
        );
        assert_eq!(verifier.close(), Verdict::Ambiguous);
        assert_eq!(
            verifier.observe(Observation::Accessibility {
                expectation_met: true
            }),
            Some(Verdict::Verified)
        );
    }

    #[test]
    fn silence_is_a_failure_and_the_window_closes() {
        let mut verifier = PostVerifier::new(100, false);
        verifier.observe(Observation::Accessibility {
            expectation_met: false,
        });
        verifier.observe(Observation::Region { changed: false });
        assert!(verifier.was_contradicted());
        assert_eq!(verifier.close(), Verdict::Failed);
        assert!(verifier.is_open(399));
        assert!(!verifier.is_open(400));
    }

    #[test]
    fn a_vanished_target_proves_only_an_expected_disappearance() {
        assert_eq!(
            PostVerifier::new(0, true).observe(Observation::TargetGone),
            Some(Verdict::Verified)
        );
        assert_eq!(
            PostVerifier::new(0, false).observe(Observation::TargetGone),
            Some(Verdict::Ambiguous)
        );
    }
}

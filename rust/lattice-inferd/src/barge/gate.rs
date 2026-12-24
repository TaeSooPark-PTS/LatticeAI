use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

const HELD: u64 = 1;
const STEP: u64 = 2;

/// Whether actions may go on: `state = (epoch << 1) | held`.
///
/// An action remembers the epoch it was planned in and asks [`ActionGate::admits`] before each
/// step. Freezing moves the epoch, so a plan made before never resumes, even after the hold ends.
#[derive(Debug, Clone, Default)]
pub struct ActionGate(Arc<AtomicU64>);

impl ActionGate {
    pub fn new() -> Self {
        Self::default()
    }

    /// The epoch that a new plan belongs to.
    pub fn epoch(&self) -> u64 {
        self.0.load(Ordering::SeqCst) >> 1
    }

    pub fn held(&self) -> bool {
        self.0.load(Ordering::SeqCst) & HELD == HELD
    }

    /// True while nothing has been frozen since `epoch`.
    pub fn admits(&self, epoch: u64) -> bool {
        self.0.load(Ordering::SeqCst) == epoch << 1
    }

    /// Stops every action at once, holds new ones back, and returns the new epoch.
    pub fn freeze(&self) -> u64 {
        let mut state = self.0.load(Ordering::SeqCst);
        loop {
            let next = state.wrapping_add(STEP) | HELD;
            match self
                .0
                .compare_exchange_weak(state, next, Ordering::SeqCst, Ordering::SeqCst)
            {
                Ok(_) => return next >> 1,
                Err(actual) => state = actual,
            }
        }
    }

    /// Lets new plans start again. Nothing happens when somebody froze the gate after `epoch`.
    pub fn release(&self, epoch: u64) -> bool {
        self.0
            .compare_exchange(
                epoch << 1 | HELD,
                epoch << 1,
                Ordering::SeqCst,
                Ordering::SeqCst,
            )
            .is_ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_plan_made_before_a_freeze_never_resumes() {
        let gate = ActionGate::new();
        let plan = gate.epoch();
        assert!(gate.admits(plan));
        let frozen = gate.freeze();
        assert!(gate.held() && !gate.admits(plan) && !gate.admits(frozen));
        assert!(gate.release(frozen));
        assert!(!gate.admits(plan));
        assert!(gate.admits(gate.epoch()));
    }

    #[test]
    fn an_earlier_holder_cannot_release_a_later_freeze() {
        let gate = ActionGate::new();
        let first = gate.freeze();
        let second = gate.freeze();
        assert!(!gate.release(first));
        assert!(gate.held());
        assert!(gate.release(second));
    }
}

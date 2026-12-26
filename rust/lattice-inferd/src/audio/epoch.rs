use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;

/// The generation of sound that may still be heard.
///
/// Every queued frame carries the generation it was made for. Advancing it silences all of
/// them at once, whatever the length of the queue, without touching the queue itself.
#[derive(Debug, Clone, Default)]
pub struct AudioEpoch(Arc<State>);

#[derive(Debug, Default)]
struct State {
    generation: AtomicU64,
    paused: AtomicBool,
}

impl AudioEpoch {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn current(&self) -> u64 {
        self.0.generation.load(Ordering::SeqCst)
    }

    /// Voids everything queued so far and returns the new generation.
    pub fn advance(&self) -> u64 {
        self.0
            .generation
            .fetch_add(1, Ordering::SeqCst)
            .wrapping_add(1)
    }

    /// Holds the sound where it is, or lets it go on from there. Nothing is voided.
    pub fn pause(&self, paused: bool) {
        self.0.paused.store(paused, Ordering::SeqCst);
    }

    pub fn paused(&self) -> bool {
        self.0.paused.load(Ordering::SeqCst)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_holder_sees_the_new_generation() {
        let epoch = AudioEpoch::new();
        let other = epoch.clone();
        assert_eq!(epoch.advance(), 1);
        assert_eq!(other.current(), 1);
    }
}

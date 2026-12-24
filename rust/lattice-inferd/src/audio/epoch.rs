use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

/// The generation of sound that may still be heard.
///
/// Every queued frame carries the generation it was made for. Advancing it silences all of
/// them at once, whatever the length of the queue, without touching the queue itself.
#[derive(Debug, Clone, Default)]
pub struct AudioEpoch(Arc<AtomicU64>);

impl AudioEpoch {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn current(&self) -> u64 {
        self.0.load(Ordering::SeqCst)
    }

    /// Voids everything queued so far and returns the new generation.
    pub fn advance(&self) -> u64 {
        self.0.fetch_add(1, Ordering::SeqCst).wrapping_add(1)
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

//! Which way a monitor is captured.
//!
//! Taking over what changed is the cheap way and always tried first. A monitor
//! it cannot read is captured picture by picture, and after a while the cheap
//! way gets another chance, because its reasons pass: a high dynamic range is
//! switched off, a remote session ends, protected content is closed.

use std::collections::HashMap;
use std::time::{Duration, Instant};

/// How long a monitor is captured the other way before the first is tried again.
pub const ANOTHER_CHANCE: Duration = Duration::from_secs(60);

/// What is known about each monitor.
#[derive(Debug, Default)]
pub struct Routes {
    unfit: HashMap<u32, (Instant, &'static str)>,
}

impl Routes {
    /// Why the cheap way is not tried for `display` at `now`, if it is not.
    pub fn unfit(&self, display: u32, now: Instant) -> Option<&'static str> {
        self.unfit
            .get(&display)
            .filter(|(since, _)| now.saturating_duration_since(*since) < ANOTHER_CHANCE)
            .map(|(_, why)| *why)
    }

    /// Remembers that the cheap way cannot read `display`.
    pub fn turn_away(&mut self, display: u32, why: &'static str, now: Instant) {
        self.unfit.insert(display, (now, why));
    }

    /// Forgets the reason once the cheap way works, or neither does.
    pub fn forget(&mut self, display: u32) {
        self.unfit.remove(&display);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_monitor_is_turned_away_for_a_while_and_the_others_are_not() {
        let mut routes = Routes::default();
        let start = Instant::now();
        assert_eq!(routes.unfit(1, start), None);
        routes.turn_away(1, "turned", start);
        assert_eq!(routes.unfit(1, start), Some("turned"));
        assert_eq!(routes.unfit(2, start), None);
        assert_eq!(
            routes.unfit(1, start + ANOTHER_CHANCE - Duration::from_millis(1)),
            Some("turned")
        );
        assert_eq!(routes.unfit(1, start + ANOTHER_CHANCE), None);
    }

    #[test]
    fn a_forgotten_reason_gives_the_first_way_back_at_once() {
        let mut routes = Routes::default();
        let start = Instant::now();
        routes.turn_away(3, "remote", start);
        routes.forget(3);
        assert_eq!(routes.unfit(3, start), None);
    }
}

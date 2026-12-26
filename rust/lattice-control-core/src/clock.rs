//! Boot-relative time that keeps counting through sleep.

use serde::{Deserialize, Serialize};

/// Milliseconds since boot together with the boot they belong to.
///
/// Two values from different boots are never comparable, so a deadline written
/// before a restart cannot become valid again after it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct BootMs {
    pub boot_id: [u8; 16],
    pub ms: u64,
}

impl BootMs {
    pub fn new(boot_id: [u8; 16], ms: u64) -> Self {
        Self { boot_id, ms }
    }

    /// The instant `delta_ms` later in the same boot.
    pub fn plus(self, delta_ms: u64) -> Self {
        Self {
            boot_id: self.boot_id,
            ms: self.ms.saturating_add(delta_ms),
        }
    }

    /// Whether this instant is strictly before `deadline` in the same boot.
    pub fn is_before(self, deadline: Self) -> bool {
        self.boot_id == deadline.boot_id && self.ms < deadline.ms
    }

    /// Milliseconds since `earlier`, or `None` across a restart or backwards.
    pub fn since(self, earlier: Self) -> Option<u64> {
        if self.boot_id != earlier.boot_id {
            return None;
        }
        self.ms.checked_sub(earlier.ms)
    }

    /// The earlier of two instants of the same boot, `self` otherwise.
    pub fn min_same_boot(self, other: Self) -> Self {
        if self.boot_id == other.boot_id && other.ms < self.ms {
            other
        } else {
            self
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn instants_of_another_boot_are_never_before_a_deadline() {
        let now = BootMs::new([1; 16], 10);
        assert!(now.is_before(now.plus(1)));
        assert!(!now.is_before(now));
        assert!(!now.is_before(BootMs::new([2; 16], u64::MAX)));
        assert_eq!(now.plus(5).since(now), Some(5));
        assert_eq!(now.since(now.plus(5)), None);
        assert_eq!(now.since(BootMs::new([2; 16], 0)), None);
    }

    #[test]
    fn the_minimum_ignores_another_boot() {
        let deadline = BootMs::new([1; 16], 100);
        assert_eq!(deadline.min_same_boot(BootMs::new([1; 16], 40)).ms, 40);
        assert_eq!(deadline.min_same_boot(BootMs::new([2; 16], 40)), deadline);
    }
}

#[cfg(kani)]
#[path = "clock/proofs.rs"]
mod proofs;

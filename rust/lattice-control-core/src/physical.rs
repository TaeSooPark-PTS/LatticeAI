//! Giving way to the person at the keyboard.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use crate::actor::StopHandle;
use crate::clock::BootMs;

/// Who produced an input event the system reported.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InputOrigin {
    /// Posted by this control process and carrying its per-boot marker.
    Own,
    /// Anything else, injected by another program or made by a person.
    Foreign,
}

/// Classifies an event by the marker the control process puts on its own.
pub fn origin_of(marker: i64, own_marker: i64) -> InputOrigin {
    if own_marker != 0 && marker == own_marker {
        InputOrigin::Own
    } else {
        InputOrigin::Foreign
    }
}

/// Stops the lease on the first foreign event and remembers when it happened.
#[derive(Debug)]
pub struct PhysicalYield {
    stop: StopHandle,
    own_marker: i64,
    last_foreign_ms: AtomicU64,
    asking: AtomicBool,
}

impl PhysicalYield {
    pub fn new(stop: StopHandle, own_marker: i64) -> Self {
        Self {
            stop,
            own_marker,
            last_foreign_ms: AtomicU64::new(u64::MAX),
            asking: AtomicBool::new(false),
        }
    }

    /// Runs `ask` without taking the person's answer as an interruption.
    pub fn while_asking<T>(&self, ask: impl FnOnce() -> T) -> T {
        self.asking.store(true, Ordering::Release);
        let answer = ask();
        self.asking.store(false, Ordering::Release);
        answer
    }

    /// Handles one reported event. Returns whether it stopped the lease.
    ///
    /// This only touches atomics, so it is safe inside an event tap callback.
    pub fn observe(&self, marker: i64, now: BootMs) -> bool {
        if self.asking.load(Ordering::Acquire)
            || origin_of(marker, self.own_marker) == InputOrigin::Own
        {
            return false;
        }
        let earlier = self.last_foreign_ms.swap(now.ms, Ordering::AcqRel);
        if earlier == u64::MAX {
            self.stop.stop();
            return true;
        }
        false
    }

    /// Whether a person used the input devices within `quiet_ms`.
    pub fn is_active(&self, now: BootMs, quiet_ms: u64) -> bool {
        let last = self.last_foreign_ms.load(Ordering::Acquire);
        last != u64::MAX && now.ms.saturating_sub(last) < quiet_ms
    }
}

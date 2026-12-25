//! The shared-memory operations that the publication gate rests on.
//!
//! The model checker compiles the same gate against its own versions of these.

use std::time::{Duration, Instant};

pub(crate) use std::sync::{atomic, Arc, Mutex, MutexGuard};

/// Waits a little at a time until a limit has passed.
pub(crate) struct Patience {
    since: Instant,
    limit: Duration,
}

impl Patience {
    pub(crate) fn new(limit: Duration) -> Self {
        Self {
            since: Instant::now(),
            limit,
        }
    }

    /// Lets other threads run and answers whether there is any time left.
    pub(crate) fn wait(&mut self) -> bool {
        if self.since.elapsed() >= self.limit {
            return false;
        }
        std::thread::yield_now();
        true
    }
}

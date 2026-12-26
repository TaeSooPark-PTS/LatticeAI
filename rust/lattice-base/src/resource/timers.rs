//! One shared clock for everything that repeats.

use std::sync::{Mutex, OnceLock};
use std::thread::Thread;
use std::time::Duration;

use tokio::sync::watch;

use crate::resource::class::WorkClass;
use crate::resource::tasks;
use crate::runtime::lock;

const PERIOD: Duration = Duration::from_secs(30);
const SLACK: Duration = Duration::from_secs(10);

/// Wakes the process once per period for all waiting loops together.
///
/// The thread sleeps for good while nothing waits, and the system may add the slack to join the
/// wake-up with others.
#[derive(Debug)]
pub struct TimerGrid {
    ticks: watch::Sender<u64>,
    thread: Mutex<Option<Thread>>,
    period: Duration,
    slack: Duration,
}

impl TimerGrid {
    pub fn new(period: Duration, slack: Duration) -> Self {
        Self {
            ticks: watch::Sender::new(0),
            thread: Mutex::new(None),
            period,
            slack,
        }
    }

    pub fn process() -> &'static TimerGrid {
        static PROCESS: OnceLock<TimerGrid> = OnceLock::new();
        PROCESS.get_or_init(|| Self::new(PERIOD, SLACK))
    }

    /// Wake-ups so far.
    pub fn ticks(&self) -> u64 {
        *self.ticks.borrow()
    }

    /// Waits for about `interval`: up to one period less, because ticks are shared, or later by
    /// the slack. An interval below one period gets a timer of its own.
    pub async fn wait(&'static self, interval: Duration) {
        if interval < self.period {
            tokio::time::sleep(interval).await;
            return;
        }
        let mut ticks = self.ticks.subscribe();
        if !self.wake_thread() {
            tokio::time::sleep(interval).await;
            return;
        }
        let periods = interval.as_nanos().div_ceil(self.period.as_nanos().max(1));
        let target = ticks
            .borrow_and_update()
            .saturating_add(u64::try_from(periods).unwrap_or(u64::MAX));
        while *ticks.borrow_and_update() < target {
            if ticks.changed().await.is_err() {
                return;
            }
        }
    }

    fn wake_thread(&'static self) -> bool {
        let mut thread = lock(&self.thread);
        if let Some(running) = thread.as_ref() {
            running.unpark();
            return true;
        }
        let started = tasks::spawn_thread("grid", WorkClass::Maintenance, move || self.run());
        *thread = started.ok().map(|handle| handle.thread().clone());
        thread.is_some()
    }

    fn run(&self) {
        loop {
            if self.ticks.receiver_count() == 0 {
                std::thread::park();
                continue;
            }
            lattice_sys::sleep_with_slack(self.period, self.slack);
            self.ticks
                .send_modify(|ticks| *ticks = ticks.saturating_add(1));
        }
    }
}

/// Waits on the shared clock. See [`TimerGrid::wait`].
pub async fn grid_wait(interval: Duration) {
    TimerGrid::process().wait(interval).await;
}

#[cfg(test)]
mod tests {
    use super::*;

    fn grid(period_ms: u64) -> &'static TimerGrid {
        Box::leak(Box::new(TimerGrid::new(
            Duration::from_millis(period_ms),
            Duration::ZERO,
        )))
    }

    #[tokio::test]
    async fn loops_share_the_wake_ups_of_one_thread() {
        let grid = grid(40);
        let wait = |periods: u64| grid.wait(Duration::from_millis(40 * periods));
        tokio::join!(wait(1), wait(1), wait(1), wait(2), wait(2));
        assert!(
            (2..=3).contains(&grid.ticks()),
            "five loops used {} wake-ups",
            grid.ticks()
        );
    }

    #[tokio::test]
    async fn the_thread_stops_while_nothing_waits() {
        let grid = grid(10);
        grid.wait(Duration::from_millis(10)).await;
        // WHY: macOS lets a background thread oversleep, so its last wake-up can come late.
        tokio::time::sleep(Duration::from_millis(500)).await;
        let idle = grid.ticks();
        assert!(idle <= 2, "{idle} wake-ups after one wait");
        tokio::time::sleep(Duration::from_millis(500)).await;
        assert_eq!(grid.ticks(), idle);
        grid.wait(Duration::from_millis(10)).await;
        assert!(grid.ticks() > idle);
    }

    #[tokio::test]
    async fn a_short_interval_does_not_start_the_thread() {
        let grid = grid(60_000);
        grid.wait(Duration::from_millis(5)).await;
        assert!(lock(&grid.thread).is_none());
    }
}

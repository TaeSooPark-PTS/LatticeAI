//! Counts the requests a worker is answering, so that it can be put to rest between them.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use lattice_base::resource::EcoScheduler;
use lattice_base::runtime::lock;
use tokio::sync::Notify;

use super::Supervisor;

#[derive(Debug)]
struct Use {
    active: usize,
    last: Instant,
}

/// Requests in progress and the time the last one ended.
#[derive(Debug, Clone)]
pub(super) struct Usage {
    state: Arc<Mutex<Use>>,
    released: Arc<Notify>,
}

impl Default for Usage {
    fn default() -> Self {
        Self {
            state: Arc::new(Mutex::new(Use {
                active: 0,
                last: Instant::now(),
            })),
            released: Arc::new(Notify::new()),
        }
    }
}

/// Keeps the worker up until the answer has been read to its end.
#[derive(Debug)]
pub(super) struct InUse {
    usage: Usage,
    work: bool,
}

impl Drop for InUse {
    fn drop(&mut self) {
        {
            let mut state = lock(&self.usage.state);
            state.active = state.active.saturating_sub(1);
            if self.work {
                state.last = Instant::now();
            }
        }
        self.usage.released.notify_one();
    }
}

impl Usage {
    /// Marks one request; a status question (`work` false) does not put off the next rest.
    pub fn begin(&self, work: bool) -> InUse {
        lock(&self.state).active += 1;
        InUse {
            usage: self.clone(),
            work,
        }
    }

    /// How long nothing has been asked, or nothing while a request is in progress.
    pub fn quiet_for(&self) -> Option<Duration> {
        let state = lock(&self.state);
        (state.active == 0).then(|| state.last.elapsed())
    }
}

/// Ends the worker process once it has been quiet for as long as the power state allows. Sleeps
/// on the end of a request, not on a clock, so a worker at rest costs no wake-ups.
pub(super) async fn rest_when_idle(supervisor: Supervisor) {
    let eco = EcoScheduler::process();
    let mut power = eco.subscribe();
    let usage = supervisor.usage.clone();
    loop {
        usage.released.notified().await;
        while let Some(quiet) = usage.quiet_for() {
            let allowed = supervisor
                .shared
                .config
                .worker_idle
                .unwrap_or_else(|| eco.profile().worker_idle);
            if quiet >= allowed {
                supervisor.rest_worker().await;
                break;
            }
            tokio::select! {
                () = tokio::time::sleep(allowed - quiet) => {}
                _ = power.changed() => {}
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_request_keeps_the_worker_and_a_status_question_does_not_extend_its_time() {
        let usage = Usage::default();
        assert!(usage.quiet_for().is_some());
        let first = usage.begin(true);
        let second = usage.begin(false);
        assert_eq!(usage.quiet_for(), None);
        drop(first);
        assert_eq!(usage.quiet_for(), None);
        tokio::time::sleep(Duration::from_millis(20)).await;
        drop(second);
        assert!(usage.quiet_for() >= Some(Duration::from_millis(20)));
        usage.released.notified().await;
    }
}

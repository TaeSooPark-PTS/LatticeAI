//! One thread that owns what must not be shared, such as a connection and its
//! state.

use std::sync::mpsc::{sync_channel, RecvTimeoutError, SyncSender, TrySendError};
use std::thread;
use std::time::Duration;

use lattice_harness_api::{HarnessError, HarnessResult};

const QUEUED: usize = 16;

type Job<S> = Box<dyn FnOnce(&mut S) + Send>;

/// Runs jobs one after another on a thread of its own.
pub(crate) struct Worker<S> {
    name: &'static str,
    jobs: SyncSender<Job<S>>,
}

impl<S: 'static> Worker<S> {
    /// Starts the thread and waits until `init` has built its state there.
    pub(crate) fn start(
        name: &'static str,
        init: impl FnOnce() -> HarnessResult<S> + Send + 'static,
    ) -> HarnessResult<Self> {
        let (jobs, queue) = sync_channel::<Job<S>>(QUEUED);
        let (ready, started) = sync_channel(1);
        thread::Builder::new()
            .name(name.into())
            .spawn(move || {
                let mut state = match init() {
                    Ok(state) => state,
                    Err(error) => {
                        let _ = ready.send(Err(error));
                        return;
                    }
                };
                let _ = ready.send(Ok(()));
                while let Ok(job) = queue.recv() {
                    job(&mut state);
                }
            })
            .map_err(|error| HarnessError::internal(format!("spawn {name}: {error}")))?;
        started
            .recv()
            .map_err(|_| HarnessError::internal(format!("{name} ended while starting")))??;
        Ok(Self { name, jobs })
    }

    /// Runs `job` on the thread and waits at most `limit` for its result.
    pub(crate) fn run<T: Send + 'static>(
        &self,
        limit: Duration,
        job: impl FnOnce(&mut S) -> HarnessResult<T> + Send + 'static,
    ) -> HarnessResult<T> {
        let (answer, result) = sync_channel(1);
        self.jobs
            .try_send(Box::new(move |state| {
                let _ = answer.send(job(state));
            }))
            .map_err(|error| match error {
                TrySendError::Full(_) => self.busy(),
                TrySendError::Disconnected(_) => self.gone(),
            })?;
        result.recv_timeout(limit).map_err(|error| match error {
            RecvTimeoutError::Timeout => self.busy(),
            RecvTimeoutError::Disconnected => self.gone(),
        })?
    }

    fn busy(&self) -> HarnessError {
        HarnessError::backend(self.name, "did not answer in time", true)
    }

    fn gone(&self) -> HarnessError {
        HarnessError::backend(self.name, "has stopped", false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn jobs_run_in_order_and_a_slow_one_gives_up_the_wait() {
        let worker = Worker::start("test", || Ok(0u32)).expect("worker");
        for _ in 0..3 {
            worker
                .run(Duration::from_secs(5), |count| {
                    *count += 1;
                    Ok(())
                })
                .expect("job");
        }
        let slow = worker.run(Duration::from_millis(10), |_| {
            thread::sleep(Duration::from_millis(100));
            Ok(())
        });
        assert!(slow.is_err_and(|error| error.is_transient()));
        let count = worker.run(Duration::from_secs(5), |count| Ok(*count));
        assert_eq!(count.expect("count"), 3);
    }

    #[test]
    fn a_state_that_cannot_be_built_is_an_error() {
        let worker = Worker::<u32>::start("test", || Err(HarnessError::invalid("no")));
        assert!(worker.is_err());
    }
}

use std::collections::BTreeMap;
use std::future::Future;
use std::sync::{Arc, Mutex, OnceLock};

use serde::Serialize;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
pub struct TaskCounts {
    pub live: u64,
    pub started: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct TaskStat {
    pub name: &'static str,
    pub live: u64,
    pub started: u64,
}

#[derive(Debug, Default)]
pub struct TaskRegistry {
    counts: Arc<Mutex<BTreeMap<&'static str, TaskCounts>>>,
}

pub struct TaskGuard {
    name: &'static str,
    counts: Arc<Mutex<BTreeMap<&'static str, TaskCounts>>>,
}

impl Drop for TaskGuard {
    fn drop(&mut self) {
        let mut counts = self
            .counts
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(entry) = counts.get_mut(self.name) {
            entry.live = entry.live.saturating_sub(1);
        }
    }
}

impl TaskRegistry {
    pub fn process() -> &'static TaskRegistry {
        static PROCESS: OnceLock<TaskRegistry> = OnceLock::new();
        PROCESS.get_or_init(TaskRegistry::default)
    }

    pub fn enter(&self, name: &'static str) -> TaskGuard {
        let mut counts = self
            .counts
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let entry = counts.entry(name).or_default();
        entry.live = entry.live.saturating_add(1);
        entry.started = entry.started.saturating_add(1);
        TaskGuard {
            name,
            counts: Arc::clone(&self.counts),
        }
    }

    pub fn spawn<F>(&self, name: &'static str, future: F) -> tokio::task::JoinHandle<F::Output>
    where
        F: Future + Send + 'static,
        F::Output: Send + 'static,
    {
        let guard = self.enter(name);
        tokio::spawn(async move {
            let _guard = guard;
            future.await
        })
    }

    pub fn spawn_thread<F, T>(
        &self,
        name: &'static str,
        work: F,
    ) -> std::io::Result<std::thread::JoinHandle<T>>
    where
        F: FnOnce() -> T + Send + 'static,
        T: Send + 'static,
    {
        let guard = self.enter(name);
        std::thread::Builder::new()
            .name(format!("lattice-{name}"))
            .spawn(move || {
                let _guard = guard;
                work()
            })
    }

    pub fn snapshot(&self) -> Vec<TaskStat> {
        self.counts
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .iter()
            .map(|(name, counts)| TaskStat {
                name,
                live: counts.live,
                started: counts.started,
            })
            .collect()
    }

    pub fn counts(&self, name: &str) -> TaskCounts {
        self.counts
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .get(name)
            .copied()
            .unwrap_or_default()
    }
}

pub fn spawn<F>(name: &'static str, future: F) -> tokio::task::JoinHandle<F::Output>
where
    F: Future + Send + 'static,
    F::Output: Send + 'static,
{
    TaskRegistry::process().spawn(name, future)
}

pub fn spawn_thread<F, T>(
    name: &'static str,
    work: F,
) -> std::io::Result<std::thread::JoinHandle<T>>
where
    F: FnOnce() -> T + Send + 'static,
    T: Send + 'static,
{
    TaskRegistry::process().spawn_thread(name, work)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn async_tasks_count_while_live_and_release_on_finish_or_abort() {
        let registry = TaskRegistry::default();
        let (release, wait) = tokio::sync::oneshot::channel::<()>();
        let held = registry.spawn("test.held", async move {
            let _ = wait.await;
            7
        });
        assert_eq!(
            registry.counts("test.held"),
            TaskCounts {
                live: 1,
                started: 1
            }
        );
        let _ = release.send(());
        assert_eq!(held.await.unwrap(), 7);
        assert_eq!(registry.counts("test.held").live, 0);
        let stuck = registry.spawn("test.held", std::future::pending::<()>());
        assert_eq!(registry.counts("test.held").live, 1);
        stuck.abort();
        assert!(stuck.await.unwrap_err().is_cancelled());
        assert_eq!(
            registry.counts("test.held"),
            TaskCounts {
                live: 0,
                started: 2
            }
        );
    }

    #[test]
    fn threads_are_named_and_counted() {
        let registry = TaskRegistry::default();
        let handle = registry
            .spawn_thread("test.thread", || {
                std::thread::current().name().map(str::to_owned)
            })
            .unwrap();
        assert_eq!(
            handle.join().unwrap().as_deref(),
            Some("lattice-test.thread")
        );
        assert_eq!(
            registry.snapshot(),
            [TaskStat {
                name: "test.thread",
                live: 0,
                started: 1
            }]
        );
        assert_eq!(registry.counts("unknown"), TaskCounts::default());
    }

    #[tokio::test]
    async fn the_process_registry_backs_the_free_functions() {
        let before = TaskRegistry::process().counts("test.process").started;
        spawn("test.process", async {}).await.unwrap();
        spawn_thread("test.process", || ()).unwrap().join().unwrap();
        assert_eq!(
            TaskRegistry::process().counts("test.process").started,
            before + 2
        );
    }
}

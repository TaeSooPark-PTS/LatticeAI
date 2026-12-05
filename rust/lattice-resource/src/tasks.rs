use std::collections::BTreeMap;
use std::future::Future;
use std::sync::{Arc, Mutex, OnceLock};

use lattice_harness_api::exec::ExecContext;
use lattice_harness_api::HarnessResult;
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

    pub fn spawn_scoped<F>(
        &self,
        ctx: &ExecContext,
        name: &'static str,
        future: F,
    ) -> tokio::task::JoinHandle<HarnessResult<F::Output>>
    where
        F: Future + Send + 'static,
        F::Output: Send + 'static,
    {
        self.spawn(name, ctx.scoped(future))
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

pub trait ExecSpawn {
    fn spawn<F>(
        &self,
        name: &'static str,
        future: F,
    ) -> tokio::task::JoinHandle<HarnessResult<F::Output>>
    where
        F: Future + Send + 'static,
        F::Output: Send + 'static;
}

impl ExecSpawn for ExecContext {
    fn spawn<F>(
        &self,
        name: &'static str,
        future: F,
    ) -> tokio::task::JoinHandle<HarnessResult<F::Output>>
    where
        F: Future + Send + 'static,
        F::Output: Send + 'static,
    {
        TaskRegistry::process().spawn_scoped(self, name, future)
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

    fn context() -> ExecContext {
        use lattice_harness_api::exec::{
            BudgetCell, ExecContextInit, ExecIds, InMemoryTraceSink, Ports, Principal, Priority,
            WorkspaceScope,
        };
        ExecContext::new(ExecContextInit {
            ids: ExecIds {
                run_id: lattice_harness_api::ids::RunId::new("run-tasks"),
                session_id: "sess".into(),
                label: "tasks".into(),
            },
            principal: Principal::local_owner(),
            workspace: WorkspaceScope {
                workspace_id: "personal".into(),
                root: None,
            },
            priority: Priority::Background,
            deadline: None,
            budget: Arc::new(BudgetCell::unlimited()),
            trace: Arc::new(InMemoryTraceSink::new()),
            ports: Arc::new(Ports::default()),
        })
    }

    #[tokio::test]
    async fn a_scoped_task_stops_when_its_context_is_cancelled() {
        let registry = TaskRegistry::default();
        let ctx = context();
        let child = ctx
            .child("child", lattice_harness_api::exec::ChildLimits::default())
            .unwrap();
        let stuck = registry.spawn_scoped(&child, "test.scoped", std::future::pending::<()>());
        let done = registry.spawn_scoped(&child, "test.scoped", async { 3 });
        assert_eq!(done.await.unwrap().unwrap(), 3);
        tokio::task::yield_now().await;
        assert_eq!(registry.counts("test.scoped").live, 1);
        ctx.cancel();
        let stopped = tokio::time::timeout(std::time::Duration::from_secs(5), stuck)
            .await
            .expect("a cancelled parent must end the child task promptly")
            .unwrap();
        assert!(matches!(
            stopped,
            Err(lattice_harness_api::HarnessError::Cancelled { .. })
        ));
        assert_eq!(
            registry.counts("test.scoped"),
            TaskCounts {
                live: 0,
                started: 2
            }
        );
    }

    #[tokio::test]
    async fn exec_spawn_runs_under_the_process_registry() {
        let before = TaskRegistry::process().counts("test.exec_spawn").started;
        let ctx = context();
        assert_eq!(
            ExecSpawn::spawn(&ctx, "test.exec_spawn", async { 5 })
                .await
                .unwrap()
                .unwrap(),
            5
        );
        assert_eq!(
            TaskRegistry::process().counts("test.exec_spawn").started,
            before + 1
        );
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

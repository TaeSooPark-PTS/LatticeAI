use std::collections::BTreeMap;
use std::future::Future;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use lattice_harness_api::exec::ExecContext;
use lattice_harness_api::HarnessResult;
use serde::Serialize;

use crate::resource::class::WorkClass;
use crate::resource::cpu::CpuGovernor;
use crate::resource::eco::EcoScheduler;
use crate::runtime::lock;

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

/// How a task counts towards what the process is doing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Load {
    /// Somebody waits for it.
    Demand,
    /// Real work that nobody waits for.
    Quiet,
    /// A loop or thread that mostly waits.
    Service,
}

impl Load {
    fn of(class: WorkClass) -> Self {
        if class.is_demand() {
            Self::Demand
        } else {
            Self::Quiet
        }
    }
}

/// Work that somebody waits for, and when the last of it ended.
#[derive(Debug)]
struct Demand {
    live: usize,
    quiet_live: usize,
    ended: Instant,
}

impl Default for Demand {
    fn default() -> Self {
        Self {
            live: 0,
            quiet_live: 0,
            ended: Instant::now(),
        }
    }
}

#[derive(Debug, Default)]
struct Books {
    counts: Mutex<BTreeMap<&'static str, TaskCounts>>,
    demand: Mutex<Demand>,
}

#[derive(Debug, Default)]
pub struct TaskRegistry {
    books: Arc<Books>,
}

pub struct TaskGuard {
    name: &'static str,
    load: Load,
    books: Arc<Books>,
}

impl Drop for TaskGuard {
    fn drop(&mut self) {
        if let Some(entry) = lock(&self.books.counts).get_mut(self.name) {
            entry.live = entry.live.saturating_sub(1);
        }
        let mut demand = lock(&self.books.demand);
        match self.load {
            Load::Demand => {
                demand.live = demand.live.saturating_sub(1);
                demand.ended = Instant::now();
            }
            Load::Quiet => demand.quiet_live = demand.quiet_live.saturating_sub(1),
            Load::Service => {}
        }
    }
}

struct ClassQosGuard;

impl ClassQosGuard {
    fn enter(class: WorkClass) -> Self {
        let _ = CpuGovernor::apply_class_qos(class);
        Self
    }
}

impl Drop for ClassQosGuard {
    fn drop(&mut self) {
        let _ = CpuGovernor::apply_utility_qos();
    }
}

/// Runs heavy work on a blocking thread once its class may.
async fn heavy<F, T>(
    governor: Arc<CpuGovernor>,
    class: WorkClass,
    deadline: Option<Instant>,
    work: F,
) -> T
where
    F: FnOnce() -> T + Send + 'static,
    T: Send + 'static,
{
    match class {
        WorkClass::Maintenance => EcoScheduler::process().maintenance_window().await,
        WorkClass::Speculative => EcoScheduler::process().speculation_window().await,
        _ => {}
    }
    let _permit = governor.acquire_cpu_permit(class, deadline).await;
    let done = tokio::task::spawn_blocking(move || {
        let _qos = ClassQosGuard::enter(class);
        work()
    });
    match done.await {
        Ok(value) => value,
        Err(error) if error.is_panic() => std::panic::resume_unwind(error.into_panic()),
        Err(_) => std::panic::resume_unwind(Box::new("cpu-heavy worker task cancelled")),
    }
}

impl TaskRegistry {
    pub fn process() -> &'static TaskRegistry {
        static PROCESS: OnceLock<TaskRegistry> = OnceLock::new();
        PROCESS.get_or_init(TaskRegistry::default)
    }

    fn enter(&self, name: &'static str, load: Load) -> TaskGuard {
        {
            let mut counts = lock(&self.books.counts);
            let entry = counts.entry(name).or_default();
            entry.live = entry.live.saturating_add(1);
            entry.started = entry.started.saturating_add(1);
        }
        match load {
            Load::Demand => lock(&self.books.demand).live += 1,
            Load::Quiet => lock(&self.books.demand).quiet_live += 1,
            Load::Service => {}
        }
        TaskGuard {
            name,
            load,
            books: Arc::clone(&self.books),
        }
    }

    /// Notes that the person just did something, such as saving a page.
    pub fn touch(&self) {
        lock(&self.books.demand).ended = Instant::now();
    }

    /// How long nobody has waited for anything. Zero while such work runs.
    pub fn quiet_for(&self) -> Duration {
        let demand = lock(&self.books.demand);
        if demand.live > 0 {
            Duration::ZERO
        } else {
            demand.ended.elapsed()
        }
    }

    /// Whether work runs that nobody waits for.
    pub fn works_quietly(&self) -> bool {
        lock(&self.books.demand).quiet_live > 0
    }

    pub fn spawn<F>(
        &self,
        name: &'static str,
        class: WorkClass,
        future: F,
    ) -> tokio::task::JoinHandle<F::Output>
    where
        F: Future + Send + 'static,
        F::Output: Send + 'static,
    {
        let guard = self.enter(name, Load::of(class));
        tokio::spawn(class.scope(async move {
            let _guard = guard;
            future.await
        }))
    }

    /// Starts a loop that lives as long as its owner and mostly waits.
    ///
    /// Work inside it takes `class`, but the waiting loop itself does not count as somebody
    /// waiting.
    pub fn spawn_service<F>(
        &self,
        name: &'static str,
        class: WorkClass,
        future: F,
    ) -> tokio::task::JoinHandle<F::Output>
    where
        F: Future + Send + 'static,
        F::Output: Send + 'static,
    {
        let guard = self.enter(name, Load::Service);
        tokio::spawn(class.scope(async move {
            let _guard = guard;
            future.await
        }))
    }

    pub fn spawn_scoped<F>(
        &self,
        ctx: &ExecContext,
        name: &'static str,
        class: WorkClass,
        future: F,
    ) -> tokio::task::JoinHandle<HarnessResult<F::Output>>
    where
        F: Future + Send + 'static,
        F::Output: Send + 'static,
    {
        self.spawn(name, class, ctx.scoped(future))
    }

    pub fn spawn_cpu<F, T>(
        &self,
        governor: Arc<CpuGovernor>,
        name: &'static str,
        class: WorkClass,
        work: F,
    ) -> tokio::task::JoinHandle<T>
    where
        F: FnOnce() -> T + Send + 'static,
        T: Send + 'static,
    {
        self.spawn(name, class, heavy(governor, class, None, work))
    }

    pub fn spawn_cpu_scoped<F, T>(
        &self,
        governor: Arc<CpuGovernor>,
        ctx: &ExecContext,
        name: &'static str,
        class: WorkClass,
        work: F,
    ) -> tokio::task::JoinHandle<HarnessResult<T>>
    where
        F: FnOnce() -> T + Send + 'static,
        T: Send + 'static,
    {
        let deadline = ctx.deadline();
        self.spawn(
            name,
            class,
            ctx.scoped(heavy(governor, class, deadline, work)),
        )
    }

    pub fn spawn_thread<F, T>(
        &self,
        name: &'static str,
        class: WorkClass,
        work: F,
    ) -> std::io::Result<std::thread::JoinHandle<T>>
    where
        F: FnOnce() -> T + Send + 'static,
        T: Send + 'static,
    {
        let guard = self.enter(name, Load::Service);
        std::thread::Builder::new()
            .name(format!("lattice-{name}"))
            .spawn(move || {
                let _guard = guard;
                let _ = CpuGovernor::apply_class_qos(class);
                work()
            })
    }

    pub fn snapshot(&self) -> Vec<TaskStat> {
        lock(&self.books.counts)
            .iter()
            .map(|(name, counts)| TaskStat {
                name,
                live: counts.live,
                started: counts.started,
            })
            .collect()
    }

    pub fn counts(&self, name: &str) -> TaskCounts {
        lock(&self.books.counts)
            .get(name)
            .copied()
            .unwrap_or_default()
    }
}

pub trait ExecSpawn {
    fn spawn<F>(
        &self,
        name: &'static str,
        class: WorkClass,
        future: F,
    ) -> tokio::task::JoinHandle<HarnessResult<F::Output>>
    where
        F: Future + Send + 'static,
        F::Output: Send + 'static;

    fn spawn_cpu<F, T>(
        &self,
        name: &'static str,
        class: WorkClass,
        work: F,
    ) -> tokio::task::JoinHandle<HarnessResult<T>>
    where
        F: FnOnce() -> T + Send + 'static,
        T: Send + 'static;
}

impl ExecSpawn for ExecContext {
    fn spawn<F>(
        &self,
        name: &'static str,
        class: WorkClass,
        future: F,
    ) -> tokio::task::JoinHandle<HarnessResult<F::Output>>
    where
        F: Future + Send + 'static,
        F::Output: Send + 'static,
    {
        TaskRegistry::process().spawn_scoped(self, name, class, future)
    }

    fn spawn_cpu<F, T>(
        &self,
        name: &'static str,
        class: WorkClass,
        work: F,
    ) -> tokio::task::JoinHandle<HarnessResult<T>>
    where
        F: FnOnce() -> T + Send + 'static,
        T: Send + 'static,
    {
        TaskRegistry::process().spawn_cpu_scoped(
            Arc::clone(CpuGovernor::process()),
            self,
            name,
            class,
            work,
        )
    }
}

pub fn spawn<F>(
    name: &'static str,
    class: WorkClass,
    future: F,
) -> tokio::task::JoinHandle<F::Output>
where
    F: Future + Send + 'static,
    F::Output: Send + 'static,
{
    TaskRegistry::process().spawn(name, class, future)
}

/// See [`TaskRegistry::spawn_service`].
pub fn spawn_service<F>(
    name: &'static str,
    class: WorkClass,
    future: F,
) -> tokio::task::JoinHandle<F::Output>
where
    F: Future + Send + 'static,
    F::Output: Send + 'static,
{
    TaskRegistry::process().spawn_service(name, class, future)
}

pub fn spawn_cpu<F, T>(name: &'static str, class: WorkClass, work: F) -> tokio::task::JoinHandle<T>
where
    F: FnOnce() -> T + Send + 'static,
    T: Send + 'static,
{
    TaskRegistry::process().spawn_cpu(Arc::clone(CpuGovernor::process()), name, class, work)
}

pub fn spawn_thread<F, T>(
    name: &'static str,
    class: WorkClass,
    work: F,
) -> std::io::Result<std::thread::JoinHandle<T>>
where
    F: FnOnce() -> T + Send + 'static,
    T: Send + 'static,
{
    TaskRegistry::process().spawn_thread(name, class, work)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn async_tasks_count_while_live_and_release_on_finish_or_abort() {
        let registry = TaskRegistry::default();
        let (release, wait) = tokio::sync::oneshot::channel::<()>();
        let held = registry.spawn("test.held", WorkClass::Foreground, async move {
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
        let stuck = registry.spawn(
            "test.held",
            WorkClass::Foreground,
            std::future::pending::<()>(),
        );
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
            .spawn_thread("test.thread", WorkClass::Foreground, || {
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
        let stuck = registry.spawn_scoped(
            &child,
            "test.scoped",
            WorkClass::Foreground,
            std::future::pending::<()>(),
        );
        let done = registry.spawn_scoped(&child, "test.scoped", WorkClass::Foreground, async { 3 });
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
            ExecSpawn::spawn(&ctx, "test.exec_spawn", WorkClass::Foreground, async { 5 })
                .await
                .unwrap()
                .unwrap(),
            5
        );
        assert_eq!(
            ExecSpawn::spawn_cpu(&ctx, "test.exec_spawn", WorkClass::Foreground, || 9)
                .await
                .unwrap()
                .unwrap(),
            9
        );
        assert_eq!(
            TaskRegistry::process().counts("test.exec_spawn").started,
            before + 2
        );
    }

    #[tokio::test]
    async fn scoped_cpu_task_cancels_while_queued_behind_interactive_decode() {
        let registry = TaskRegistry::default();
        let governor = Arc::new(CpuGovernor::from_topology(lattice_sys::CpuTopology {
            performance_cores: 4,
            efficiency_cores: 4,
            logical: 8,
        }));
        let _decode = governor.begin_interactive_decode();
        let _held = governor
            .acquire_cpu_permit(WorkClass::Foreground, None)
            .await;
        let ctx = context();
        let ran = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let ran_flag = Arc::clone(&ran);
        let queued = registry.spawn_cpu_scoped(
            Arc::clone(&governor),
            &ctx,
            "test.cpu",
            WorkClass::Foreground,
            move || {
                ran_flag.store(true, std::sync::atomic::Ordering::Release);
                42
            },
        );
        tokio::task::yield_now().await;
        ctx.cancel();
        let result = tokio::time::timeout(std::time::Duration::from_secs(2), queued)
            .await
            .expect("cancelled queued cpu task must exit promptly")
            .unwrap();
        assert!(matches!(
            result,
            Err(lattice_harness_api::HarnessError::Cancelled { .. })
        ));
        assert!(!ran.load(std::sync::atomic::Ordering::Acquire));
        assert_eq!(registry.counts("test.cpu").live, 0);
    }

    #[tokio::test]
    async fn the_process_registry_backs_the_free_functions() {
        let before = TaskRegistry::process().counts("test.process").started;
        spawn("test.process", WorkClass::Foreground, async {})
            .await
            .unwrap();
        assert_eq!(
            spawn_cpu("test.process", WorkClass::Foreground, || 11)
                .await
                .unwrap(),
            11
        );
        spawn_thread("test.process", WorkClass::Foreground, || ())
            .unwrap()
            .join()
            .unwrap();
        assert_eq!(
            TaskRegistry::process().counts("test.process").started,
            before + 3
        );
    }

    #[tokio::test]
    async fn quiet_time_starts_when_the_last_awaited_work_ends() {
        let registry = TaskRegistry::default();
        let service = registry.spawn_service(
            "test.service",
            WorkClass::Background,
            std::future::pending::<()>(),
        );
        let ingest = registry.spawn(
            "test.ingest",
            WorkClass::Background,
            std::future::pending::<()>(),
        );
        std::thread::sleep(Duration::from_millis(5));
        assert!(registry.quiet_for() >= Duration::from_millis(5));
        let answer = registry.spawn(
            "test.answer",
            WorkClass::Interactive,
            std::future::pending::<()>(),
        );
        assert_eq!(registry.quiet_for(), Duration::ZERO);
        std::thread::sleep(Duration::from_millis(20));
        answer.abort();
        assert!(answer.await.is_err());
        assert!(registry.quiet_for() < Duration::from_millis(20));
        std::thread::sleep(Duration::from_millis(20));
        registry.touch();
        assert!(registry.quiet_for() < Duration::from_millis(20));
        service.abort();
        ingest.abort();
    }
}

use std::collections::{HashMap, VecDeque};
use std::future::Future;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use lattice_egress::Client;
use serde::Serialize;

use crate::jobs::config::SchedulerConfig;
use crate::jobs::drain::drain_plan;
use crate::jobs::index_api;
use crate::jobs::queue::{read_counts, QueueCounts};
use crate::jobs::schedule::Backoff;
use crate::jobs::tick::{self, pick_resumable, DrainOutcome, ResumeOutcome, TickReport};

const MAX_DRAIN_WAVES: u32 = 32;
use lattice_egress::text_models::TextModels;
use lattice_graph_store::graph_write::GraphWriter;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JobsError(String);

impl std::fmt::Display for JobsError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for JobsError {}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SchedulerSnapshot {
    pub enabled: bool,
    pub interval: u64,
    pub autoresume: bool,
    pub worker_origin: String,
    pub last_tick: Option<TickReport>,
    pub next_due_in: Option<u64>,
    pub backing_off: bool,
    pub recent_ticks: Vec<TickReport>,
    pub queue_counts: QueueCounts,
}

struct Inner {
    backoff: Backoff,
    history: VecDeque<TickReport>,
    last_tick_at: Option<Instant>,
    resume_progress: HashMap<String, u64>,
}

pub struct Scheduler {
    config: SchedulerConfig,
    client: Client,
    inner: Mutex<Inner>,
    running: AtomicBool,
    graph: Option<GraphWriter>,
    text_models: TextModels,
    ledger: Option<Arc<lattice_base::resource::MemoryLedger>>,
}

impl Scheduler {
    pub fn new(config: SchedulerConfig) -> Result<Self, JobsError> {
        let client = lattice_egress::http_client::HttpClientSpec::new(
            lattice_egress::http_client::HttpPurpose::LocalWorker,
        )
        .bypass_proxy()
        .connect_timeout(Duration::from_secs(5))
        .build()
        .map_err(|err| JobsError(err.to_string()))?;
        Ok(Self::with_client(config, client))
    }

    pub fn with_client(config: SchedulerConfig, client: Client) -> Self {
        let backoff = Backoff::new(config.interval, config.max_backoff);
        Self {
            client: client.for_origin(&config.worker_origin),
            config,
            inner: Mutex::new(Inner {
                backoff,
                history: VecDeque::new(),
                last_tick_at: None,
                resume_progress: HashMap::new(),
            }),
            running: AtomicBool::new(false),
            graph: None,
            text_models: TextModels::none(),
            ledger: None,
        }
    }

    pub fn with_graph(mut self, graph: GraphWriter) -> Self {
        self.graph = Some(graph);
        self
    }

    pub fn with_text_models(mut self, models: TextModels) -> Self {
        self.text_models = models;
        self
    }

    pub fn with_ledger(mut self, ledger: Arc<lattice_base::resource::MemoryLedger>) -> Self {
        self.ledger = Some(ledger);
        self
    }

    pub fn config(&self) -> &SchedulerConfig {
        &self.config
    }

    pub fn is_running(&self) -> bool {
        self.running.load(Ordering::SeqCst)
    }

    pub fn next_delay(&self) -> Duration {
        self.lock().backoff.delay()
    }

    pub async fn tick(&self) -> TickReport {
        let started = Instant::now();
        let mut report = TickReport::started();
        if self
            .ledger
            .as_ref()
            .is_some_and(|ledger| ledger.background_paused())
        {
            report.ok = true;
            report.drain = Some(DrainOutcome {
                detail: Some("paused under memory pressure".into()),
                ..DrainOutcome::default()
            });
            report.duration_ms = started.elapsed().as_millis() as u64;
            self.record(report.clone());
            return report;
        }
        match self.drain().await {
            Ok(outcome) => {
                report.ok = true;
                if outcome.did_work() {
                    log(&format!(
                        "drained {} node(s): {} indexed, {} retried, {} failed",
                        outcome.claimed, outcome.indexed, outcome.retried, outcome.failed
                    ));
                }
                report.drain = Some(outcome);
            }
            Err(err) => {
                report.error = Some(err);
            }
        }
        if self.config.autoresume {
            match self.autoresume().await {
                Ok(resumed) => report.resumed = resumed,
                Err(err) => report.resume_error = Some(err),
            }
        }
        report.duration_ms = started.elapsed().as_millis() as u64;
        self.record(report.clone());
        report
    }

    async fn drain(&self) -> Result<DrainOutcome, String> {
        let db = self.config.db_path.clone();
        let counts = tokio::task::spawn_blocking({
            let db = db.clone();
            move || read_counts(&db)
        })
        .await
        .unwrap_or_else(|error| QueueCounts::unavailable(format!("queue read failed: {error}")));
        let pending = counts.available.then_some(counts.pending);
        let plan = drain_plan(pending, self.config.drain_limit);
        if let Some(graph) = self.graph.clone() {
            return self.drain_native(graph, db, plan).await;
        }
        self.drain_http(plan).await
    }

    async fn drain_native(
        &self,
        graph: GraphWriter,
        db: std::path::PathBuf,
        plan: crate::jobs::drain::DrainPlan,
    ) -> Result<DrainOutcome, String> {
        let started = Instant::now();
        let budget = self.config.request_timeout;
        let limit = plan.limit.max(1) as usize;
        let models = if index_api::should_use_model_embed(false, &db) {
            self.text_models.clone()
        } else {
            TextModels::none()
        };
        let mut total = DrainOutcome::default();
        for _ in 0..MAX_DRAIN_WAVES {
            let graph = graph.clone();
            let db = db.clone();
            let models = models.clone();
            let outcome = match index_api::engine::drain_once(graph, db, limit, models).await {
                Ok(outcome) => outcome,
                Err(error) => {
                    if total.did_work() {
                        log(&format!(
                            "mid-wave drain error after processing {} node(s): {error}",
                            total.claimed
                        ));
                        total.detail = Some(format!("partial drain halted: {error}"));
                        return Ok(total);
                    }
                    return Err(error);
                }
            };
            let claimed = outcome.claimed;
            total.absorb(outcome);
            if claimed == 0 || claimed < plan.limit as u64 {
                break;
            }
            if started.elapsed() >= budget {
                break;
            }
        }
        Ok(total)
    }

    async fn drain_http(
        &self,
        plan: crate::jobs::drain::DrainPlan,
    ) -> Result<DrainOutcome, String> {
        if plan.inflight <= 1 {
            return tick::drain_with_limit(&self.client, &self.config, plan.limit).await;
        }
        let mut set = tokio::task::JoinSet::new();
        for _ in 0..plan.inflight {
            let client = self.client.clone();
            let config = self.config.clone();
            let limit = plan.limit;
            set.spawn(async move { tick::drain_with_limit(&client, &config, limit).await });
        }
        let mut total = DrainOutcome::default();
        let mut first_err: Option<String> = None;
        while let Some(joined) = set.join_next().await {
            match joined {
                Ok(Ok(outcome)) => total.absorb(outcome),
                Ok(Err(error)) => {
                    if first_err.is_none() {
                        first_err = Some(error);
                    }
                }
                Err(error) => {
                    if first_err.is_none() {
                        first_err = Some(error.to_string());
                    }
                }
            }
        }
        if total.did_work() || first_err.is_none() {
            Ok(total)
        } else {
            Err(first_err.unwrap_or_else(|| "drain failed".into()))
        }
    }

    pub async fn snapshot(&self) -> SchedulerSnapshot {
        let db = self.config.db_path.clone();
        let counts = tokio::task::spawn_blocking(move || read_counts(&db))
            .await
            .unwrap_or_else(|err| QueueCounts::unavailable(format!("queue read failed: {err}")));
        self.status(counts)
    }

    pub fn status(&self, queue_counts: QueueCounts) -> SchedulerSnapshot {
        let inner = self.lock();
        let next_due_in = inner.last_tick_at.map(|at| {
            let remaining = inner.backoff.delay().saturating_sub(at.elapsed());
            (remaining.as_millis() as u64).div_ceil(1_000)
        });
        SchedulerSnapshot {
            enabled: self.running.load(Ordering::SeqCst),
            interval: self.config.interval.as_secs(),
            autoresume: self.config.autoresume,
            worker_origin: self.config.worker_origin.clone(),
            last_tick: inner.history.front().cloned(),
            next_due_in,
            backing_off: inner.backoff.is_backing_off(),
            recent_ticks: inner.history.iter().cloned().collect(),
            queue_counts,
        }
    }

    pub fn spawn<F>(self: Arc<Self>, shutdown: F) -> tokio::task::JoinHandle<()>
    where
        F: Future<Output = ()> + Send + 'static,
    {
        lattice_base::resource::tasks::spawn_service(
            "jobs.scheduler",
            lattice_base::resource::WorkClass::Background,
            async move {
                self.running.store(true, Ordering::SeqCst);
                tokio::pin!(shutdown);
                loop {
                    self.tick().await;
                    let delay = self.next_delay();
                    tokio::select! {
                        _ = &mut shutdown => break,
                        () = lattice_base::resource::grid_wait(delay) => {}
                    }
                }
                self.running.store(false, Ordering::SeqCst);
            },
        )
    }

    async fn autoresume(&self) -> Result<Vec<ResumeOutcome>, String> {
        let jobs = tick::list_jobs(&self.client, &self.config).await?;
        let progress = self.lock().resume_progress.clone();
        let Some(job) = pick_resumable(&jobs, &progress) else {
            return Ok(Vec::new());
        };
        let status = tick::resume(&self.client, &self.config, &job.job_id).await?;
        self.lock()
            .resume_progress
            .insert(job.job_id.clone(), job.processed);
        log(&format!(
            "resume {} ({} of {} done): {status}",
            job.job_id, job.processed, job.total
        ));
        Ok(vec![ResumeOutcome {
            job_id: job.job_id.clone(),
            status,
        }])
    }

    fn record(&self, report: TickReport) {
        let mut inner = self.lock();
        if report.ok {
            inner.backoff.succeeded();
        } else {
            inner.backoff.failed();
            let delay = inner.backoff.delay().as_secs();
            let reason = report.error.clone().unwrap_or_else(|| "unknown".into());
            log(&format!("tick failed ({reason}); next attempt in {delay}s"));
        }
        if let Some(err) = report.resume_error.as_deref() {
            log(&format!("autoresume skipped: {err}"));
        }
        inner.last_tick_at = Some(Instant::now());
        inner.history.push_front(report);
        let cap = self.config.history.max(1);
        while inner.history.len() > cap {
            inner.history.pop_back();
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|err| err.into_inner())
    }
}

impl std::fmt::Debug for Scheduler {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Scheduler")
            .field("worker_origin", &self.config.worker_origin)
            .field("interval", &self.config.interval)
            .field("autoresume", &self.config.autoresume)
            .field("running", &self.is_running())
            .finish()
    }
}

fn log(message: &str) {
    tracing::info!("{message}");
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::jobs::tick::DrainOutcome;

    fn scheduler() -> Scheduler {
        Scheduler::new(
            SchedulerConfig::new("http://127.0.0.1:1")
                .with_interval(Duration::from_secs(60))
                .with_history(3),
        )
        .expect("scheduler")
    }

    fn report(ok: bool) -> TickReport {
        let mut report = TickReport::started();
        report.ok = ok;
        report.drain = ok.then(DrainOutcome::default);
        report.error = (!ok).then(|| "worker down".to_string());
        report
    }

    #[test]
    fn a_fresh_scheduler_has_ticked_nothing_and_is_not_running() {
        let scheduler = scheduler();
        let snapshot = scheduler.status(QueueCounts::unavailable("no store"));

        assert!(!snapshot.enabled);
        assert_eq!(snapshot.interval, 60);
        assert!(!snapshot.autoresume);
        assert_eq!(snapshot.last_tick, None);
        assert_eq!(snapshot.next_due_in, None);
        assert!(!snapshot.backing_off);
        assert!(snapshot.recent_ticks.is_empty());
        assert!(!snapshot.queue_counts.available);
        assert!(format!("{scheduler:?}").contains("127.0.0.1:1"));
    }

    #[test]
    fn the_history_keeps_the_newest_ticks_and_drops_the_rest() {
        let scheduler = scheduler();
        for _ in 0..5 {
            scheduler.record(report(true));
        }
        let mut last = report(true);
        last.duration_ms = 42;
        scheduler.record(last);

        let snapshot = scheduler.status(QueueCounts::unavailable("no store"));

        assert_eq!(snapshot.recent_ticks.len(), 3, "history is capped");
        assert_eq!(snapshot.last_tick.expect("a tick").duration_ms, 42);
        assert_eq!(snapshot.recent_ticks[0].duration_ms, 42, "newest first");
    }

    #[test]
    fn failures_stretch_the_schedule_and_a_success_restores_it() {
        let scheduler = scheduler();

        scheduler.record(report(false));
        assert_eq!(scheduler.next_delay(), Duration::from_secs(120));
        scheduler.record(report(false));
        assert_eq!(scheduler.next_delay(), Duration::from_secs(240));
        assert!(scheduler.status(QueueCounts::unavailable("x")).backing_off);

        scheduler.record(report(true));

        assert_eq!(scheduler.next_delay(), Duration::from_secs(60));
        let snapshot = scheduler.status(QueueCounts::unavailable("x"));
        assert!(!snapshot.backing_off);
        assert!(snapshot.next_due_in.expect("due") <= 60);
    }

    #[test]
    fn a_history_of_zero_still_remembers_the_last_tick() {
        let scheduler =
            Scheduler::new(SchedulerConfig::new("http://x").with_history(0)).expect("scheduler");
        scheduler.record(report(true));

        let snapshot = scheduler.status(QueueCounts::unavailable("x"));

        assert_eq!(snapshot.recent_ticks.len(), 1);
        assert!(snapshot.last_tick.is_some());
    }

    #[test]
    fn the_error_type_reads_like_an_error() {
        let err = JobsError("no client".into());
        assert_eq!(err.to_string(), "no client");
        assert!(format!("{err:?}").contains("JobsError"));
    }

    struct HeavyResident(u64);

    impl lattice_base::resource::MemoryConsumer for HeavyResident {
        fn name(&self) -> &'static str {
            "heavy_resident"
        }

        fn class(&self) -> lattice_base::resource::ConsumerClass {
            lattice_base::resource::ConsumerClass::ModelWeights
        }

        fn resident_bytes(&self) -> u64 {
            self.0
        }

        fn reclaimable_bytes(&self) -> u64 {
            0
        }

        fn reclaim(
            &self,
            _target_bytes: u64,
            _level: lattice_base::resource::PressureLevel,
        ) -> u64 {
            0
        }
    }

    #[tokio::test]
    async fn scheduler_pauses_ticks_under_l3_pressure_without_backoff() {
        let ledger = Arc::new(lattice_base::resource::MemoryLedger::for_host());
        let allowance = ledger.total_allowance();
        let resident: Arc<dyn lattice_base::resource::MemoryConsumer> =
            Arc::new(HeavyResident(allowance));
        ledger.register(&resident);
        ledger.reconcile(allowance, None, Instant::now());
        assert!(ledger.background_paused());

        let scheduler = Scheduler::new(
            SchedulerConfig::new("http://127.0.0.1:1")
                .with_interval(Duration::from_secs(60))
                .with_history(3),
        )
        .expect("scheduler")
        .with_ledger(ledger);
        let report = scheduler.tick().await;
        assert!(report.ok);
        assert_eq!(
            report.drain.and_then(|d| d.detail).as_deref(),
            Some("paused under memory pressure")
        );
        assert!(!scheduler.status(QueueCounts::unavailable("x")).backing_off);
        drop(resident);
    }
}

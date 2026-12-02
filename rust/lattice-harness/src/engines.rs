use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use lattice_harness_api::engine::{
    Engine, EngineCommand, EngineHosting, EngineId, EngineState, EngineStatus,
};
use lattice_harness_api::{BoxFuture, HarnessError, HarnessResult};
use tokio::sync::{Mutex as AsyncMutex, RwLock};

pub const LOAD_CANCELLED: &str = "engine load was cancelled before it finished";
pub const LOAD_SUPERSEDED: &str = "engine was turned off while it was loading";

pub struct Loaded<T> {
    pub value: Arc<T>,
    pub bytes: u64,
    pub model_id: Option<String>,
}

pub type Loader<T> = Arc<dyn Fn() -> BoxFuture<'static, HarnessResult<Loaded<T>>> + Send + Sync>;

pub type Availability = Arc<dyn Fn() -> Option<String> + Send + Sync>;

#[derive(Debug, Clone, PartialEq, Eq)]
enum LastOutcome {
    Clean,
    Failed(String),
    Cancelled(&'static str),
}

struct StartingGuard<'a> {
    starting: &'a AtomicBool,
    outcome: &'a Mutex<LastOutcome>,
    settled: bool,
}

impl<'a> StartingGuard<'a> {
    fn engage(starting: &'a AtomicBool, outcome: &'a Mutex<LastOutcome>) -> Self {
        starting.store(true, Ordering::SeqCst);
        Self {
            starting,
            outcome,
            settled: false,
        }
    }

    fn settle(mut self, outcome: LastOutcome) {
        store_outcome(self.outcome, outcome);
        self.settled = true;
    }
}

impl Drop for StartingGuard<'_> {
    fn drop(&mut self) {
        if !self.settled {
            store_outcome(self.outcome, LastOutcome::Cancelled(LOAD_CANCELLED));
        }
        self.starting.store(false, Ordering::SeqCst);
    }
}

fn store_outcome(slot: &Mutex<LastOutcome>, outcome: LastOutcome) {
    let mut guard = slot.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    *guard = outcome;
}

pub struct EmbeddedSlot<T: Send + Sync + 'static> {
    engine: EngineId,
    slot: Arc<RwLock<Option<Loaded<T>>>>,
    loader: Loader<T>,
    availability: Option<Availability>,
    starting: AtomicBool,
    load_lock: AsyncMutex<()>,
    generation: AtomicU64,
    last_outcome: Mutex<LastOutcome>,
}

impl<T: Send + Sync + 'static> EmbeddedSlot<T> {
    pub fn new(engine: EngineId, loader: Loader<T>) -> Self {
        Self {
            engine,
            slot: Arc::new(RwLock::new(None)),
            loader,
            availability: None,
            starting: AtomicBool::new(false),
            load_lock: AsyncMutex::new(()),
            generation: AtomicU64::new(0),
            last_outcome: Mutex::new(LastOutcome::Clean),
        }
    }

    pub fn with_availability(mut self, availability: Availability) -> Self {
        self.availability = Some(availability);
        self
    }

    fn last_outcome(&self) -> LastOutcome {
        self.last_outcome
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }

    pub fn is_starting(&self) -> bool {
        self.starting.load(Ordering::SeqCst)
    }

    pub async fn current(&self) -> Option<Arc<T>> {
        self.slot
            .read()
            .await
            .as_ref()
            .map(|loaded| Arc::clone(&loaded.value))
    }

    pub async fn is_loaded(&self) -> bool {
        self.slot.read().await.is_some()
    }

    pub async fn acquire(&self) -> HarnessResult<Arc<T>> {
        if let Some(value) = self.current().await {
            return Ok(value);
        }
        if self.is_starting() {
            return Err(HarnessError::unsupported(format!(
                "engine {} is still starting; try again when it is on",
                self.engine.slug()
            )));
        }
        Err(HarnessError::unsupported(format!(
            "engine {} is off; turn it on before use",
            self.engine.slug()
        )))
    }

    pub async fn load(&self) -> HarnessResult<EngineStatus> {
        if let Some(reason) = self.availability.as_ref().and_then(|probe| probe()) {
            store_outcome(&self.last_outcome, LastOutcome::Failed(reason.clone()));
            return Err(HarnessError::not_found(reason));
        }
        if self.is_loaded().await {
            return Ok(self.snapshot().await);
        }
        let _serial = self.load_lock.lock().await;
        if self.is_loaded().await {
            return Ok(self.snapshot().await);
        }
        let generation = self.generation.load(Ordering::SeqCst);
        let guard = StartingGuard::engage(&self.starting, &self.last_outcome);
        match (self.loader)().await {
            Ok(loaded) => {
                let mut slot = self.slot.write().await;
                if self.generation.load(Ordering::SeqCst) != generation {
                    drop(slot);
                    drop(loaded);
                    guard.settle(LastOutcome::Cancelled(LOAD_SUPERSEDED));
                    return Err(HarnessError::Cancelled {
                        reason: LOAD_SUPERSEDED.to_string(),
                    });
                }
                *slot = Some(loaded);
                drop(slot);
                guard.settle(LastOutcome::Clean);
            }
            Err(error) => {
                guard.settle(LastOutcome::Failed(error.to_string()));
                return Err(error);
            }
        }
        Ok(self.snapshot().await)
    }

    pub async fn unload(&self) -> EngineStatus {
        self.generation.fetch_add(1, Ordering::SeqCst);
        let taken = self.slot.write().await.take();
        drop(taken);
        self.snapshot().await
    }

    pub async fn snapshot(&self) -> EngineStatus {
        let base = EngineStatus::new(self.engine, EngineHosting::Embedded, EngineState::Unloaded);
        if self.is_starting() {
            return EngineStatus {
                state: EngineState::Starting,
                ..base
            };
        }
        let guard = self.slot.read().await;
        if let Some(loaded) = guard.as_ref() {
            return EngineStatus {
                state: EngineState::Loaded,
                ..base
            }
            .with_memory(loaded.bytes, true)
            .with_model(loaded.model_id.clone());
        }
        drop(guard);
        if let Some(reason) = self.availability.as_ref().and_then(|probe| probe()) {
            return EngineStatus {
                state: EngineState::Unavailable,
                ..base
            }
            .with_detail(reason);
        }
        match self.last_outcome() {
            LastOutcome::Failed(detail) => EngineStatus {
                state: EngineState::Failed,
                ..base
            }
            .with_detail(detail),
            LastOutcome::Cancelled(detail) => base.with_detail(detail),
            LastOutcome::Clean => base,
        }
    }
}

impl<T: Send + Sync + 'static> Engine for EmbeddedSlot<T> {
    fn id(&self) -> EngineId {
        self.engine
    }

    fn hosting(&self) -> EngineHosting {
        EngineHosting::Embedded
    }

    fn status(&self) -> BoxFuture<'_, EngineStatus> {
        Box::pin(self.snapshot())
    }

    fn on(&self) -> BoxFuture<'_, HarnessResult<EngineStatus>> {
        Box::pin(self.load())
    }

    fn off(&self) -> BoxFuture<'_, HarnessResult<EngineStatus>> {
        Box::pin(async move { Ok(self.unload().await) })
    }
}

#[derive(Default, Clone)]
pub struct EngineController {
    engines: Arc<BTreeMap<EngineId, Arc<dyn Engine>>>,
}

pub struct EngineControllerBuilder {
    engines: BTreeMap<EngineId, Arc<dyn Engine>>,
}

impl EngineControllerBuilder {
    pub fn register(mut self, engine: Arc<dyn Engine>) -> Self {
        self.engines.insert(engine.id(), engine);
        self
    }

    pub fn build(self) -> EngineController {
        EngineController {
            engines: Arc::new(self.engines),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct EngineReport {
    pub engines: Vec<EngineStatus>,
    pub resident_bytes: u64,
}

impl EngineController {
    pub fn builder() -> EngineControllerBuilder {
        EngineControllerBuilder {
            engines: BTreeMap::new(),
        }
    }

    pub fn ids(&self) -> Vec<EngineId> {
        self.engines.keys().copied().collect()
    }

    pub fn engine(&self, id: EngineId) -> Option<Arc<dyn Engine>> {
        self.engines.get(&id).cloned()
    }

    pub async fn status(&self, id: EngineId) -> HarnessResult<EngineStatus> {
        let engine = self
            .engine(id)
            .ok_or_else(|| HarnessError::not_found(format!("engine {}", id.slug())))?;
        Ok(engine.status().await)
    }

    pub async fn report(&self) -> EngineReport {
        let mut engines = Vec::with_capacity(self.engines.len());
        for engine in self.engines.values() {
            engines.push(engine.status().await);
        }
        let resident_bytes = engines.iter().map(EngineStatus::resident_bytes).sum();
        EngineReport {
            engines,
            resident_bytes,
        }
    }

    pub async fn command(
        &self,
        id: EngineId,
        command: EngineCommand,
    ) -> HarnessResult<EngineStatus> {
        let engine = self
            .engine(id)
            .ok_or_else(|| HarnessError::not_found(format!("engine {}", id.slug())))?;
        match command {
            EngineCommand::On => engine.on().await,
            EngineCommand::Off => engine.off().await,
        }
    }

    pub async fn shutdown(&self) -> Vec<EngineStatus> {
        let mut out = Vec::with_capacity(self.engines.len());
        for engine in self.engines.values() {
            if let Ok(status) = engine.off().await {
                out.push(status);
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;

    struct Weights {
        drops: Arc<AtomicUsize>,
    }

    impl Drop for Weights {
        fn drop(&mut self) {
            self.drops.fetch_add(1, Ordering::SeqCst);
        }
    }

    fn slot(drops: Arc<AtomicUsize>, loads: Arc<AtomicUsize>) -> EmbeddedSlot<Weights> {
        EmbeddedSlot::new(
            EngineId::Whisper,
            Arc::new(move || {
                let drops = Arc::clone(&drops);
                let loads = Arc::clone(&loads);
                Box::pin(async move {
                    loads.fetch_add(1, Ordering::SeqCst);
                    Ok(Loaded {
                        value: Arc::new(Weights { drops }),
                        bytes: 1024,
                        model_id: Some("ggml-base".into()),
                    })
                })
            }),
        )
    }

    #[tokio::test]
    async fn off_drops_the_weights_and_on_reloads_them() {
        let drops = Arc::new(AtomicUsize::new(0));
        let loads = Arc::new(AtomicUsize::new(0));
        let engine = slot(Arc::clone(&drops), Arc::clone(&loads));
        assert_eq!(engine.snapshot().await.state, EngineState::Unloaded);
        assert!(engine.acquire().await.is_err());
        let status = engine.load().await.expect("on");
        assert_eq!(status.state, EngineState::Loaded);
        assert_eq!(status.resident_bytes(), 1024);
        assert_eq!(status.model_id.as_deref(), Some("ggml-base"));
        engine.load().await.expect("idempotent on");
        assert_eq!(loads.load(Ordering::SeqCst), 1);
        let off = engine.unload().await;
        assert_eq!(off.state, EngineState::Unloaded);
        assert_eq!(drops.load(Ordering::SeqCst), 1);
        engine.load().await.expect("reload");
        assert_eq!(loads.load(Ordering::SeqCst), 2);
    }

    #[tokio::test]
    async fn an_in_flight_borrow_keeps_weights_until_it_finishes() {
        let drops = Arc::new(AtomicUsize::new(0));
        let engine = slot(Arc::clone(&drops), Arc::new(AtomicUsize::new(0)));
        engine.load().await.expect("on");
        let borrowed = engine.acquire().await.expect("borrow");
        engine.unload().await;
        assert_eq!(drops.load(Ordering::SeqCst), 0);
        drop(borrowed);
        assert_eq!(drops.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn unavailable_engines_refuse_to_load_and_say_why() {
        let engine = slot(Arc::new(AtomicUsize::new(0)), Arc::new(AtomicUsize::new(0)))
            .with_availability(Arc::new(|| Some("model not installed".to_string())));
        let error = engine.load().await.expect_err("refused");
        assert!(error.to_string().contains("model not installed"));
        let status = engine.snapshot().await;
        assert_eq!(status.state, EngineState::Unavailable);
        assert_eq!(status.detail.as_deref(), Some("model not installed"));
    }

    #[tokio::test]
    async fn failed_loads_surface_the_error() {
        let engine: EmbeddedSlot<Weights> = EmbeddedSlot::new(
            EngineId::Ort,
            Arc::new(|| Box::pin(async { Err(HarnessError::internal("bad weights")) })),
        );
        assert!(engine.load().await.is_err());
        let status = engine.snapshot().await;
        assert_eq!(status.state, EngineState::Failed);
        assert!(status.detail.unwrap_or_default().contains("bad weights"));
    }

    fn gated_slot(
        gate: Arc<tokio::sync::Notify>,
        loads: Arc<AtomicUsize>,
    ) -> EmbeddedSlot<Weights> {
        EmbeddedSlot::new(
            EngineId::Ort,
            Arc::new(move || {
                let gate = Arc::clone(&gate);
                let loads = Arc::clone(&loads);
                Box::pin(async move {
                    loads.fetch_add(1, Ordering::SeqCst);
                    gate.notified().await;
                    Ok(Loaded {
                        value: Arc::new(Weights {
                            drops: Arc::new(AtomicUsize::new(0)),
                        }),
                        bytes: 2048,
                        model_id: None,
                    })
                })
            }),
        )
    }

    async fn wait_until_starting(engine: &EmbeddedSlot<Weights>) {
        for _ in 0..200 {
            if engine.is_starting() {
                return;
            }
            tokio::task::yield_now().await;
        }
        panic!("engine never reported starting");
    }

    #[tokio::test]
    async fn a_cancelled_load_resets_starting_and_reports_the_cancellation() {
        let gate = Arc::new(tokio::sync::Notify::new());
        let loads = Arc::new(AtomicUsize::new(0));
        let engine = Arc::new(gated_slot(Arc::clone(&gate), Arc::clone(&loads)));
        let task = tokio::spawn({
            let engine = Arc::clone(&engine);
            async move { engine.load().await }
        });
        wait_until_starting(&engine).await;
        assert_eq!(engine.snapshot().await.state, EngineState::Starting);
        task.abort();
        assert!(task.await.expect_err("aborted").is_cancelled());
        assert!(!engine.is_starting());
        let status = engine.snapshot().await;
        assert_eq!(status.state, EngineState::Unloaded);
        assert_eq!(status.detail.as_deref(), Some(LOAD_CANCELLED));
        let retry = tokio::spawn({
            let engine = Arc::clone(&engine);
            async move { engine.load().await }
        });
        wait_until_starting(&engine).await;
        gate.notify_one();
        let loaded = retry.await.expect("join").expect("retry loads");
        assert_eq!(loaded.state, EngineState::Loaded);
        assert_eq!(loaded.detail, None);
        assert_eq!(loads.load(Ordering::SeqCst), 2);
    }

    #[tokio::test]
    async fn snapshot_and_acquire_do_not_block_while_loading() {
        let gate = Arc::new(tokio::sync::Notify::new());
        let engine = Arc::new(gated_slot(Arc::clone(&gate), Arc::new(AtomicUsize::new(0))));
        let task = tokio::spawn({
            let engine = Arc::clone(&engine);
            async move { engine.load().await }
        });
        wait_until_starting(&engine).await;
        let quick = std::time::Duration::from_millis(250);
        let status = tokio::time::timeout(quick, engine.snapshot())
            .await
            .expect("snapshot must not wait for the loader");
        assert_eq!(status.state, EngineState::Starting);
        let refused = tokio::time::timeout(quick, engine.acquire())
            .await
            .expect("acquire must not wait for the loader");
        assert!(refused
            .err()
            .is_some_and(|error| error.to_string().contains("still starting")));
        assert!(!tokio::time::timeout(quick, engine.is_loaded())
            .await
            .expect("is_loaded must not wait"));
        gate.notify_one();
        assert_eq!(
            task.await.expect("join").expect("loaded").state,
            EngineState::Loaded
        );
        assert!(engine.acquire().await.is_ok());
    }

    #[tokio::test]
    async fn concurrent_loads_are_serialized_into_one_loader_call() {
        let gate = Arc::new(tokio::sync::Notify::new());
        let loads = Arc::new(AtomicUsize::new(0));
        let engine = Arc::new(gated_slot(Arc::clone(&gate), Arc::clone(&loads)));
        let first = tokio::spawn({
            let engine = Arc::clone(&engine);
            async move { engine.load().await }
        });
        wait_until_starting(&engine).await;
        let second = tokio::spawn({
            let engine = Arc::clone(&engine);
            async move { engine.load().await }
        });
        tokio::task::yield_now().await;
        gate.notify_one();
        assert_eq!(
            first.await.expect("join").expect("first").state,
            EngineState::Loaded
        );
        assert_eq!(
            second.await.expect("join").expect("second").state,
            EngineState::Loaded
        );
        assert_eq!(loads.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn turning_off_during_a_load_discards_the_loaded_weights() {
        let gate = Arc::new(tokio::sync::Notify::new());
        let engine = Arc::new(gated_slot(Arc::clone(&gate), Arc::new(AtomicUsize::new(0))));
        let task = tokio::spawn({
            let engine = Arc::clone(&engine);
            async move { engine.load().await }
        });
        wait_until_starting(&engine).await;
        let off = tokio::time::timeout(std::time::Duration::from_millis(250), engine.unload())
            .await
            .expect("off must not wait for the loader");
        assert_eq!(off.state, EngineState::Starting);
        gate.notify_one();
        let error = task.await.expect("join").expect_err("superseded");
        assert!(matches!(error, HarnessError::Cancelled { .. }));
        let status = engine.snapshot().await;
        assert_eq!(status.state, EngineState::Unloaded);
        assert_eq!(status.detail.as_deref(), Some(LOAD_SUPERSEDED));
        assert!(!engine.is_loaded().await);
    }

    #[tokio::test]
    async fn the_controller_reports_and_dispatches_commands() {
        let drops = Arc::new(AtomicUsize::new(0));
        let engine: Arc<dyn Engine> =
            Arc::new(slot(Arc::clone(&drops), Arc::new(AtomicUsize::new(0))));
        let controller = EngineController::builder().register(engine).build();
        assert_eq!(controller.ids(), vec![EngineId::Whisper]);
        let on = controller
            .command(EngineId::Whisper, EngineCommand::On)
            .await
            .expect("on");
        assert_eq!(on.state, EngineState::Loaded);
        let report = controller.report().await;
        assert_eq!(report.resident_bytes, 1024);
        assert!(controller
            .command(EngineId::Mlx, EngineCommand::On)
            .await
            .is_err());
        controller.shutdown().await;
        assert_eq!(drops.load(Ordering::SeqCst), 1);
        assert_eq!(
            controller
                .status(EngineId::Whisper)
                .await
                .expect("status")
                .state,
            EngineState::Unloaded
        );
    }
}

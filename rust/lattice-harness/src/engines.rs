use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use lattice_harness_api::engine::{
    Engine, EngineCommand, EngineHosting, EngineId, EngineState, EngineStatus,
};
use lattice_harness_api::{BoxFuture, HarnessError, HarnessResult};
use tokio::sync::RwLock;

pub struct Loaded<T> {
    pub value: Arc<T>,
    pub bytes: u64,
    pub model_id: Option<String>,
}

pub type Loader<T> = Arc<dyn Fn() -> BoxFuture<'static, HarnessResult<Loaded<T>>> + Send + Sync>;

pub type Availability = Arc<dyn Fn() -> Option<String> + Send + Sync>;

pub struct EmbeddedSlot<T: Send + Sync + 'static> {
    engine: EngineId,
    slot: Arc<RwLock<Option<Loaded<T>>>>,
    loader: Loader<T>,
    availability: Option<Availability>,
    starting: AtomicBool,
    last_error: Mutex<Option<String>>,
}

impl<T: Send + Sync + 'static> EmbeddedSlot<T> {
    pub fn new(engine: EngineId, loader: Loader<T>) -> Self {
        Self {
            engine,
            slot: Arc::new(RwLock::new(None)),
            loader,
            availability: None,
            starting: AtomicBool::new(false),
            last_error: Mutex::new(None),
        }
    }

    pub fn with_availability(mut self, availability: Availability) -> Self {
        self.availability = Some(availability);
        self
    }

    fn record_error(&self, detail: Option<String>) {
        let mut guard = self
            .last_error
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        *guard = detail;
    }

    fn last_error(&self) -> Option<String> {
        self.last_error
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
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
        Err(HarnessError::unsupported(format!(
            "engine {} is off; turn it on before use",
            self.engine.slug()
        )))
    }

    pub async fn load(&self) -> HarnessResult<EngineStatus> {
        if let Some(reason) = self.availability.as_ref().and_then(|probe| probe()) {
            self.record_error(Some(reason.clone()));
            return Err(HarnessError::not_found(reason));
        }
        let mut guard = self.slot.write().await;
        if guard.is_none() {
            self.starting.store(true, Ordering::SeqCst);
            let outcome = (self.loader)().await;
            self.starting.store(false, Ordering::SeqCst);
            match outcome {
                Ok(loaded) => {
                    *guard = Some(loaded);
                    self.record_error(None);
                }
                Err(error) => {
                    self.record_error(Some(error.to_string()));
                    return Err(error);
                }
            }
        }
        drop(guard);
        Ok(self.snapshot().await)
    }

    pub async fn unload(&self) -> EngineStatus {
        let taken = self.slot.write().await.take();
        drop(taken);
        self.snapshot().await
    }

    pub async fn snapshot(&self) -> EngineStatus {
        let base = EngineStatus::new(self.engine, EngineHosting::Embedded, EngineState::Unloaded);
        if self.starting.load(Ordering::SeqCst) {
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
        match self.last_error() {
            Some(detail) => EngineStatus {
                state: EngineState::Failed,
                ..base
            }
            .with_detail(detail),
            None => base,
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

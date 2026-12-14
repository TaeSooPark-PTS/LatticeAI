use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use lattice_harness_api::ids::ModelId;
use lattice_harness_api::model::{
    MemoryPressure, ModelBackend, SlotLease, SlotManager, SlotRequest,
};
use lattice_harness_api::{BoxFuture, HarnessError, HarnessResult};

use crate::runtime::lock;

#[derive(Debug, Clone)]
struct Resident {
    memory_mb: u64,
    active: std::collections::BTreeSet<u64>,
    pinned: bool,
    last_used: u64,
}

#[derive(Debug, Default)]
struct SlotState {
    next_lease: u64,
    tick: u64,
    resident: BTreeMap<ModelId, Resident>,
}

enum Step {
    Granted(SlotLease),
    Evict(ModelId),
    Fail(HarnessError),
}

pub type Releaser = Arc<dyn Fn() + Send + Sync>;

pub struct UnifiedMemorySlots {
    total_mb: u64,
    system_reserve_mb: u64,
    state: Mutex<SlotState>,
    backends: Mutex<BTreeMap<ModelId, Arc<dyn ModelBackend>>>,
    releasers: Mutex<BTreeMap<ModelId, Releaser>>,
}

impl UnifiedMemorySlots {
    pub fn new(total_mb: u64, system_reserve_mb: u64) -> Self {
        Self {
            total_mb,
            system_reserve_mb,
            state: Mutex::new(SlotState::default()),
            backends: Mutex::new(BTreeMap::new()),
            releasers: Mutex::new(BTreeMap::new()),
        }
    }

    pub fn register_releaser(&self, model: ModelId, releaser: Releaser) {
        lock(&self.releasers).insert(model, releaser);
    }

    pub fn forget(&self, model: &ModelId) -> bool {
        lock(&self.releasers).remove(model);
        lock(&self.state).resident.remove(model).is_some()
    }

    pub fn is_resident(&self, model: &ModelId) -> bool {
        lock(&self.state).resident.contains_key(model)
    }

    pub fn register(&self, backend: Arc<dyn ModelBackend>) {
        let model = backend.profile().model_id;
        lock(&self.backends).insert(model, backend);
    }

    pub fn resident_models(&self) -> Vec<ModelId> {
        lock(&self.state).resident.keys().cloned().collect()
    }

    fn budget_mb(&self) -> u64 {
        self.total_mb.saturating_sub(self.system_reserve_mb)
    }

    fn plan(&self, request: &SlotRequest) -> Step {
        let budget = self.budget_mb();
        let mut guard = lock(&self.state);
        let state = &mut *guard;
        state.tick += 1;
        let tick = state.tick;
        let next = state.next_lease + 1;
        if let Some(resident) = state.resident.get_mut(&request.model) {
            resident.active.insert(next);
            resident.last_used = tick;
            resident.pinned = resident.pinned || request.pinned;
            let memory_mb = resident.memory_mb;
            state.next_lease += 1;
            return Step::Granted(SlotLease {
                lease_id: state.next_lease,
                model: request.model.clone(),
                memory_mb,
            });
        }
        if request.memory_mb > budget {
            return Step::Fail(HarnessError::BudgetExceeded {
                budget: "unified_memory".to_string(),
                limit: budget,
                requested: request.memory_mb,
            });
        }
        let used: u64 = state
            .resident
            .values()
            .map(|resident| resident.memory_mb)
            .sum();
        if request.memory_mb <= budget.saturating_sub(used) {
            state.resident.insert(
                request.model.clone(),
                Resident {
                    memory_mb: request.memory_mb,
                    active: [next].into(),
                    pinned: request.pinned,
                    last_used: tick,
                },
            );
            state.next_lease += 1;
            return Step::Granted(SlotLease {
                lease_id: state.next_lease,
                model: request.model.clone(),
                memory_mb: request.memory_mb,
            });
        }
        let victim = state
            .resident
            .iter()
            .filter(|(_, resident)| resident.active.is_empty() && !resident.pinned)
            .min_by_key(|(_, resident)| resident.last_used)
            .map(|(model, _)| model.clone());
        match victim {
            Some(model) => {
                state.resident.remove(&model);
                Step::Evict(model)
            }
            None => Step::Fail(HarnessError::BudgetExceeded {
                budget: "unified_memory".to_string(),
                limit: budget,
                requested: used.saturating_add(request.memory_mb),
            }),
        }
    }
}

impl SlotManager for UnifiedMemorySlots {
    fn acquire<'a>(&'a self, request: SlotRequest) -> BoxFuture<'a, HarnessResult<SlotLease>> {
        Box::pin(async move {
            loop {
                match self.plan(&request) {
                    Step::Granted(lease) => return Ok(lease),
                    Step::Fail(error) => return Err(error),
                    Step::Evict(model) => {
                        let backend = lock(&self.backends).get(&model).cloned();
                        if let Some(backend) = backend {
                            let _ = backend.unload().await;
                        }
                        let releaser = lock(&self.releasers).remove(&model);
                        if let Some(releaser) = releaser {
                            releaser();
                        }
                    }
                }
            }
        })
    }

    fn abandon(&self, lease: SlotLease) {
        if let Some(resident) = lock(&self.state).resident.get_mut(&lease.model) {
            resident.active.remove(&lease.lease_id);
        }
    }

    fn release<'a>(&'a self, lease: SlotLease) -> BoxFuture<'a, HarnessResult<()>> {
        Box::pin(async move {
            self.abandon(lease);
            Ok(())
        })
    }

    fn pressure(&self) -> MemoryPressure {
        let resident_mb = lock(&self.state)
            .resident
            .values()
            .map(|resident| resident.memory_mb)
            .sum();
        MemoryPressure {
            total_mb: self.total_mb,
            reserved_mb: self.system_reserve_mb,
            resident_mb,
        }
    }
}

impl crate::resource::ledger::MemoryConsumer for UnifiedMemorySlots {
    fn name(&self) -> &'static str {
        "unified_memory_slots"
    }

    fn class(&self) -> crate::resource::ledger::ConsumerClass {
        crate::resource::ledger::ConsumerClass::ModelWeights
    }

    fn resident_bytes(&self) -> u64 {
        lock(&self.state)
            .resident
            .values()
            .map(|resident| resident.memory_mb.saturating_mul(1024 * 1024))
            .fold(0u64, u64::saturating_add)
    }

    fn reclaimable_bytes(&self) -> u64 {
        lock(&self.state)
            .resident
            .values()
            .filter(|resident| resident.active.is_empty() && !resident.pinned)
            .map(|resident| resident.memory_mb.saturating_mul(1024 * 1024))
            .fold(0u64, u64::saturating_add)
    }

    fn reclaim(&self, target_bytes: u64, level: crate::resource::pressure::PressureLevel) -> u64 {
        if level < crate::resource::pressure::PressureLevel::L3Severe || target_bytes == 0 {
            return 0;
        }
        let mut candidates: Vec<(ModelId, u64, u64)> = lock(&self.state)
            .resident
            .iter()
            .filter(|(_, resident)| resident.active.is_empty() && !resident.pinned)
            .map(|(id, resident)| (id.clone(), resident.last_used, resident.memory_mb))
            .collect();
        candidates.sort_by_key(|(_, last_used, _)| *last_used);
        let mut reclaimed = 0u64;
        for (model, _, memory_mb) in candidates {
            if reclaimed >= target_bytes {
                break;
            }
            let releaser = lock(&self.releasers).get(&model).cloned();
            if let Some(release) = releaser {
                release();
                let removed = lock(&self.state).resident.remove(&model).is_some();
                if removed {
                    reclaimed = reclaimed.saturating_add(memory_mb.saturating_mul(1024 * 1024));
                }
            }
        }
        reclaimed
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lattice_harness_api::model::{
        BackendKind, GenerationRequest, GenerationResponse, ModelCapabilityProfile, ModelLocality,
        ModelTier, PromptCaching, TokenSink,
    };
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct StubBackend {
        profile: ModelCapabilityProfile,
        unloads: AtomicUsize,
    }

    impl StubBackend {
        fn new(id: &str) -> Self {
            Self {
                profile: ModelCapabilityProfile {
                    model_id: ModelId::new(id),
                    backend: BackendKind::Mock,
                    tier: ModelTier::Slm,
                    locality: ModelLocality::Local,
                    context_window: 8192,
                    max_output_tokens: 1024,
                    native_tool_calling: false,
                    parallel_tool_calls: false,
                    grammars: Vec::new(),
                    json_mode: false,
                    vision: false,
                    supports_prefill: false,
                    tool_role: false,
                    prompt_caching: PromptCaching::None,
                    measured_json_reliability: 1.0,
                    resident_memory_mb: 1024,
                    tokens_per_second: 50.0,
                    cost_per_mtok_in: 0.0,
                    cost_per_mtok_out: 0.0,
                    image_caption: false,
                    image_generation: false,
                },
                unloads: AtomicUsize::new(0),
            }
        }

        fn unload_count(&self) -> usize {
            self.unloads.load(Ordering::Acquire)
        }
    }

    impl ModelBackend for StubBackend {
        fn profile(&self) -> ModelCapabilityProfile {
            self.profile.clone()
        }

        fn generate<'a>(
            &'a self,
            _request: GenerationRequest,
            _sink: Option<Arc<dyn TokenSink>>,
        ) -> BoxFuture<'a, HarnessResult<GenerationResponse>> {
            Box::pin(async { Err(HarnessError::internal("unused")) })
        }

        fn prewarm<'a>(
            &'a self,
            _prefix: Vec<lattice_harness_api::model::ChatMessage>,
            _cache_key: String,
        ) -> BoxFuture<'a, HarnessResult<lattice_harness_api::model::PrewarmReport>> {
            Box::pin(async { Err(HarnessError::internal("unused")) })
        }

        fn health(
            &self,
        ) -> BoxFuture<'_, HarnessResult<lattice_harness_api::model::BackendHealth>> {
            Box::pin(async { Err(HarnessError::internal("unused")) })
        }

        fn unload(&self) -> BoxFuture<'_, HarnessResult<()>> {
            self.unloads.fetch_add(1, Ordering::AcqRel);
            Box::pin(async { Ok(()) })
        }
    }

    fn request(model: &str, memory_mb: u64) -> SlotRequest {
        SlotRequest {
            model: ModelId::new(model),
            memory_mb,
            priority: 100,
            pinned: false,
        }
    }

    #[tokio::test]
    async fn the_least_recently_used_idle_model_is_evicted() {
        let slots = UnifiedMemorySlots::new(16_000, 4_000);
        let small = Arc::new(StubBackend::new("small"));
        slots.register(small.clone());
        let first = slots.acquire(request("small", 6_000)).await.expect("small");
        slots.release(first).await.expect("release");
        let second = slots.acquire(request("mid", 5_000)).await.expect("mid");
        slots.release(second).await.expect("release");
        let third = slots.acquire(request("large", 7_000)).await.expect("large");
        assert_eq!(third.memory_mb, 7_000);
        assert_eq!(
            slots.resident_models(),
            vec![ModelId::new("large"), ModelId::new("mid")]
        );
        assert_eq!(small.unload_count(), 1);
        assert_eq!(slots.pressure().resident_mb, 12_000);
    }

    #[tokio::test]
    async fn evicting_an_idle_media_session_runs_its_releaser_and_forget_frees_memory() {
        let slots = UnifiedMemorySlots::new(10_000, 2_000);
        let released = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let flag = Arc::clone(&released);
        let lease = slots
            .acquire(request("caption", 6_000))
            .await
            .expect("caption");
        slots.register_releaser(
            ModelId::new("caption"),
            Arc::new(move || flag.store(true, std::sync::atomic::Ordering::SeqCst)),
        );
        slots.release(lease).await.expect("release");
        assert!(slots.is_resident(&ModelId::new("caption")));
        let generator = slots
            .acquire(request("generator", 6_000))
            .await
            .expect("gen");
        assert!(released.load(std::sync::atomic::Ordering::SeqCst));
        assert!(!slots.is_resident(&ModelId::new("caption")));
        slots.release(generator).await.expect("release");
        assert!(slots.forget(&ModelId::new("generator")));
        assert!(!slots.forget(&ModelId::new("generator")));
        assert_eq!(slots.pressure().resident_mb, 0);
    }

    #[tokio::test]
    async fn busy_models_are_never_evicted() {
        let slots = UnifiedMemorySlots::new(16_000, 4_000);
        let _held = slots.acquire(request("a", 8_000)).await.expect("a");
        let refused = slots.acquire(request("b", 8_000)).await;
        assert!(matches!(refused, Err(HarnessError::BudgetExceeded { .. })));
        let oversized = slots.acquire(request("c", 13_000)).await;
        assert!(matches!(
            oversized,
            Err(HarnessError::BudgetExceeded { .. })
        ));
    }

    #[tokio::test]
    async fn aborting_100_generations_releases_slots_and_stale_leases_cannot_unlock_replacements() {
        use lattice_harness_api::model::SlotGuard;
        let slots = Arc::new(UnifiedMemorySlots::new(1024, 0));
        for cycle in 0..100 {
            let owner = slots.clone();
            let (tx, rx) = tokio::sync::oneshot::channel();
            let task = tokio::spawn(async move {
                let lease = owner
                    .acquire(request(&format!("model-{cycle}"), 1024))
                    .await
                    .expect("slot");
                let _guard = SlotGuard::new(owner.as_ref(), lease.clone());
                tx.send(lease).expect("ready");
                std::future::pending::<()>().await;
            });
            let stale = rx.await.expect("ready");
            task.abort();
            assert!(task.await.expect_err("abort").is_cancelled());
            let fresh = slots
                .acquire(request(stale.model.as_str(), 1024))
                .await
                .expect("restart");
            slots.release(stale).await.expect("stale");
            assert!(slots.acquire(request("other", 1024)).await.is_err());
            slots.release(fresh).await.expect("release");
        }
        assert!(slots.acquire(request("other", 1024)).await.is_ok());
    }
}

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use lattice_harness_api::ids::ModelId;
use lattice_harness_api::model::{
    MemoryPressure, ModelBackend, SlotLease, SlotManager, SlotRequest,
};
use lattice_harness_api::{BoxFuture, HarnessError, HarnessResult};

use crate::resource::companion::{
    CompanionBudgetV2, HostMemoryProbe, MemoryProbe, MemorySample, ResourceVector, MIB,
};
use crate::runtime::lock;

const CONFIRM_STEP: Duration = Duration::from_millis(50);
const CONFIRM_STEPS: usize = 20;
const RELOAD_COOLDOWN: Duration = Duration::from_secs(30);
const LARGE_RELOAD_COOLDOWN: Duration = Duration::from_secs(60);
const LARGE_MODEL_MB: u64 = 8 * 1024;
const SWAP_WINDOW: Duration = Duration::from_secs(60);
const SWAPS_BEFORE_HOLD: usize = 3;

#[derive(Debug, Clone)]
struct Resident {
    memory_mb: u64,
    active: BTreeSet<u64>,
    pinned: bool,
    last_used: u64,
    loaded_at: Instant,
}

#[derive(Debug)]
struct SlotState {
    next_lease: u64,
    tick: u64,
    resident: BTreeMap<ModelId, Resident>,
    budget: CompanionBudgetV2<ModelId>,
    released_from: BTreeMap<ModelId, MemorySample>,
    pressed_out: BTreeMap<ModelId, (Instant, Duration)>,
    evicted: BTreeMap<ModelId, Instant>,
    swaps: VecDeque<Instant>,
}

impl SlotState {
    fn lease(&mut self, model: &ModelId) -> Option<SlotLease> {
        let resident = self.resident.get_mut(model)?;
        self.next_lease += 1;
        resident.active.insert(self.next_lease);
        Some(SlotLease {
            lease_id: self.next_lease,
            model: model.clone(),
            memory_mb: resident.memory_mb,
        })
    }

    fn retire(&mut self, model: &ModelId, before: MemorySample, now: Instant) -> bool {
        if self.resident.remove(model).is_none() {
            return false;
        }
        self.budget.begin_release(model, now);
        self.released_from.insert(model.clone(), before);
        true
    }

    fn measure(&mut self, after: &MemorySample, now: Instant) {
        for (model, claimed) in self.budget.releasing() {
            let Some(before) = self.released_from.get(&model).copied() else {
                continue;
            };
            let credited = self
                .budget
                .confirm(&model, &before.receipt(after, claimed))
                .ram;
            for (other, baseline) in &mut self.released_from {
                if *other != model {
                    *baseline = baseline.without(credited);
                }
            }
        }
        self.budget.settle(now);
        let budget = &self.budget;
        self.released_from.retain(|model, _| budget.holds(model));
    }

    /// Whether models keep displacing each other: three times within a minute
    /// a model came back that had just been evicted.
    fn swapping_too_often(&mut self, incoming: &ModelId, now: Instant) -> bool {
        let recent = |at: &Instant| now.saturating_duration_since(*at) < SWAP_WINDOW;
        self.swaps.retain(recent);
        self.evicted.retain(|_, at| recent(at));
        if self.swaps.len() >= SWAPS_BEFORE_HOLD {
            return true;
        }
        if self.evicted.contains_key(incoming) {
            self.swaps.push_back(now);
        }
        false
    }
}

enum Step {
    Granted(SlotLease),
    Evict(ModelId),
    Fail(HarnessError),
}

pub type Releaser = Arc<dyn Fn() + Send + Sync>;

/// Decides which local models may be resident together.
///
/// An evicted model keeps its share of the budget until the operating system
/// shows that its memory came back, so a failed unload never makes room.
pub struct UnifiedMemorySlots {
    total_mb: u64,
    system_reserve_mb: u64,
    state: Mutex<SlotState>,
    backends: Mutex<BTreeMap<ModelId, Arc<dyn ModelBackend>>>,
    releasers: Mutex<BTreeMap<ModelId, Releaser>>,
    probe: Arc<dyn MemoryProbe>,
}

impl UnifiedMemorySlots {
    pub fn new(total_mb: u64, system_reserve_mb: u64) -> Self {
        Self::with_probe(total_mb, system_reserve_mb, Arc::new(HostMemoryProbe))
    }

    pub fn with_probe(total_mb: u64, system_reserve_mb: u64, probe: Arc<dyn MemoryProbe>) -> Self {
        Self {
            total_mb,
            system_reserve_mb,
            state: Mutex::new(SlotState {
                next_lease: 0,
                tick: 0,
                resident: BTreeMap::new(),
                budget: CompanionBudgetV2::new(
                    ResourceVector::ram(total_mb.saturating_mul(MIB)),
                    ResourceVector::ram(system_reserve_mb.saturating_mul(MIB)),
                ),
                released_from: BTreeMap::new(),
                pressed_out: BTreeMap::new(),
                evicted: BTreeMap::new(),
                swaps: VecDeque::new(),
            }),
            backends: Mutex::new(BTreeMap::new()),
            releasers: Mutex::new(BTreeMap::new()),
            probe,
        }
    }

    pub fn register_releaser(&self, model: ModelId, releaser: Releaser) {
        lock(&self.releasers).insert(model, releaser);
    }

    /// Gives back a slot whose model never loaded.
    pub fn cancel(&self, model: &ModelId) -> bool {
        lock(&self.releasers).remove(model);
        let mut state = lock(&self.state);
        state.budget.cancel(model);
        state.released_from.remove(model);
        state.resident.remove(model).is_some()
    }

    /// Runs `unload` for an idle model and frees what measurably came back.
    pub fn retire(&self, model: &ModelId, unload: impl FnOnce()) -> bool {
        let before = self.probe.sample();
        lock(&self.releasers).remove(model);
        let retired = lock(&self.state).retire(model, before, Instant::now());
        unload();
        self.measure();
        retired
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

    /// Memory that was released but not yet seen to come back.
    pub fn pending_release_mb(&self) -> u64 {
        let state = lock(&self.state);
        let resident: u64 = state.resident.values().map(|held| held.memory_mb).sum();
        (state.budget.accounted().ram / MIB).saturating_sub(resident)
    }

    fn budget_mb(&self) -> u64 {
        self.total_mb.saturating_sub(self.system_reserve_mb)
    }

    fn measure(&self) {
        let after = self.probe.sample();
        lock(&self.state).measure(&after, Instant::now());
    }

    fn refuse(&self, budget: &str, requested: u64) -> Step {
        Step::Fail(HarnessError::BudgetExceeded {
            budget: budget.to_string(),
            limit: self.budget_mb(),
            requested,
        })
    }

    fn plan(&self, request: &SlotRequest, now: Instant) -> Step {
        let budget = self.budget_mb();
        let mut guard = lock(&self.state);
        let state = &mut *guard;
        state.tick += 1;
        let tick = state.tick;
        if let Some(resident) = state.resident.get_mut(&request.model) {
            resident.last_used = tick;
            resident.pinned = resident.pinned || request.pinned;
            if let Some(lease) = state.lease(&request.model) {
                return Step::Granted(lease);
            }
        }
        if request.memory_mb > budget {
            return self.refuse("unified_memory", request.memory_mb);
        }
        if let Some((since, cooldown)) = state.pressed_out.get(&request.model) {
            if now.saturating_duration_since(*since) < *cooldown {
                return self.refuse("unified_memory_cooldown", request.memory_mb);
            }
            state.pressed_out.remove(&request.model);
        }
        let want = ResourceVector::ram(request.memory_mb.saturating_mul(MIB));
        state.budget.revive(&request.model);
        let missing = if state.budget.holds(&request.model) {
            state.released_from.remove(&request.model);
            Ok(())
        } else {
            state.budget.admit(request.model.clone(), want)
        };
        if missing.is_ok() {
            state.resident.insert(
                request.model.clone(),
                Resident {
                    memory_mb: request.memory_mb,
                    active: BTreeSet::new(),
                    pinned: request.pinned,
                    last_used: tick,
                    loaded_at: now,
                },
            );
            if let Some(lease) = state.lease(&request.model) {
                return Step::Granted(lease);
            }
        }
        let used = state.budget.accounted().ram / MIB;
        let victim = state
            .resident
            .iter()
            .filter(|(_, resident)| resident.active.is_empty() && !resident.pinned)
            .min_by_key(|(_, resident)| resident.last_used)
            .map(|(model, _)| model.clone());
        match victim {
            Some(_) if state.swapping_too_often(&request.model, now) => self.refuse(
                "unified_memory_swapping",
                used.saturating_add(request.memory_mb),
            ),
            Some(model) => {
                state.evicted.insert(model.clone(), now);
                Step::Evict(model)
            }
            None => self.refuse("unified_memory", used.saturating_add(request.memory_mb)),
        }
    }

    async fn evict(&self, model: ModelId, needed_mb: u64) {
        let before = self.probe.sample();
        if !lock(&self.state).retire(&model, before, Instant::now()) {
            return;
        }
        let backend = lock(&self.backends).get(&model).cloned();
        if let Some(backend) = backend {
            // WHY: an unload result is only the owner's word; the measurement below decides what is freed.
            let _ = backend.unload().await;
        }
        let releaser = lock(&self.releasers).remove(&model);
        if let Some(releaser) = releaser {
            releaser();
        }
        let needed = ResourceVector::ram(needed_mb.saturating_mul(MIB));
        for step in 0..CONFIRM_STEPS {
            self.measure();
            let waiting = {
                let state = lock(&self.state);
                state.released_from.contains_key(&model)
                    && !state.budget.shortfall(needed).is_zero()
            };
            if !waiting || step + 1 == CONFIRM_STEPS {
                return;
            }
            tokio::time::sleep(CONFIRM_STEP).await;
        }
    }
}

impl SlotManager for UnifiedMemorySlots {
    fn acquire<'a>(&'a self, request: SlotRequest) -> BoxFuture<'a, HarnessResult<SlotLease>> {
        Box::pin(async move {
            self.measure();
            loop {
                match self.plan(&request, Instant::now()) {
                    Step::Granted(lease) => return Ok(lease),
                    Step::Fail(error) => return Err(error),
                    Step::Evict(model) => self.evict(model, request.memory_mb).await,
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
        MemoryPressure {
            total_mb: self.total_mb,
            reserved_mb: self.system_reserve_mb,
            resident_mb: lock(&self.state).budget.accounted().ram / MIB,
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
        lock(&self.state).budget.accounted().ram
    }

    fn reclaimable_bytes(&self) -> u64 {
        lock(&self.state)
            .resident
            .values()
            .filter(|resident| resident.active.is_empty() && !resident.pinned)
            .map(|resident| resident.memory_mb.saturating_mul(MIB))
            .fold(0u64, u64::saturating_add)
    }

    fn reclaim(&self, target_bytes: u64, level: crate::resource::pressure::PressureLevel) -> u64 {
        use crate::resource::pressure::PressureLevel;
        if level < PressureLevel::L3Severe || target_bytes == 0 {
            return 0;
        }
        let now = Instant::now();
        let mut candidates: Vec<(ModelId, u64, u64)> = lock(&self.state)
            .resident
            .iter()
            .filter(|(_, resident)| {
                resident.active.is_empty()
                    && !resident.pinned
                    && (level == PressureLevel::L4Critical
                        || now.saturating_duration_since(resident.loaded_at)
                            >= reload_cooldown(resident.memory_mb))
            })
            .map(|(id, resident)| (id.clone(), resident.last_used, resident.memory_mb))
            .collect();
        candidates.sort_by_key(|(_, last_used, _)| *last_used);
        let held = self.resident_bytes();
        for (model, _, memory_mb) in candidates {
            if held.saturating_sub(self.resident_bytes()) >= target_bytes {
                break;
            }
            let releaser = lock(&self.releasers).get(&model).cloned();
            if let Some(release) = releaser {
                self.retire(&model, || release());
                lock(&self.state)
                    .pressed_out
                    .insert(model, (now, reload_cooldown(memory_mb)));
            }
        }
        held.saturating_sub(self.resident_bytes())
    }
}

fn reload_cooldown(memory_mb: u64) -> Duration {
    if memory_mb >= LARGE_MODEL_MB {
        LARGE_RELOAD_COOLDOWN
    } else {
        RELOAD_COOLDOWN
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::resource::ledger::MemoryConsumer;
    use crate::resource::pressure::PressureLevel;
    use lattice_harness_api::model::{
        BackendKind, GenerationRequest, GenerationResponse, ModelCapabilityProfile, ModelLocality,
        ModelTier, PromptCaching, TokenSink,
    };
    use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};

    #[derive(Default)]
    struct Machine {
        available: AtomicU64,
    }

    impl Machine {
        fn free(&self, mb: u64) {
            self.available.fetch_add(mb * MIB, Ordering::AcqRel);
        }
    }

    impl MemoryProbe for Machine {
        fn sample(&self) -> MemorySample {
            MemorySample {
                process_bytes: None,
                available_bytes: Some(self.available.load(Ordering::Acquire)),
            }
        }
    }

    struct EverythingComesBack(AtomicU64);

    impl MemoryProbe for EverythingComesBack {
        fn sample(&self) -> MemorySample {
            MemorySample {
                process_bytes: None,
                available_bytes: Some(self.0.fetch_add(1 << 40, Ordering::AcqRel)),
            }
        }
    }

    fn slots(total_mb: u64, reserve_mb: u64) -> UnifiedMemorySlots {
        UnifiedMemorySlots::with_probe(
            total_mb,
            reserve_mb,
            Arc::new(EverythingComesBack(AtomicU64::new(0))),
        )
    }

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
        let slots = slots(16_000, 4_000);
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
    async fn evicting_an_idle_media_session_runs_its_releaser_and_retiring_frees_memory() {
        let slots = slots(10_000, 2_000);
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
        assert!(slots.retire(&ModelId::new("generator"), || {}));
        assert!(!slots.retire(&ModelId::new("generator"), || {}));
        assert_eq!(slots.pressure().resident_mb, 0);
    }

    #[tokio::test]
    async fn busy_models_are_never_evicted() {
        let slots = slots(16_000, 4_000);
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
        let slots = Arc::new(slots(1024, 0));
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

    async fn use_once(slots: &UnifiedMemorySlots, model: &str, mb: u64) -> HarnessResult<()> {
        let lease = slots.acquire(request(model, mb)).await?;
        slots.release(lease).await
    }

    #[tokio::test(start_paused = true)]
    async fn an_unload_that_frees_nothing_makes_no_room() {
        let machine = Arc::new(Machine::default());
        let slots = UnifiedMemorySlots::with_probe(12_000, 2_000, machine.clone());
        slots.register(Arc::new(StubBackend::new("first")));
        use_once(&slots, "first", 6_000).await.expect("first");
        let refused = use_once(&slots, "second", 6_000).await;
        assert!(matches!(refused, Err(HarnessError::BudgetExceeded { .. })));
        assert_eq!(slots.pending_release_mb(), 6_000);
        machine.free(1_999);
        assert!(use_once(&slots, "second", 6_000).await.is_err());
        machine.free(1);
        use_once(&slots, "second", 6_000).await.expect("room");
        assert_eq!(slots.pending_release_mb(), 4_000);
        machine.free(4_000);
        slots.measure();
        assert_eq!(slots.pending_release_mb(), 0);
        assert_eq!(slots.pressure().resident_mb, 6_000);
    }

    #[tokio::test(start_paused = true)]
    async fn bytes_that_came_back_once_are_credited_to_one_release() {
        let machine = Arc::new(Machine::default());
        let slots = UnifiedMemorySlots::with_probe(8_000, 0, machine.clone());
        for model in ["a", "b"] {
            use_once(&slots, model, 4_000).await.expect("load");
        }
        for model in ["a", "b"] {
            assert!(slots.retire(&ModelId::new(model), || {}));
        }
        machine.free(4_000);
        slots.measure();
        slots.measure();
        assert_eq!(slots.pending_release_mb(), 4_000);
    }

    #[tokio::test(start_paused = true)]
    async fn a_model_reused_while_its_release_is_pending_counts_once() {
        let slots = UnifiedMemorySlots::with_probe(8_000, 0, Arc::new(Machine::default()));
        use_once(&slots, "a", 5_000).await.expect("load");
        assert!(slots.retire(&ModelId::new("a"), || {}));
        use_once(&slots, "a", 5_000).await.expect("still in memory");
        assert_eq!(slots.pressure().resident_mb, 5_000);
        assert_eq!(slots.pending_release_mb(), 0);
    }

    #[tokio::test]
    async fn two_models_that_keep_displacing_each_other_stop_after_three_swaps() {
        let slots = slots(8_000, 0);
        for model in ["a", "b", "a", "b", "a"] {
            use_once(&slots, model, 6_000).await.expect(model);
        }
        let held = use_once(&slots, "b", 6_000).await.expect_err("held");
        assert!(matches!(
            held,
            HarnessError::BudgetExceeded { budget, .. } if budget == "unified_memory_swapping"
        ));
        assert!(slots.is_resident(&ModelId::new("a")));
        use_once(&slots, "a", 6_000)
            .await
            .expect("the resident model still answers");
    }

    #[tokio::test]
    async fn pressure_spares_a_fresh_model_and_then_delays_its_return() {
        let slots = slots(8_000, 0);
        let gone = Arc::new(AtomicBool::new(false));
        use_once(&slots, "caption", 1_000).await.expect("caption");
        let flag = Arc::clone(&gone);
        slots.register_releaser(
            ModelId::new("caption"),
            Arc::new(move || flag.store(true, Ordering::SeqCst)),
        );
        assert_eq!(slots.reclaim(MIB, PressureLevel::L3Severe), 0);
        assert!(!gone.load(Ordering::SeqCst));
        assert_eq!(slots.reclaim(MIB, PressureLevel::L4Critical), 1_000 * MIB);
        assert!(gone.load(Ordering::SeqCst));
        let early = use_once(&slots, "caption", 1_000).await.expect_err("early");
        assert!(matches!(
            early,
            HarnessError::BudgetExceeded { budget, .. } if budget == "unified_memory_cooldown"
        ));
        assert!(matches!(
            slots.plan(&request("caption", 1_000), Instant::now() + RELOAD_COOLDOWN),
            Step::Granted(_)
        ));
    }
}

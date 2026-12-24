use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, RwLock, Weak};
use std::time::Instant;

use lattice_harness_api::exec::{Priority, ResourcePort, ResourceReservation};
use lattice_harness_api::{HarnessError, HarnessResult};
use lattice_sys::MemoryPressure as OsMemoryPressure;
use serde::{Deserialize, Serialize};

use crate::resource::budget::MemoryBudgetPlan;
use crate::resource::companion::{
    HostMemoryProbe, MemoryProbe, ReclaimEvidence, ReclaimReceipt, ResourceVector,
};
use crate::resource::pressure::{PressureLadder, PressureLevel};

pub const CONSUMER_CLASSES: usize = 11;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConsumerClass {
    ModelWeights = 0,
    KvCache = 1,
    ExpertCache = 2,
    DraftModel = 3,
    OnnxSession = 4,
    VectorIndex = 5,
    LexicalIndex = 6,
    SqliteCache = 7,
    IngestBuffers = 8,
    RenderBuffers = 9,
    Misc = 10,
}

impl ConsumerClass {
    pub const fn index(self) -> usize {
        self as usize
    }

    /// Rebuildable index caches first, then the fixed order from idle
    /// recognition sessions to textures, and model weights last.
    pub const fn reclaim_order() -> [Self; CONSUMER_CLASSES] {
        [
            Self::LexicalIndex,
            Self::VectorIndex,
            Self::SqliteCache,
            Self::OnnxSession,
            Self::IngestBuffers,
            Self::DraftModel,
            Self::ExpertCache,
            Self::KvCache,
            Self::RenderBuffers,
            Self::ModelWeights,
            Self::Misc,
        ]
    }

    pub fn from_label(label: &str) -> Self {
        match label {
            "model_weights" | "weights" => Self::ModelWeights,
            "kv" | "kv_cache" => Self::KvCache,
            "expert_cache" | "experts" => Self::ExpertCache,
            "draft_model" | "draft" => Self::DraftModel,
            "onnx" | "onnx_session" => Self::OnnxSession,
            "vector" | "vector_index" => Self::VectorIndex,
            "bm25" | "lexical_index" => Self::LexicalIndex,
            "sqlite" | "sqlite_cache" => Self::SqliteCache,
            "ingest" | "ingest_buffers" => Self::IngestBuffers,
            "render" | "render_buffers" => Self::RenderBuffers,
            _ => Self::Misc,
        }
    }
}

pub trait MemoryConsumer: Send + Sync {
    fn name(&self) -> &'static str;
    fn class(&self) -> ConsumerClass;
    fn resident_bytes(&self) -> u64;
    fn reclaimable_bytes(&self) -> u64;
    fn reclaim(&self, target_bytes: u64, level: PressureLevel) -> u64;
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReclaimSuggestion {
    pub key: String,
    pub en: String,
    pub ko: String,
}

pub struct LedgerReservation {
    class: ConsumerClass,
    bytes: u64,
    counters: Option<Arc<[AtomicU64; CONSUMER_CLASSES]>>,
}

impl LedgerReservation {
    pub fn class(&self) -> ConsumerClass {
        self.class
    }

    pub fn bytes(&self) -> u64 {
        self.bytes
    }
}

impl Drop for LedgerReservation {
    fn drop(&mut self) {
        if let Some(counters) = self.counters.take() {
            counters[self.class.index()].fetch_sub(self.bytes, Ordering::AcqRel);
        }
    }
}

pub enum Admission {
    Granted(LedgerReservation),
    GrantedAfterReclaim {
        reservation: LedgerReservation,
        reclaimed: u64,
    },
    Denied {
        shortfall: u64,
        suggestion: ReclaimSuggestion,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LedgerSnapshot {
    pub budget_bytes: u64,
    pub reserved_total_bytes: u64,
    pub resident_reported_bytes: u64,
    pub pressure: PressureLevel,
    pub utilization_pct: u8,
    pub untracked_bytes: u64,
    pub leak_suspected: bool,
}

pub struct MemoryLedger {
    budget: RwLock<MemoryBudgetPlan>,
    consumers: RwLock<Vec<Weak<dyn MemoryConsumer>>>,
    reserved: Arc<[AtomicU64; CONSUMER_CLASSES]>,
    ladder: Arc<PressureLadder>,
    baseline_untracked: AtomicU64,
    last_footprint: AtomicU64,
}

impl MemoryLedger {
    pub fn new(plan: MemoryBudgetPlan) -> Self {
        Self::with_ladder_config(plan, crate::resource::pressure::LadderConfig::default())
    }

    pub fn with_ladder_config(
        plan: MemoryBudgetPlan,
        config: crate::resource::pressure::LadderConfig,
    ) -> Self {
        Self {
            budget: RwLock::new(plan),
            consumers: RwLock::new(Vec::new()),
            reserved: Arc::new(std::array::from_fn(|_| AtomicU64::new(0))),
            ladder: Arc::new(PressureLadder::new(config)),
            baseline_untracked: AtomicU64::new(0),
            last_footprint: AtomicU64::new(0),
        }
    }

    pub fn for_host() -> Self {
        Self::new(MemoryBudgetPlan::from_host())
    }

    pub fn budget(&self) -> MemoryBudgetPlan {
        *self
            .budget
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    pub fn register(&self, consumer: &Arc<dyn MemoryConsumer>) {
        let mut guard = self
            .consumers
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        guard.retain(|w| w.strong_count() > 0);
        guard.push(Arc::downgrade(consumer));
    }

    pub fn reserved_total(&self) -> u64 {
        self.reserved
            .iter()
            .map(|c| c.load(Ordering::Acquire))
            .fold(0u64, u64::saturating_add)
    }

    pub fn pressure_level(&self) -> PressureLevel {
        self.ladder.level()
    }

    pub fn background_paused(&self) -> bool {
        self.ladder.level() >= PressureLevel::L3Severe
    }

    pub fn pressure_notice(&self) -> Option<crate::resource::pressure::PressureNotice> {
        self.ladder.level().user_notice()
    }

    pub fn reconcile_host(&self) -> LedgerSnapshot {
        let footprint = lattice_sys::current_process_memory()
            .map(|sample| sample.bytes)
            .unwrap_or(0);
        let os_pressure = lattice_sys::memory().pressure;
        self.reconcile(footprint, os_pressure, Instant::now())
    }

    pub fn total_allowance(&self) -> u64 {
        let plan = self.budget();
        plan.model_budget_bytes
            .saturating_add(plan.non_model_cache_bytes)
    }

    pub fn reserve(&self, class: ConsumerClass, bytes: u64, priority: Priority) -> Admission {
        let allowance = self.total_allowance();
        if self.background_paused() && priority == Priority::Background && bytes > 0 {
            let (key, en, ko) = if self.ladder.level() == PressureLevel::L4Critical {
                (
                    "ledger.denied.l4_background",
                    "Background allocations are paused under critical memory pressure.",
                    "심각한 메모리 압력 때문에 백그라운드 할당이 일시 중지되었습니다.",
                )
            } else {
                (
                    "ledger.denied.l3_background",
                    "Background jobs are paused while memory pressure is severe.",
                    "메모리가 부족해 백그라운드 작업을 잠시 멈췄어요.",
                )
            };
            return Admission::Denied {
                shortfall: bytes,
                suggestion: ReclaimSuggestion {
                    key: key.into(),
                    en: en.into(),
                    ko: ko.into(),
                },
            };
        }

        if self.try_claim(class, bytes, allowance) {
            return Admission::Granted(LedgerReservation {
                class,
                bytes,
                counters: Some(Arc::clone(&self.reserved)),
            });
        }

        let needed = self
            .reserved_total()
            .saturating_add(bytes)
            .saturating_sub(allowance);
        let reclaimed = self.reclaim_bytes(needed, PressureLevel::L2Warning);
        if self.try_claim(class, bytes, allowance) {
            return Admission::GrantedAfterReclaim {
                reservation: LedgerReservation {
                    class,
                    bytes,
                    counters: Some(Arc::clone(&self.reserved)),
                },
                reclaimed: reclaimed.confirmed().ram,
            };
        }

        let shortfall = self
            .reserved_total()
            .saturating_add(bytes)
            .saturating_sub(allowance);
        Admission::Denied {
            shortfall,
            suggestion: ReclaimSuggestion {
                key: "ledger.denied.insufficient_budget".into(),
                en: "Close idle models or lower context length to free memory.".into(),
                ko: "유휴 모델을 내리거나 문맥 길이를 줄여 메모리를 확보해 주세요.".into(),
            },
        }
    }

    /// Asks consumers for memory. What they report is only a claim; the
    /// receipt confirms what this process measurably gave back.
    pub fn reclaim_bytes(&self, target: u64, level: PressureLevel) -> ReclaimReceipt {
        if target == 0 {
            return ReclaimReceipt::new(ResourceVector::default(), ReclaimEvidence::Unconfirmed);
        }
        let before = HostMemoryProbe.sample();
        let active: Vec<Arc<dyn MemoryConsumer>> = {
            let guard = self
                .consumers
                .read()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            guard.iter().filter_map(Weak::upgrade).collect()
        };
        let mut reclaimed = 0u64;
        for class in ConsumerClass::reclaim_order() {
            if reclaimed >= target {
                break;
            }
            for consumer in active.iter().filter(|c| c.class() == class) {
                if reclaimed >= target {
                    break;
                }
                if consumer.reclaimable_bytes() == 0 {
                    continue;
                }
                let got = consumer.reclaim(target.saturating_sub(reclaimed), level);
                reclaimed = reclaimed.saturating_add(got);
            }
        }
        if level >= PressureLevel::L1Caution {
            let _ = lattice_sys::trim_allocator_memory();
        }
        before.receipt(&HostMemoryProbe.sample(), ResourceVector::ram(reclaimed))
    }

    pub fn reconcile(
        &self,
        actual_footprint_bytes: u64,
        os_pressure: Option<OsMemoryPressure>,
        now: Instant,
    ) -> LedgerSnapshot {
        let allowance = self.total_allowance().max(1);
        let reserved = self.reserved_total();
        let active: Vec<Arc<dyn MemoryConsumer>> = {
            let guard = self
                .consumers
                .read()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            guard.iter().filter_map(Weak::upgrade).collect()
        };
        let resident: u64 = active
            .iter()
            .map(|c| c.resident_bytes())
            .fold(0u64, u64::saturating_add);
        let util_pct = u8::try_from(
            reserved
                .max(resident)
                .saturating_mul(100)
                .checked_div(allowance)
                .unwrap_or(100)
                .min(100),
        )
        .unwrap_or(100);
        let previous_footprint = self
            .last_footprint
            .swap(actual_footprint_bytes, Ordering::AcqRel);
        let reclaim_improved = previous_footprint == 0
            || actual_footprint_bytes == 0
            || actual_footprint_bytes < previous_footprint;
        let level = self
            .ladder
            .evaluate(util_pct, os_pressure, reclaim_improved, now);
        if level >= PressureLevel::L1Caution {
            let target = match level {
                PressureLevel::L1Caution => allowance / 10,
                PressureLevel::L2Warning => allowance / 5,
                PressureLevel::L3Severe | PressureLevel::L4Critical => allowance / 3,
                PressureLevel::L0Normal => 0,
            };
            let _ = self.reclaim_bytes(target, level);
        }
        let tracked = reserved.max(resident);
        let untracked = actual_footprint_bytes.saturating_sub(tracked);
        let prev = self.baseline_untracked.load(Ordering::Acquire);
        if prev == 0 && untracked > 0 {
            self.baseline_untracked.store(untracked, Ordering::Release);
        }
        let leak_suspected = prev > 0 && untracked.saturating_sub(prev) >= 256 * 1024 * 1024;
        LedgerSnapshot {
            budget_bytes: allowance,
            reserved_total_bytes: reserved,
            resident_reported_bytes: resident,
            pressure: level,
            utilization_pct: util_pct,
            untracked_bytes: untracked,
            leak_suspected,
        }
    }

    fn try_claim(&self, class: ConsumerClass, bytes: u64, allowance: u64) -> bool {
        if bytes == 0 {
            return true;
        }
        let total = self.reserved_total();
        if total.saturating_add(bytes) > allowance {
            return false;
        }
        self.reserved[class.index()].fetch_add(bytes, Ordering::AcqRel);
        if self.reserved_total() > allowance {
            self.reserved[class.index()].fetch_sub(bytes, Ordering::AcqRel);
            return false;
        }
        true
    }
}

impl ResourcePort for MemoryLedger {
    fn reserve(
        &self,
        consumer: &'static str,
        bytes: u64,
        priority: Priority,
    ) -> HarnessResult<ResourceReservation> {
        let class = ConsumerClass::from_label(consumer);
        match self.reserve(class, bytes, priority) {
            Admission::Granted(res)
            | Admission::GrantedAfterReclaim {
                reservation: res, ..
            } => Ok(ResourceReservation::new(res.bytes, move |_| drop(res))),
            Admission::Denied { shortfall, .. } => Err(HarnessError::BudgetExceeded {
                budget: format!("memory:{consumer}"),
                limit: self.total_allowance(),
                requested: self.total_allowance().saturating_add(shortfall),
            }),
        }
    }

    fn reserved_bytes(&self) -> u64 {
        self.reserved_total()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lattice_sys::MemoryFacts;

    struct FakeCache {
        held: AtomicU64,
        ledger_counter: Arc<AtomicU64>,
    }

    impl MemoryConsumer for FakeCache {
        fn name(&self) -> &'static str {
            "fake_bm25"
        }

        fn class(&self) -> ConsumerClass {
            ConsumerClass::LexicalIndex
        }

        fn resident_bytes(&self) -> u64 {
            self.held.load(Ordering::Acquire)
        }

        fn reclaimable_bytes(&self) -> u64 {
            self.held.load(Ordering::Acquire)
        }

        fn reclaim(&self, target_bytes: u64, _level: PressureLevel) -> u64 {
            let cur = self.held.load(Ordering::Acquire);
            let drop_bytes = cur.min(target_bytes);
            self.held.fetch_sub(drop_bytes, Ordering::AcqRel);
            self.ledger_counter.fetch_sub(drop_bytes, Ordering::AcqRel);
            drop_bytes
        }
    }

    #[test]
    fn ledger_reserves_reclaims_from_cheap_caches_and_releases_on_drop() {
        let facts = MemoryFacts {
            total: 8 * 1024 * 1024 * 1024,
            available: Some(6 * 1024 * 1024 * 1024),
            ..MemoryFacts::default()
        };
        let ledger = MemoryLedger::new(MemoryBudgetPlan::compute(&facts, 0));
        let allowance = ledger.total_allowance();
        let half = allowance / 2;
        let r1 = match ledger.reserve(ConsumerClass::ModelWeights, half, Priority::Interactive) {
            Admission::Granted(r) => r,
            _ => panic!("expected grant"),
        };
        assert_eq!(ledger.reserved_total(), half);
        assert!(matches!(
            ledger.reserve(ConsumerClass::KvCache, allowance, Priority::Interactive),
            Admission::Denied { .. }
        ));
        drop(r1);
        assert_eq!(ledger.reserved_total(), 0);
    }

    #[test]
    fn ledger_reclaims_registered_consumer_and_detects_untracked_leak() {
        let facts = MemoryFacts {
            total: 8 * 1024 * 1024 * 1024,
            available: Some(6 * 1024 * 1024 * 1024),
            ..MemoryFacts::default()
        };
        let ledger = MemoryLedger::new(MemoryBudgetPlan::compute(&facts, 0));
        let fake_counter = Arc::new(AtomicU64::new(200 * 1024 * 1024));
        let consumer: Arc<dyn MemoryConsumer> = Arc::new(FakeCache {
            held: AtomicU64::new(200 * 1024 * 1024),
            ledger_counter: Arc::clone(&fake_counter),
        });
        ledger.register(&consumer);
        let reclaimed = ledger.reclaim_bytes(100 * 1024 * 1024, PressureLevel::L1Caution);
        assert_eq!(reclaimed.claimed().ram, 100 * 1024 * 1024);
        assert!(reclaimed.confirmed().ram <= reclaimed.claimed().ram);

        let now = Instant::now();
        let s1 = ledger.reconcile(200 * 1024 * 1024, None, now);
        assert!(!s1.leak_suspected);
        let s2 = ledger.reconcile(600 * 1024 * 1024, None, now);
        assert!(s2.leak_suspected);
    }

    #[test]
    fn severe_pressure_escalates_only_when_the_measured_footprint_does_not_fall() {
        let facts = MemoryFacts {
            total: 8 * 1024 * 1024 * 1024,
            available: Some(6 * 1024 * 1024 * 1024),
            ..MemoryFacts::default()
        };
        let t0 = Instant::now();
        let later = t0 + std::time::Duration::from_secs(16);
        let full = || {
            let ledger = MemoryLedger::new(MemoryBudgetPlan::compute(&facts, 0));
            let all = ledger.reserve(
                ConsumerClass::ModelWeights,
                ledger.total_allowance(),
                Priority::Interactive,
            );
            assert!(matches!(all, Admission::Granted(_)));
            assert_eq!(
                ledger.reconcile(900, None, t0).pressure,
                PressureLevel::L3Severe
            );
            (ledger, all)
        };

        let (recovering, _held) = full();
        assert_eq!(
            recovering.reconcile(600, None, later).pressure,
            PressureLevel::L3Severe
        );
        let (stalled, _held) = full();
        assert_eq!(
            stalled.reconcile(900, None, later).pressure,
            PressureLevel::L4Critical
        );
        assert!(stalled.pressure_notice().is_some());
    }

    #[test]
    fn host_reconcile_measures_this_process() {
        let ledger = MemoryLedger::for_host();
        let snapshot = ledger.reconcile_host();
        assert!(snapshot.budget_bytes > 0);
        if lattice_sys::current_process_memory().is_some() {
            assert!(ledger.last_footprint.load(Ordering::Acquire) > 0);
        }
    }
}

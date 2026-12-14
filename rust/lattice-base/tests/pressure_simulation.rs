use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use lattice_base::resource::pressure::LadderConfig;
use lattice_base::resource::{
    Admission, ConsumerClass, MemoryBudgetPlan, MemoryConsumer, MemoryLedger, PressureLevel,
};
use lattice_harness_api::exec::Priority;
use lattice_sys::{MemoryFacts, MemoryPressure as OsMemoryPressure};

struct SimulatedConsumer {
    name: &'static str,
    class: ConsumerClass,
    resident: AtomicU64,
    reclaim_log: Arc<Mutex<Vec<(ConsumerClass, PressureLevel, u64)>>>,
}

impl SimulatedConsumer {
    fn new(
        name: &'static str,
        class: ConsumerClass,
        initial_bytes: u64,
        reclaim_log: Arc<Mutex<Vec<(ConsumerClass, PressureLevel, u64)>>>,
    ) -> Self {
        Self {
            name,
            class,
            resident: AtomicU64::new(initial_bytes),
            reclaim_log,
        }
    }

    fn bytes(&self) -> u64 {
        self.resident.load(Ordering::Acquire)
    }
}

impl MemoryConsumer for SimulatedConsumer {
    fn name(&self) -> &'static str {
        self.name
    }

    fn class(&self) -> ConsumerClass {
        self.class
    }

    fn resident_bytes(&self) -> u64 {
        self.resident.load(Ordering::Acquire)
    }

    fn reclaimable_bytes(&self) -> u64 {
        self.resident.load(Ordering::Acquire)
    }

    fn reclaim(&self, target_bytes: u64, level: PressureLevel) -> u64 {
        if level < PressureLevel::L1Caution || target_bytes == 0 {
            return 0;
        }
        let current = self.resident.load(Ordering::Acquire);
        let freed = current.min(target_bytes);
        self.resident.fetch_sub(freed, Ordering::AcqRel);
        if freed > 0 {
            self.reclaim_log
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .push((self.class, level, freed));
        }
        freed
    }
}

#[test]
fn pressure_ladder_reclaims_cheap_first_pauses_background_and_recovers() {
    let facts = MemoryFacts {
        total: 8 * 1024 * 1024 * 1024,
        available: Some(6 * 1024 * 1024 * 1024),
        ..MemoryFacts::default()
    };
    let plan = MemoryBudgetPlan::compute(&facts, 0);
    let ledger = MemoryLedger::with_ladder_config(
        plan,
        LadderConfig {
            min_dwell: Duration::from_secs(5),
            ..LadderConfig::default()
        },
    );
    let allowance = ledger.total_allowance();
    let log = Arc::new(Mutex::new(Vec::new()));

    let render = Arc::new(SimulatedConsumer::new(
        "render_cache",
        ConsumerClass::RenderBuffers,
        allowance / 12,
        Arc::clone(&log),
    ));
    let bm25 = Arc::new(SimulatedConsumer::new(
        "bm25_sidecar",
        ConsumerClass::LexicalIndex,
        allowance / 8,
        Arc::clone(&log),
    ));
    let hnsw = Arc::new(SimulatedConsumer::new(
        "hnsw_index",
        ConsumerClass::VectorIndex,
        allowance / 6,
        Arc::clone(&log),
    ));
    let sqlite = Arc::new(SimulatedConsumer::new(
        "sqlite_pool",
        ConsumerClass::SqliteCache,
        allowance / 8,
        Arc::clone(&log),
    ));
    let kv = Arc::new(SimulatedConsumer::new(
        "kv_slots",
        ConsumerClass::KvCache,
        allowance / 4,
        Arc::clone(&log),
    ));

    for consumer in [
        render.clone() as Arc<dyn MemoryConsumer>,
        bm25.clone() as Arc<dyn MemoryConsumer>,
        hnsw.clone() as Arc<dyn MemoryConsumer>,
        sqlite.clone() as Arc<dyn MemoryConsumer>,
        kv.clone() as Arc<dyn MemoryConsumer>,
    ] {
        ledger.register(&consumer);
    }

    let t0 = Instant::now();
    let s0 = ledger.reconcile(allowance / 2, None, t0);
    assert_eq!(s0.pressure, PressureLevel::L0Normal);
    assert!(!ledger.background_paused());
    assert!(ledger.pressure_notice().is_none());

    let s1 = ledger.reconcile(allowance / 2, Some(OsMemoryPressure::Warning), t0);
    assert_eq!(s1.pressure, PressureLevel::L1Caution);
    assert!(!ledger.background_paused());
    {
        let entries = log.lock().unwrap();
        assert!(!entries.is_empty());
        assert_eq!(entries[0].0, ConsumerClass::RenderBuffers);
    }
    assert_eq!(render.bytes(), 0);
    assert!(kv.bytes() > 0);

    let t1 = t0 + Duration::from_secs(1);
    let s3 = ledger.reconcile(allowance, Some(OsMemoryPressure::Critical), t1);
    assert_eq!(s3.pressure, PressureLevel::L3Severe);
    assert!(ledger.background_paused());
    let l3_notice = ledger.pressure_notice().expect("l3 notice");
    assert_eq!(l3_notice.key, "memory.pressure.l3");
    assert!(!l3_notice.en.is_empty() && !l3_notice.ko.is_empty());

    assert!(matches!(
        ledger.reserve(ConsumerClass::IngestBuffers, 1024 * 1024, Priority::Background),
        Admission::Denied { suggestion, .. } if suggestion.key == "ledger.denied.l3_background"
    ));

    let interactive = ledger.reserve(
        ConsumerClass::KvCache,
        64 * 1024 * 1024,
        Priority::Interactive,
    );
    assert!(matches!(
        interactive,
        Admission::Granted(_) | Admission::GrantedAfterReclaim { .. }
    ));

    let t2 = t1 + Duration::from_secs(6);
    let s4 = ledger.reconcile(allowance, Some(OsMemoryPressure::Critical), t2);
    assert_eq!(s4.pressure, PressureLevel::L4Critical);
    assert!(ledger.background_paused());
    let l4_notice = ledger.pressure_notice().expect("l4 notice");
    assert_eq!(l4_notice.key, "memory.pressure.l4");
    assert!(matches!(
        ledger.reserve(ConsumerClass::IngestBuffers, 1024 * 1024, Priority::Background),
        Admission::Denied { suggestion, .. } if suggestion.key == "ledger.denied.l4_background"
    ));

    drop(interactive);
    let t3 = t2 + Duration::from_secs(2);
    let s_dwell = ledger.reconcile(allowance / 10, None, t3);
    assert_eq!(s_dwell.pressure, PressureLevel::L4Critical);

    let t4 = t2 + Duration::from_secs(6);
    let s_recovered = ledger.reconcile(allowance / 10, None, t4);
    assert_eq!(s_recovered.pressure, PressureLevel::L0Normal);
    assert!(!ledger.background_paused());
    assert!(ledger.pressure_notice().is_none());
    assert!(matches!(
        ledger.reserve(
            ConsumerClass::IngestBuffers,
            1024 * 1024,
            Priority::Background
        ),
        Admission::Granted(_)
    ));

    let _ = (bm25.bytes(), hnsw.bytes(), sqlite.bytes());
}

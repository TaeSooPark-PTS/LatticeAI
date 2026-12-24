use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

use lattice_base::resource::{
    grid_wait, ConsumerClass, EcoScheduler, LedgerSnapshot, MemoryConsumer, MemoryLedger,
    PressureLevel,
};
use lattice_base::store::Store;
use tokio::task::JoinHandle;

pub const RECONCILE_INTERVAL: Duration = Duration::from_secs(30);
/// How often the memory is read while it is short.
pub const PRESSED_INTERVAL: Duration = Duration::from_secs(5);

pub struct SqliteStoreConsumer {
    store: Arc<Store>,
}

impl SqliteStoreConsumer {
    pub fn new(store: Arc<Store>) -> Self {
        Self { store }
    }
}

impl MemoryConsumer for SqliteStoreConsumer {
    fn name(&self) -> &'static str {
        "sqlite_store_pool"
    }

    fn class(&self) -> ConsumerClass {
        ConsumerClass::SqliteCache
    }

    fn resident_bytes(&self) -> u64 {
        self.store.sqlite_cache_budget_bytes()
    }

    fn reclaimable_bytes(&self) -> u64 {
        self.resident_bytes()
    }

    fn reclaim(&self, target: u64, level: PressureLevel) -> u64 {
        if level < PressureLevel::L1Caution || target == 0 {
            return 0;
        }
        let before = measured_bytes();
        if self.store.shrink_idle_memory() == 0 {
            return 0;
        }
        match (before, measured_bytes()) {
            (Some(before), Some(after)) => before.saturating_sub(after),
            _ => 0,
        }
    }
}

fn measured_bytes() -> Option<u64> {
    lattice_sys::current_process_memory().map(|sample| sample.bytes)
}

pub struct MemoryMonitor {
    ledger: Arc<MemoryLedger>,
    latest: Mutex<Option<LedgerSnapshot>>,
    task: Mutex<Option<JoinHandle<()>>>,
}

impl MemoryMonitor {
    pub fn new(ledger: Arc<MemoryLedger>) -> Arc<Self> {
        Arc::new(Self {
            ledger,
            latest: Mutex::new(None),
            task: Mutex::new(None),
        })
    }

    pub fn tick(&self) -> LedgerSnapshot {
        let snapshot = self.ledger.reconcile_host();
        *lock(&self.latest) = Some(snapshot.clone());
        snapshot
    }

    pub fn latest(&self) -> LedgerSnapshot {
        let cached = lock(&self.latest).clone();
        cached.unwrap_or_else(|| self.tick())
    }

    pub fn is_running(&self) -> bool {
        lock(&self.task)
            .as_ref()
            .is_some_and(|handle| !handle.is_finished())
    }

    /// Reads the memory every `calm`, and every [`PRESSED_INTERVAL`] while it is short. A notice
    /// from the system is answered at once.
    pub fn start(self: &Arc<Self>, calm: Duration) {
        let mut task = lock(&self.task);
        if task.as_ref().is_some_and(|handle| !handle.is_finished()) {
            return;
        }
        let weak = Arc::downgrade(self);
        *task = Some(lattice_base::resource::tasks::spawn_service(
            "harness.memory_monitor",
            lattice_base::resource::WorkClass::Background,
            run(weak, calm),
        ));
    }

    pub fn stop(&self) {
        if let Some(handle) = lock(&self.task).take() {
            handle.abort();
        }
    }
}

impl Drop for MemoryMonitor {
    fn drop(&mut self) {
        self.stop();
    }
}

async fn run(monitor: Weak<MemoryMonitor>, calm: Duration) {
    let eco = EcoScheduler::process();
    let mut notices = eco.memory_notices();
    loop {
        let Some(strong) = monitor.upgrade() else {
            return;
        };
        let Ok(level) = tokio::task::spawn_blocking(move || strong.tick().pressure).await else {
            return;
        };
        eco.observe_pressure(level);
        let rest = if level >= PressureLevel::L1Caution {
            calm.min(PRESSED_INTERVAL)
        } else {
            calm
        };
        tokio::select! {
            () = grid_wait(rest) => {}
            changed = notices.changed() => {
                if changed.is_err() {
                    return;
                }
            }
        }
    }
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

#[cfg(test)]
mod tests {
    use super::*;
    use lattice_base::resource::MemoryBudgetPlan;

    fn store() -> (tempfile::TempDir, Arc<Store>) {
        let dir = tempfile::tempdir().unwrap();
        let store =
            Arc::new(Store::open_with_sizes(&dir.path().join("graph.sqlite3"), 2, 1).unwrap());
        (dir, store)
    }

    #[test]
    fn sqlite_consumer_reports_the_pool_cache_budget_and_reclaims_only_under_pressure() {
        let (_dir, store) = store();
        let consumer = SqliteStoreConsumer::new(Arc::clone(&store));
        assert_eq!(consumer.class(), ConsumerClass::SqliteCache);
        assert_eq!(consumer.resident_bytes(), store.sqlite_cache_budget_bytes());
        assert_eq!(consumer.resident_bytes(), 3 * 16 * 1024 * 1024);
        assert_eq!(consumer.reclaim(1 << 20, PressureLevel::L0Normal), 0);
        assert_eq!(consumer.reclaim(0, PressureLevel::L2Warning), 0);
        let _ = consumer.reclaim(1 << 20, PressureLevel::L1Caution);
    }

    #[test]
    fn ledger_counts_a_registered_sqlite_pool() {
        let (_dir, store) = store();
        let ledger = Arc::new(MemoryLedger::new(MemoryBudgetPlan::from_host()));
        let consumer: Arc<dyn MemoryConsumer> =
            Arc::new(SqliteStoreConsumer::new(Arc::clone(&store)));
        ledger.register(&consumer);
        let monitor = MemoryMonitor::new(Arc::clone(&ledger));
        assert_eq!(
            monitor.latest().resident_reported_bytes,
            store.sqlite_cache_budget_bytes()
        );
        drop(consumer);
        assert_eq!(monitor.tick().resident_reported_bytes, 0);
    }

    #[tokio::test]
    async fn monitor_reconciles_on_its_own_and_stops() {
        let ledger = Arc::new(MemoryLedger::new(MemoryBudgetPlan::from_host()));
        let monitor = MemoryMonitor::new(ledger);
        monitor.start(Duration::from_millis(10));
        monitor.start(Duration::from_millis(10));
        assert!(monitor.is_running());
        let mut reconciled = false;
        for _ in 0..200 {
            if lock(&monitor.latest).is_some() {
                reconciled = true;
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert!(reconciled);
        monitor.stop();
        assert!(!monitor.is_running());
    }
}

use std::collections::BTreeSet;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Instant;

use crate::resource::class::WorkClass;
use crate::runtime::lock;
use lattice_sys::CpuTopology;
use serde::{Deserialize, Serialize};
use tokio::sync::Notify;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ThreadPlan {
    pub interactive_workers: usize,
    pub blocking_io_max: usize,
    pub cpu_heavy_idle: usize,
    pub cpu_heavy_during_decode: usize,
    /// Background jobs at the same time, a quarter of the processors.
    pub cpu_background: usize,
    pub onnx_intra_idle: usize,
    pub onnx_intra_during_decode: usize,
    pub onnx_inter: usize,
    pub engine_threads: usize,
}

/// Class, deadline (none sorts last) and arrival of a waiting job.
type Turn = (WorkClass, bool, Option<Instant>, u64);

#[derive(Debug, Default)]
struct Permits {
    active: [usize; WorkClass::COUNT],
    waiting: BTreeSet<Turn>,
    arrivals: u64,
}

impl Permits {
    fn total(&self) -> usize {
        self.active.iter().sum()
    }
}

pub struct CpuGovernor {
    plan: ThreadPlan,
    active_interactive_decodes: AtomicU32,
    saving: AtomicBool,
    permits: Mutex<Permits>,
    active_cpu_tasks_atomic: AtomicUsize,
    cpu_waiters: Notify,
}

impl CpuGovernor {
    pub fn process() -> &'static Arc<Self> {
        static PROCESS: OnceLock<Arc<CpuGovernor>> = OnceLock::new();
        PROCESS.get_or_init(|| Arc::new(Self::for_host()))
    }

    pub fn from_topology(cpu: CpuTopology) -> Self {
        let p_cores = usize::from(if cpu.performance_cores > 0 {
            cpu.performance_cores
        } else {
            cpu.logical.max(1)
        });
        let interactive_workers = p_cores.clamp(2, 8);
        let cpu_heavy_idle = p_cores.max(1);
        let cpu_heavy_during_decode = 1;
        let cpu_background = (usize::from(cpu.logical) / 4).clamp(1, 6);
        let onnx_intra_idle = p_cores.max(1);
        let onnx_intra_during_decode = p_cores.clamp(1, 2);
        Self {
            plan: ThreadPlan {
                interactive_workers,
                blocking_io_max: 64,
                cpu_heavy_idle,
                cpu_heavy_during_decode,
                cpu_background,
                onnx_intra_idle,
                onnx_intra_during_decode,
                onnx_inter: 1,
                engine_threads: p_cores,
            },
            active_interactive_decodes: AtomicU32::new(0),
            saving: AtomicBool::new(false),
            permits: Mutex::new(Permits::default()),
            active_cpu_tasks_atomic: AtomicUsize::new(0),
            cpu_waiters: Notify::new(),
        }
    }

    pub fn for_host() -> Self {
        Self::from_topology(lattice_sys::detect().cpu)
    }

    pub fn plan(&self) -> ThreadPlan {
        self.plan
    }

    pub fn begin_interactive_decode(&self) -> DecodeGuard<'_> {
        self.active_interactive_decodes
            .fetch_add(1, Ordering::AcqRel);
        DecodeGuard { governor: self }
    }

    pub fn is_decoding_interactive(&self) -> bool {
        self.active_interactive_decodes.load(Ordering::Acquire) > 0
    }

    pub fn current_cpu_heavy_limit(&self) -> usize {
        if self.is_decoding_interactive() {
            self.plan.cpu_heavy_during_decode
        } else {
            self.plan.cpu_heavy_idle
        }
    }

    pub fn active_cpu_heavy_tasks(&self) -> usize {
        self.active_cpu_tasks_atomic.load(Ordering::Acquire)
    }

    /// Runs fewer jobs side by side while the computer saves energy.
    pub fn set_saving(&self, saving: bool) {
        if self.saving.swap(saving, Ordering::AcqRel) && !saving {
            self.cpu_waiters.notify_waiters();
        }
    }

    /// Jobs of `class` and of less urgent classes that may run together.
    pub fn class_limit(&self, class: WorkClass) -> usize {
        let decoding = self.is_decoding_interactive();
        let saving = self.saving.load(Ordering::Acquire);
        let whole = self.plan.cpu_heavy_idle;
        match class {
            WorkClass::Safety | WorkClass::Realtime => usize::MAX,
            WorkClass::Interactive if decoding => whole.min(2),
            WorkClass::Interactive => whole,
            WorkClass::Foreground if decoding => self.plan.cpu_heavy_during_decode,
            WorkClass::Foreground if saving => whole.min(2),
            WorkClass::Foreground => whole.min(4),
            WorkClass::Background if decoding || saving => 1,
            WorkClass::Background => self.plan.cpu_background.min(whole),
            WorkClass::Maintenance | WorkClass::Speculative => 1,
        }
    }

    fn admits(&self, class: WorkClass, permits: &Permits) -> bool {
        if class <= WorkClass::Realtime {
            return true;
        }
        let running: usize = match class {
            WorkClass::Interactive => permits.active[class.rank()],
            _ => permits.active[class.rank()..].iter().sum(),
        };
        let behind_an_answer: usize = permits.active[WorkClass::Foreground.rank()..].iter().sum();
        permits.total() < self.plan.cpu_heavy_idle
            && running < self.class_limit(class)
            && (class == WorkClass::Interactive
                || !self.is_decoding_interactive()
                || behind_an_answer < self.plan.cpu_heavy_during_decode)
    }

    /// Waits for processor time. The most urgent class goes first, then the nearest deadline,
    /// then the earliest arrival.
    pub async fn acquire_cpu_permit(
        self: &Arc<Self>,
        class: WorkClass,
        deadline: Option<Instant>,
    ) -> OwnedCpuPermit {
        let place = {
            let mut permits = lock(&self.permits);
            permits.arrivals = permits.arrivals.wrapping_add(1);
            let turn = (class, deadline.is_none(), deadline, permits.arrivals);
            permits.waiting.insert(turn);
            WaitingPlace {
                governor: self,
                turn,
            }
        };
        loop {
            let notified = self.cpu_waiters.notified();
            {
                let mut permits = lock(&self.permits);
                let first = permits
                    .waiting
                    .iter()
                    .find(|(waiting, ..)| self.admits(*waiting, &permits));
                if first == Some(&place.turn) {
                    permits.active[class.rank()] += 1;
                    self.active_cpu_tasks_atomic
                        .store(permits.total(), Ordering::Release);
                    break;
                }
            }
            notified.await;
        }
        drop(place);
        OwnedCpuPermit {
            governor: Arc::clone(self),
            class,
        }
    }

    pub fn current_onnx_intra_threads(&self) -> usize {
        if self.is_decoding_interactive() {
            self.plan.onnx_intra_during_decode
        } else {
            self.plan.onnx_intra_idle
        }
    }

    pub fn prefetch_allowed(&self) -> bool {
        !self.is_decoding_interactive()
    }

    pub fn apply_class_qos(class: WorkClass) -> bool {
        lattice_sys::set_current_thread_qos(class.thread_qos())
    }

    pub fn apply_utility_qos() -> bool {
        lattice_sys::set_current_thread_qos(lattice_sys::ThreadQos::Utility)
    }

    pub fn apply_interactive_qos() -> bool {
        lattice_sys::set_current_thread_qos(lattice_sys::ThreadQos::UserInitiated)
    }
}

pub struct DecodeGuard<'a> {
    governor: &'a CpuGovernor,
}

impl Drop for DecodeGuard<'_> {
    fn drop(&mut self) {
        let prev = self
            .governor
            .active_interactive_decodes
            .fetch_sub(1, Ordering::AcqRel);
        if prev <= 1 {
            self.governor.cpu_waiters.notify_waiters();
        }
    }
}

/// A place in the queue. Leaving it lets the next job look again.
struct WaitingPlace<'a> {
    governor: &'a CpuGovernor,
    turn: Turn,
}

impl Drop for WaitingPlace<'_> {
    fn drop(&mut self) {
        lock(&self.governor.permits).waiting.remove(&self.turn);
        self.governor.cpu_waiters.notify_waiters();
    }
}

pub struct OwnedCpuPermit {
    governor: Arc<CpuGovernor>,
    class: WorkClass,
}

impl Drop for OwnedCpuPermit {
    fn drop(&mut self) {
        {
            let mut permits = lock(&self.governor.permits);
            let active = &mut permits.active[self.class.rank()];
            *active = active.saturating_sub(1);
            self.governor
                .active_cpu_tasks_atomic
                .store(permits.total(), Ordering::Release);
        }
        self.governor.cpu_waiters.notify_waiters();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cpu_governor_throttles_background_threads_during_interactive_decode() {
        let gov = CpuGovernor::from_topology(CpuTopology {
            performance_cores: 6,
            efficiency_cores: 4,
            logical: 10,
        });
        assert_eq!(gov.current_cpu_heavy_limit(), 6);
        assert_eq!(gov.current_onnx_intra_threads(), 6);
        assert!(gov.prefetch_allowed());
        {
            let _guard = gov.begin_interactive_decode();
            assert_eq!(gov.current_cpu_heavy_limit(), 1);
            assert_eq!(gov.current_onnx_intra_threads(), 2);
            assert!(!gov.prefetch_allowed());
        }
        assert_eq!(gov.current_cpu_heavy_limit(), 6);
        assert!(gov.prefetch_allowed());
    }

    #[tokio::test]
    async fn cpu_permits_throttle_to_one_during_decode_and_resume_on_drop() {
        let gov = Arc::new(CpuGovernor::from_topology(CpuTopology {
            performance_cores: 4,
            efficiency_cores: 4,
            logical: 8,
        }));
        let decode_guard = gov.begin_interactive_decode();
        let first = gov.acquire_cpu_permit(WorkClass::Foreground, None).await;
        assert_eq!(gov.active_cpu_heavy_tasks(), 1);

        let gov_wait = Arc::clone(&gov);
        let second = tokio::spawn(async move {
            gov_wait
                .acquire_cpu_permit(WorkClass::Foreground, None)
                .await
        });
        tokio::task::yield_now().await;
        assert!(!second.is_finished());

        drop(decode_guard);
        let second_permit = tokio::time::timeout(std::time::Duration::from_secs(2), second)
            .await
            .expect("waiting cpu task must wake when interactive decode ends")
            .unwrap();
        assert_eq!(gov.active_cpu_heavy_tasks(), 2);
        drop(first);
        drop(second_permit);
        assert_eq!(gov.active_cpu_heavy_tasks(), 0);
    }

    fn governor() -> Arc<CpuGovernor> {
        Arc::new(CpuGovernor::from_topology(CpuTopology {
            performance_cores: 8,
            efficiency_cores: 4,
            logical: 12,
        }))
    }

    #[test]
    fn each_class_has_its_share_and_saving_energy_makes_it_smaller() {
        let gov = governor();
        let limits = |gov: &CpuGovernor| {
            [
                WorkClass::Interactive,
                WorkClass::Foreground,
                WorkClass::Background,
                WorkClass::Maintenance,
            ]
            .map(|class| gov.class_limit(class))
        };
        assert_eq!(limits(&gov), [8, 4, 3, 1]);
        gov.set_saving(true);
        assert_eq!(limits(&gov), [8, 2, 1, 1]);
        gov.set_saving(false);
        let _decode = gov.begin_interactive_decode();
        assert_eq!(limits(&gov), [2, 1, 1, 1]);
    }

    #[tokio::test]
    async fn background_jobs_leave_room_for_someone_who_waits() {
        let gov = governor();
        let mut held = Vec::new();
        for _ in 0..3 {
            held.push(gov.acquire_cpu_permit(WorkClass::Background, None).await);
        }
        let fourth = Arc::clone(&gov);
        let fourth =
            tokio::spawn(
                async move { fourth.acquire_cpu_permit(WorkClass::Background, None).await },
            );
        tokio::task::yield_now().await;
        assert!(!fourth.is_finished());
        let answer = tokio::time::timeout(
            std::time::Duration::from_secs(2),
            gov.acquire_cpu_permit(WorkClass::Interactive, None),
        )
        .await
        .expect("interactive work must pass waiting background work");
        drop(answer);
        fourth.abort();
        assert!(fourth.await.is_err());
        assert!(lock(&gov.permits).waiting.is_empty());
        drop(held);
        assert_eq!(gov.active_cpu_heavy_tasks(), 0);
    }

    #[tokio::test]
    async fn the_nearest_deadline_of_a_class_goes_first() {
        let gov = governor();
        let decode = gov.begin_interactive_decode();
        let held = gov.acquire_cpu_permit(WorkClass::Foreground, None).await;
        let order = Arc::new(Mutex::new(Vec::new()));
        let now = Instant::now();
        let later = |seconds| Some(now + std::time::Duration::from_secs(seconds));
        let mut jobs = Vec::new();
        for (name, class, deadline) in [
            ("background", WorkClass::Background, later(1)),
            ("none", WorkClass::Foreground, None),
            ("late", WorkClass::Foreground, later(60)),
            ("soon", WorkClass::Foreground, later(5)),
        ] {
            let (gov, order) = (Arc::clone(&gov), Arc::clone(&order));
            jobs.push(tokio::spawn(async move {
                let _permit = gov.acquire_cpu_permit(class, deadline).await;
                lock(&order).push(name);
            }));
            tokio::task::yield_now().await;
        }
        drop(held);
        for job in jobs {
            tokio::time::timeout(std::time::Duration::from_secs(5), job)
                .await
                .expect("every job gets its turn")
                .unwrap();
        }
        drop(decode);
        assert_eq!(*lock(&order), ["soon", "late", "none", "background"]);
    }
}

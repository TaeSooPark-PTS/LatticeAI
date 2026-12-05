use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use lattice_base::runtime::lock;
use lattice_sys::CpuTopology;
use serde::{Deserialize, Serialize};
use tokio::sync::Notify;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ThreadPlan {
    pub interactive_workers: usize,
    pub blocking_io_max: usize,
    pub cpu_heavy_idle: usize,
    pub cpu_heavy_during_decode: usize,
    pub onnx_intra_idle: usize,
    pub onnx_intra_during_decode: usize,
    pub onnx_inter: usize,
    pub engine_threads: usize,
}

pub struct CpuGovernor {
    plan: ThreadPlan,
    active_interactive_decodes: AtomicU32,
    active_cpu_tasks: Mutex<usize>,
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
        let onnx_intra_idle = p_cores.max(1);
        let onnx_intra_during_decode = p_cores.clamp(1, 2);
        Self {
            plan: ThreadPlan {
                interactive_workers,
                blocking_io_max: 64,
                cpu_heavy_idle,
                cpu_heavy_during_decode,
                onnx_intra_idle,
                onnx_intra_during_decode,
                onnx_inter: 1,
                engine_threads: p_cores,
            },
            active_interactive_decodes: AtomicU32::new(0),
            active_cpu_tasks: Mutex::new(0),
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

    pub async fn acquire_cpu_permit(self: &Arc<Self>) -> OwnedCpuPermit {
        loop {
            let notified = self.cpu_waiters.notified();
            {
                let mut active = lock(&self.active_cpu_tasks);
                if *active < self.current_cpu_heavy_limit() {
                    *active += 1;
                    self.active_cpu_tasks_atomic
                        .store(*active, Ordering::Release);
                    return OwnedCpuPermit {
                        governor: Arc::clone(self),
                    };
                }
            }
            notified.await;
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

    pub fn apply_background_qos() -> bool {
        lattice_sys::set_current_thread_qos(lattice_sys::ThreadQos::Background)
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

pub struct OwnedCpuPermit {
    governor: Arc<CpuGovernor>,
}

impl Drop for OwnedCpuPermit {
    fn drop(&mut self) {
        {
            let mut active = lock(&self.governor.active_cpu_tasks);
            *active = active.saturating_sub(1);
            self.governor
                .active_cpu_tasks_atomic
                .store(*active, Ordering::Release);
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
        let first = gov.acquire_cpu_permit().await;
        assert_eq!(gov.active_cpu_heavy_tasks(), 1);

        let gov_wait = Arc::clone(&gov);
        let second = tokio::spawn(async move { gov_wait.acquire_cpu_permit().await });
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
}

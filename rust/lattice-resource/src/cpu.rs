use std::sync::atomic::{AtomicU32, Ordering};

use lattice_sys::CpuTopology;
use serde::{Deserialize, Serialize};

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
}

impl CpuGovernor {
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

    pub fn apply_interactive_qos() -> bool {
        lattice_sys::set_current_thread_qos(lattice_sys::ThreadQos::UserInitiated)
    }
}

pub struct DecodeGuard<'a> {
    governor: &'a CpuGovernor,
}

impl Drop for DecodeGuard<'_> {
    fn drop(&mut self) {
        self.governor
            .active_interactive_decodes
            .fetch_sub(1, Ordering::AcqRel);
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
}

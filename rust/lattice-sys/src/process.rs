mod sample;
pub use sample::{current_process_memory, MemoryMetric, ProcessMemorySample};

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProcessFootprint {
    pub physical_bytes: u64,
    pub resident_bytes: u64,
    pub peak_physical_bytes: u64,
    pub pageins: u64,
}

#[cfg(target_os = "macos")]
pub fn process_footprint(pid: u32) -> Option<ProcessFootprint> {
    let pid = i32::try_from(pid).ok().filter(|pid| *pid > 0)?;
    let mut stats = std::mem::MaybeUninit::<libc::rusage_info_v4>::zeroed();
    // SAFETY: `stats` is a zeroed `rusage_info_v4` and RUSAGE_INFO_V4 tells the kernel to write exactly that layout.
    let result =
        unsafe { libc::proc_pid_rusage(pid, libc::RUSAGE_INFO_V4, stats.as_mut_ptr().cast()) };
    if result != 0 {
        return None;
    }
    // SAFETY: `proc_pid_rusage` returned 0, so the kernel filled the v4 struct (which also started zeroed).
    let stats = unsafe { stats.assume_init() };
    Some(ProcessFootprint {
        physical_bytes: stats.ri_phys_footprint,
        resident_bytes: stats.ri_resident_size,
        peak_physical_bytes: stats
            .ri_lifetime_max_phys_footprint
            .max(stats.ri_phys_footprint),
        pageins: stats.ri_pageins,
    })
}

#[cfg(not(target_os = "macos"))]
pub fn process_footprint(_: u32) -> Option<ProcessFootprint> {
    None
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::*;

    #[test]
    fn current_process_has_a_physical_footprint() {
        let own = process_footprint(std::process::id()).unwrap();
        assert!(own.physical_bytes > 0);
        assert!(own.peak_physical_bytes >= own.physical_bytes);
        assert!(process_footprint(0).is_none());
        assert!(process_footprint(u32::MAX).is_none());
    }
}

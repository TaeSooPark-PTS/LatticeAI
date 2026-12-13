use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MemoryMetric {
    MacosPhysFootprint,
    LinuxPss,
    WindowsPrivateCommit,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProcessMemorySample {
    pub metric: MemoryMetric,
    pub bytes: u64,
    pub resident_bytes: u64,
    pub unique_resident_bytes: Option<u64>,
    pub cgroup_current_bytes: Option<u64>,
}

#[cfg(target_os = "macos")]
pub fn current_process_memory() -> Option<ProcessMemorySample> {
    let footprint = super::process_footprint(std::process::id())?;
    Some(ProcessMemorySample {
        metric: MemoryMetric::MacosPhysFootprint,
        bytes: footprint.physical_bytes,
        resident_bytes: footprint.resident_bytes,
        unique_resident_bytes: None,
        cgroup_current_bytes: None,
    })
}

#[cfg(any(target_os = "linux", test))]
fn from_smaps(text: &str) -> Option<ProcessMemorySample> {
    let bytes = |field: &str| {
        let mut values = text
            .lines()
            .find_map(|line| line.strip_prefix(field))?
            .split_whitespace();
        let value = values.next()?.parse::<u64>().ok()?;
        (values.next() == Some("kB") && values.next().is_none()).then(|| value.checked_mul(1024))?
    };
    Some(ProcessMemorySample {
        metric: MemoryMetric::LinuxPss,
        bytes: bytes("Pss:")?,
        resident_bytes: bytes("Rss:")?,
        unique_resident_bytes: bytes("Private_Clean:")?
            .checked_add(bytes("Private_Dirty:")?)
            .and_then(|n| n.checked_add(bytes("Private_Hugetlb:").unwrap_or(0))),
        cgroup_current_bytes: None,
    })
}

#[cfg(target_os = "linux")]
fn cgroup_current() -> Option<u64> {
    let membership = std::fs::read_to_string("/proc/self/cgroup").ok()?;
    let relative = membership
        .lines()
        .find_map(|row| row.strip_prefix("0::/"))?;
    let root = std::path::Path::new("/sys/fs/cgroup");
    let relative = std::path::Path::new(relative);
    let conventional = relative
        .components()
        .all(|part| matches!(part, std::path::Component::Normal(_)));
    let pid = std::process::id().to_string();
    [
        conventional.then(|| root.join(relative)),
        Some(root.to_owned()),
    ]
    .into_iter()
    .flatten()
    .find_map(|group| {
        let processes = std::fs::read_to_string(group.join("cgroup.procs")).ok()?;
        if !processes.lines().any(|entry| entry == pid) {
            return None;
        }
        std::fs::read_to_string(group.join("memory.current"))
            .ok()?
            .trim()
            .parse()
            .ok()
    })
}

#[cfg(target_os = "linux")]
pub fn current_process_memory() -> Option<ProcessMemorySample> {
    let text = std::fs::read_to_string("/proc/self/smaps_rollup").ok()?;
    let mut sample = from_smaps(&text)?;
    sample.cgroup_current_bytes = cgroup_current();
    Some(sample)
}

#[cfg(windows)]
pub fn current_process_memory() -> Option<ProcessMemorySample> {
    use windows_sys::Win32::System::ProcessStatus::{
        K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS_EX,
    };
    use windows_sys::Win32::System::Threading::GetCurrentProcess;
    let cb = u32::try_from(std::mem::size_of::<PROCESS_MEMORY_COUNTERS_EX>()).ok()?;
    let mut counters = PROCESS_MEMORY_COUNTERS_EX {
        cb,
        ..Default::default()
    };
    // SAFETY: `counters` is a live PROCESS_MEMORY_COUNTERS_EX whose size is passed as `cb`; the pseudo-handle from GetCurrentProcess needs no closing.
    let read =
        unsafe { K32GetProcessMemoryInfo(GetCurrentProcess(), (&raw mut counters).cast(), cb) };
    (read != 0).then_some(ProcessMemorySample {
        metric: MemoryMetric::WindowsPrivateCommit,
        bytes: counters.PrivateUsage as u64,
        resident_bytes: counters.WorkingSetSize as u64,
        unique_resident_bytes: None,
        cgroup_current_bytes: None,
    })
}

#[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
pub fn current_process_memory() -> Option<ProcessMemorySample> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn proportional_and_private_pages_are_distinguished_and_checked() {
        let input = "Rss: 40 kB\nPss_Anon: 9 kB\nPss: 20 kB\nPrivate_Clean: 2 kB\nPrivate_Dirty: 7 kB\nPrivate_Hugetlb: 3 kB";
        let sample = from_smaps(input).unwrap();
        assert_eq!(sample.bytes, 20 * 1024);
        assert_eq!(sample.resident_bytes, 40 * 1024);
        assert_eq!(sample.unique_resident_bytes, Some(12 * 1024));
        assert!(from_smaps(&input.replace("20 kB", "20 MB")).is_none());
        assert!(from_smaps(&input.replace("20 kB", "18446744073709551615 kB")).is_none());
    }

    #[test]
    #[cfg(any(target_os = "macos", target_os = "linux", windows))]
    fn reads_nonzero_current_process_counters() {
        let sample = current_process_memory().unwrap();
        assert!(sample.bytes > 0);
        assert!(sample.resident_bytes > 0);
    }
}

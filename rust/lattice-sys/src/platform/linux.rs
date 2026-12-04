use crate::facts::{CpuTicks, CpuTopology, IsaFeatures, MemoryFacts, OsInfo, PowerFacts};
use crate::parse;

pub fn memory() -> MemoryFacts {
    let meminfo = std::fs::read_to_string("/proc/meminfo").unwrap_or_default();
    let info = parse::meminfo(&meminfo);
    let container_limit = std::fs::read_to_string("/sys/fs/cgroup/memory.max")
        .ok()
        .and_then(|text| parse::cgroup_limit(&text));
    MemoryFacts {
        total: info.total.unwrap_or(0),
        available: info.available,
        compressed: info.zswap,
        unified: false,
        gpu_working_set_limit: None,
        container_limit,
        pressure: None,
    }
}

pub fn cpu_ticks() -> Option<CpuTicks> {
    std::fs::read_to_string("/proc/stat")
        .ok()
        .and_then(|text| parse::proc_stat_ticks(&text))
}

pub fn cpu() -> CpuTopology {
    let logical = super::logical_cpus();
    let read = |path: &str| std::fs::read_to_string(path).ok();
    let performance = read("/sys/devices/cpu_core/cpus").map(|text| parse::cpu_list_len(&text));
    let efficiency = read("/sys/devices/cpu_atom/cpus").map(|text| parse::cpu_list_len(&text));
    let clamp = |value: usize| u16::try_from(value).unwrap_or(u16::MAX);
    if let (Some(p), Some(e)) = (performance, efficiency) {
        return CpuTopology {
            performance_cores: clamp(p),
            efficiency_cores: clamp(e),
            logical,
        };
    }
    let physical = read("/proc/cpuinfo")
        .map(|text| parse::cpuinfo_physical_cores(&text))
        .filter(|cores| *cores > 0)
        .map(clamp)
        .unwrap_or(logical);
    CpuTopology {
        performance_cores: physical,
        efficiency_cores: 0,
        logical,
    }
}

pub fn chip() -> String {
    std::fs::read_to_string("/proc/cpuinfo")
        .ok()
        .and_then(|text| parse::cpuinfo_model(&text))
        .unwrap_or_else(|| std::env::consts::ARCH.to_string())
}

pub fn os_info() -> OsInfo {
    let release = std::fs::read_to_string("/proc/sys/kernel/osrelease")
        .map(|text| text.trim().to_string())
        .unwrap_or_default();
    OsInfo {
        family: "linux".to_string(),
        version: release,
        arch: std::env::consts::ARCH.to_string(),
    }
}

pub fn isa() -> IsaFeatures {
    IsaFeatures {
        features: super::cpu_isa_features(),
    }
}

pub fn power() -> PowerFacts {
    let mut on_ac = None;
    if let Ok(entries) = std::fs::read_dir("/sys/class/power_supply") {
        for entry in entries.flatten() {
            let path = entry.path();
            let kind = std::fs::read_to_string(path.join("type")).unwrap_or_default();
            if kind.trim() != "Mains" {
                continue;
            }
            if let Ok(online) = std::fs::read_to_string(path.join("online")) {
                let online = online.trim() == "1";
                on_ac = Some(on_ac.unwrap_or(false) || online);
            }
        }
    }
    PowerFacts {
        on_ac,
        low_power_mode: None,
        thermal_state: None,
    }
}

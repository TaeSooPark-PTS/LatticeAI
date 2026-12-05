use crate::facts::{
    CpuTicks, CpuTopology, GpuDevice, IsaFeatures, MemoryFacts, OsInfo, PowerFacts,
};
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

pub fn gpus(chip: &str, memory: &MemoryFacts) -> Vec<GpuDevice> {
    if memory.unified {
        return super::unified_gpu(chip, memory);
    }
    let Ok(entries) = std::fs::read_dir("/sys/class/drm") else {
        return Vec::new();
    };
    let devices = entries
        .flatten()
        .filter(|entry| parse::is_drm_card(&entry.file_name().to_string_lossy()))
        .filter_map(|entry| drm_device(&entry.path().join("device")))
        .collect();
    parse::usable_gpus(devices)
}

fn drm_device(device: &std::path::Path) -> Option<GpuDevice> {
    let read = |name: &str| std::fs::read_to_string(device.join(name)).ok();
    let vendor = read("vendor").as_deref().and_then(parse::hex_id)?;
    let product = read("device").as_deref().and_then(parse::hex_id);
    let nvidia = std::fs::read_link(device)
        .ok()
        .and_then(|target| target.file_name().map(|name| name.to_os_string()))
        .and_then(|slot| {
            std::fs::read_to_string(
                std::path::Path::new("/proc/driver/nvidia/gpus")
                    .join(slot)
                    .join("information"),
            )
            .ok()
        })
        .and_then(|text| parse::nvidia_model(&text));
    let name = nvidia.unwrap_or_else(|| match product {
        Some(id) => format!("{} {id:04x}", parse::gpu_vendor(vendor)),
        None => parse::gpu_vendor(vendor).to_string(),
    });
    Some(GpuDevice {
        name,
        unified: false,
        dedicated_bytes: read("mem_info_vram_total")
            .as_deref()
            .and_then(parse::u64_text)
            .filter(|bytes| *bytes > 0),
    })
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

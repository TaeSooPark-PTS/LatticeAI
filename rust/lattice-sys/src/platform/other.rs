use crate::facts::{CpuTicks, CpuTopology, IsaFeatures, MemoryFacts, OsInfo, PowerFacts};

pub fn memory() -> MemoryFacts {
    MemoryFacts::default()
}

pub fn cpu_ticks() -> Option<CpuTicks> {
    None
}

pub fn cpu() -> CpuTopology {
    let logical = super::logical_cpus();
    CpuTopology {
        performance_cores: logical,
        efficiency_cores: 0,
        logical,
    }
}

pub fn chip() -> String {
    std::env::consts::ARCH.to_string()
}

pub fn os_info() -> OsInfo {
    OsInfo {
        family: std::env::consts::OS.to_string(),
        version: String::new(),
        arch: std::env::consts::ARCH.to_string(),
    }
}

pub fn isa() -> IsaFeatures {
    IsaFeatures {
        features: super::cpu_isa_features(),
    }
}

pub fn power() -> PowerFacts {
    PowerFacts::default()
}

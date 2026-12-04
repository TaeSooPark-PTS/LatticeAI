use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HardwareProfile {
    pub version: u32,
    pub fingerprint: String,
    pub os: OsInfo,
    pub chip: String,
    pub memory: MemoryFacts,
    pub gpus: Vec<GpuDevice>,
    pub cpu: CpuTopology,
    pub isa: IsaFeatures,
    pub storage: StorageFacts,
    pub bandwidth: BandwidthFacts,
    pub power: PowerFacts,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OsInfo {
    pub family: String,
    pub version: String,
    pub arch: String,
}

impl OsInfo {
    pub fn major_version(&self) -> &str {
        self.version
            .split(['.', ' '])
            .find(|part| !part.is_empty())
            .unwrap_or("")
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MemoryPressure {
    Normal,
    Warning,
    Critical,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct MemoryFacts {
    pub total: u64,
    pub available: Option<u64>,
    pub compressed: Option<u64>,
    pub unified: bool,
    pub gpu_working_set_limit: Option<u64>,
    pub container_limit: Option<u64>,
    pub pressure: Option<MemoryPressure>,
}

impl MemoryFacts {
    pub fn used_percent(&self) -> Option<f64> {
        let available = self.available?;
        if self.total == 0 {
            return None;
        }
        Some(self.total.saturating_sub(available) as f64 / self.total as f64 * 100.0)
    }

    pub fn budget_ceiling(&self) -> u64 {
        match self.container_limit {
            Some(limit) if limit > 0 => self.total.min(limit),
            _ => self.total,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GpuDevice {
    pub name: String,
    pub unified: bool,
    pub dedicated_bytes: Option<u64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct CpuTopology {
    pub performance_cores: u16,
    pub efficiency_cores: u16,
    pub logical: u16,
}

impl CpuTopology {
    pub fn physical(&self) -> u16 {
        self.performance_cores.saturating_add(self.efficiency_cores)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct IsaFeatures {
    pub features: Vec<String>,
}

impl IsaFeatures {
    pub fn has(&self, name: &str) -> bool {
        self.features.iter().any(|feature| feature == name)
    }
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct StorageFacts {
    #[serde(default)]
    pub device: Option<String>,
    pub seq_read_gbps: Option<f32>,
    pub block_read_gbps: Option<f32>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct CpuTicks {
    pub busy: u64,
    pub total: u64,
}

impl CpuTicks {
    pub fn busy_percent_since(&self, earlier: &CpuTicks) -> Option<f64> {
        let total = self.total.checked_sub(earlier.total)?;
        let busy = self.busy.checked_sub(earlier.busy)?;
        if total == 0 || busy > total {
            return None;
        }
        Some(busy as f64 / total as f64 * 100.0)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
pub struct BandwidthFacts {
    pub cpu_triad_gbps: Option<f32>,
    pub device_effective_gbps: Option<f32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct PowerFacts {
    pub on_ac: Option<bool>,
    pub low_power_mode: Option<bool>,
    pub thermal_state: Option<String>,
}

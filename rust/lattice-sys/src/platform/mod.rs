#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "macos")]
mod macos;
#[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
mod other;
#[cfg(windows)]
mod windows;

#[cfg(target_os = "linux")]
pub use linux::{chip, cpu, cpu_ticks, gpus, isa, memory, os_info, power};
#[cfg(target_os = "macos")]
pub use macos::{chip, cpu, cpu_ticks, isa, memory, os_info, power};
#[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
pub use other::{chip, cpu, cpu_ticks, isa, memory, os_info, power};
#[cfg(windows)]
pub use windows::{chip, cpu, cpu_ticks, gpus, isa, memory, os_info, power};

use crate::facts::{GpuDevice, MemoryFacts};

#[cfg(not(any(target_os = "linux", windows)))]
pub fn gpus(chip: &str, memory: &MemoryFacts) -> Vec<GpuDevice> {
    unified_gpu(chip, memory)
}

pub fn unified_gpu(chip: &str, memory: &MemoryFacts) -> Vec<GpuDevice> {
    if memory.unified {
        vec![GpuDevice {
            name: chip.trim().to_string(),
            unified: true,
            dedicated_bytes: None,
        }]
    } else {
        Vec::new()
    }
}

pub fn logical_cpus() -> u16 {
    std::thread::available_parallelism()
        .map(|count| u16::try_from(count.get()).unwrap_or(u16::MAX))
        .unwrap_or(1)
}

#[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
pub fn cpu_isa_features() -> Vec<String> {
    let mut out = Vec::new();
    macro_rules! probe {
        ($($name:tt),*) => {
            $(if std::arch::is_x86_feature_detected!($name) {
                out.push($name.to_string());
            })*
        };
    }
    probe!(
        "sse4.2",
        "avx",
        "avx2",
        "fma",
        "f16c",
        "avx512f",
        "avx512bw",
        "avx512vnni",
        "avxvnni"
    );
    out
}

#[cfg(target_arch = "aarch64")]
pub fn cpu_isa_features() -> Vec<String> {
    let mut out = Vec::new();
    macro_rules! probe {
        ($($name:tt),*) => {
            $(if std::arch::is_aarch64_feature_detected!($name) {
                out.push($name.to_string());
            })*
        };
    }
    probe!("neon", "dotprod", "fp16", "i8mm", "bf16", "sve", "sve2");
    out
}

#[cfg(not(any(target_arch = "x86", target_arch = "x86_64", target_arch = "aarch64")))]
pub fn cpu_isa_features() -> Vec<String> {
    Vec::new()
}

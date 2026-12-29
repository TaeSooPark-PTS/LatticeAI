pub mod backoff;
mod bandwidth;
pub mod clock;
mod events;
mod facts;
mod fingerprint;
#[cfg(windows)]
pub mod held;
pub mod parse;
mod platform;
mod process;
pub mod qos;
mod ram_folder;
#[cfg(all(
    target_os = "linux",
    any(target_arch = "x86_64", target_arch = "aarch64")
))]
pub mod reach;
mod scratch;
mod secret_page;
mod slack;
mod storage;
mod storage_read;
pub use events::{SystemChange, SystemEvents};
pub use process::{
    current_process_memory, process_footprint, MemoryMetric, ProcessFootprint, ProcessMemorySample,
};
pub use qos::{return_large_allocations, set_current_thread_qos, trim_allocator_memory, ThreadQos};
pub use ram_folder::RamFolder;
pub use secret_page::{disable_core_dumps, SecretPage};
pub use slack::sleep_with_slack;
pub use storage::storage_id;
pub use storage_read::{measure_uncached_read, ReadPlan, StorageReadMeasurement};

pub use bandwidth::{measure_cpu_triad, TriadMeasurement};
pub use facts::{
    BandwidthFacts, CpuTicks, CpuTopology, GpuDevice, HardwareProfile, IsaFeatures, MemoryFacts,
    MemoryPressure, OsInfo, PowerFacts, StorageFacts,
};
pub use fingerprint::fingerprint;

pub const PROFILE_VERSION: u32 = 1;

pub fn detect() -> HardwareProfile {
    detect_for(None)
}

pub fn detect_for(model_storage: Option<&std::path::Path>) -> HardwareProfile {
    let device = model_storage.and_then(storage_id);
    let os = platform::os_info();
    let memory = platform::memory();
    let cpu = platform::cpu();
    let isa = platform::isa();
    let power = platform::power();
    let chip = platform::chip();
    let gpus = platform::gpus(&chip, &memory);
    let fingerprint = fingerprint(
        &os,
        &chip,
        memory.total,
        &gpus,
        device.as_deref().unwrap_or(""),
    );
    HardwareProfile {
        version: PROFILE_VERSION,
        fingerprint,
        os,
        chip,
        memory,
        gpus,
        cpu,
        isa,
        storage: StorageFacts {
            device,
            ..StorageFacts::default()
        },
        bandwidth: BandwidthFacts::default(),
        power,
    }
}

pub fn memory() -> MemoryFacts {
    platform::memory()
}

pub fn power() -> PowerFacts {
    platform::power()
}

pub fn total_memory_bytes() -> Option<u64> {
    Some(platform::memory().total).filter(|bytes| *bytes > 0)
}

pub fn cpu_ticks() -> Option<CpuTicks> {
    platform::cpu_ticks()
}

#[cfg(test)]
mod tests;

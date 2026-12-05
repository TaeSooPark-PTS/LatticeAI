use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock, PoisonError};
use std::time::Duration;

use lattice_sys::{HardwareProfile, ReadPlan};

const MIN_MEASURED_FILE_BYTES: u64 = 64 << 20;
const TRIAD_ARRAY_BYTES: usize = 64 << 20;
const TRIAD_BUDGET: Duration = Duration::from_millis(500);

#[derive(Debug, Clone, Copy, Default, PartialEq)]
struct StorageSample {
    seq_read_gbps: Option<f32>,
    block_read_gbps: Option<f32>,
}

#[derive(Default)]
pub struct MeasuredHardware {
    triad: OnceLock<Option<f32>>,
    storage: Mutex<HashMap<String, StorageSample>>,
}

impl MeasuredHardware {
    pub fn profile(&self, model_dir: &Path) -> HardwareProfile {
        let mut hw = lattice_sys::detect_for(Some(model_dir));
        if hw.bandwidth.cpu_triad_gbps.is_none() {
            let threads = hw.cpu.performance_cores.max(1);
            hw.bandwidth.cpu_triad_gbps = *self.triad.get_or_init(|| {
                let measured =
                    lattice_sys::measure_cpu_triad(TRIAD_ARRAY_BYTES, TRIAD_BUDGET, threads);
                (measured.gbps > 0.0).then_some(measured.gbps)
            });
        }
        if let Some(sample) = self.storage_sample(hw.storage.device.as_deref(), model_dir) {
            hw.storage.seq_read_gbps = sample.seq_read_gbps;
            hw.storage.block_read_gbps = sample.block_read_gbps;
        }
        hw
    }

    fn storage_sample(&self, device: Option<&str>, model_dir: &Path) -> Option<StorageSample> {
        let device = device?;
        let mut cache = self.storage.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(sample) = cache.get(device) {
            return Some(*sample);
        }
        let weights = largest_weight_file(model_dir)?;
        let measured = lattice_sys::measure_uncached_read(&weights, &ReadPlan::default()).ok()?;
        let sample = StorageSample {
            seq_read_gbps: measured.seq_read_gbps,
            block_read_gbps: measured.block_read_gbps,
        };
        cache.insert(device.to_string(), sample);
        Some(sample)
    }
}

pub fn largest_weight_file(model_dir: &Path) -> Option<PathBuf> {
    if model_dir.is_file() {
        return Some(model_dir.to_path_buf());
    }
    std::fs::read_dir(model_dir)
        .ok()?
        .flatten()
        .filter_map(|entry| {
            let path = entry.path();
            let length = std::fs::metadata(&path)
                .ok()
                .filter(|meta| meta.is_file())?
                .len();
            (length >= MIN_MEASURED_FILE_BYTES).then_some((length, path))
        })
        .max_by(|a, b| a.0.cmp(&b.0).then_with(|| b.1.cmp(&a.1)))
        .map(|(_, path)| path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn largest_weight_file_skips_small_files_and_picks_the_biggest() {
        let dir = tempfile::tempdir().expect("dir");
        std::fs::write(dir.path().join("config.json"), b"{}").expect("config");
        assert!(largest_weight_file(dir.path()).is_none());
        let small = std::fs::File::create(dir.path().join("a.safetensors")).expect("a");
        small.set_len(MIN_MEASURED_FILE_BYTES).expect("len");
        let big = std::fs::File::create(dir.path().join("b.safetensors")).expect("b");
        big.set_len(MIN_MEASURED_FILE_BYTES * 2).expect("len");
        assert_eq!(
            largest_weight_file(dir.path()),
            Some(dir.path().join("b.safetensors"))
        );
    }

    #[test]
    fn profile_measures_bandwidth_once_and_reuses_storage_per_device() {
        let dir = tempfile::tempdir().expect("dir");
        let weights = dir.path().join("model.gguf");
        let pattern: Vec<u8> = (0..(1u32 << 20)).map(|value| (value % 251) as u8).collect();
        let mut bytes = Vec::with_capacity(pattern.len() * 64);
        for _ in 0..64 {
            bytes.extend_from_slice(&pattern);
        }
        std::fs::write(&weights, &bytes).expect("weights");
        let measured = MeasuredHardware::default();
        let first = measured.profile(dir.path());
        assert!(first
            .bandwidth
            .cpu_triad_gbps
            .is_some_and(|gbps| gbps > 0.0));
        if first.storage.device.is_some() {
            assert!(first.storage.seq_read_gbps.is_some_and(|gbps| gbps > 0.0));
            assert!(first.storage.block_read_gbps.is_some_and(|gbps| gbps > 0.0));
        }
        std::fs::remove_file(&weights).expect("remove");
        let second = measured.profile(dir.path());
        assert_eq!(
            second.bandwidth.cpu_triad_gbps,
            first.bandwidth.cpu_triad_gbps
        );
        assert_eq!(second.storage.seq_read_gbps, first.storage.seq_read_gbps);
    }
}

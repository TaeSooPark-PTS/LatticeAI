use std::path::PathBuf;

use lattice_governance_core::policy::PolicyConfig;

pub const HARNESS_ENV: &str = "LATTICEAI_HARNESS";
pub const LEGACY_INFERENCE_ENV: &str = "LATTICEAI_LEGACY_INFERENCE";

pub fn flag_from_env() -> bool {
    harness_enabled_from_values(
        std::env::var(LEGACY_INFERENCE_ENV).ok().as_deref(),
        std::env::var(HARNESS_ENV).ok().as_deref(),
    )
}

pub fn harness_enabled_from_values(legacy_raw: Option<&str>, harness_raw: Option<&str>) -> bool {
    if flag_value(legacy_raw) {
        return false;
    }
    if let Some(raw) = harness_raw {
        let trimmed = raw.trim();
        if matches!(trimmed, "0" | "false" | "off" | "no") {
            return false;
        }
    }
    true
}

pub fn flag_value(raw: Option<&str>) -> bool {
    raw.is_some_and(|value| value.trim() == "1")
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HarnessSettings {
    pub data_dir: PathBuf,
    pub workspace_root: PathBuf,
    pub home_dir: PathBuf,
    pub brain_dir: PathBuf,
}

impl HarnessSettings {
    pub fn new(data_dir: impl Into<PathBuf>, workspace_root: impl Into<PathBuf>) -> Self {
        let home_dir = std::env::var_os("HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("/"));
        let data_dir = data_dir.into();
        Self {
            brain_dir: data_dir.join("brain"),
            data_dir,
            workspace_root: workspace_root.into(),
            home_dir,
        }
    }

    pub fn with_home_dir(mut self, home_dir: impl Into<PathBuf>) -> Self {
        self.home_dir = home_dir.into();
        self
    }

    pub fn with_brain_dir(mut self, brain_dir: impl Into<PathBuf>) -> Self {
        self.brain_dir = brain_dir.into();
        self
    }

    pub fn policy_config(&self) -> PolicyConfig {
        PolicyConfig::single_user_macos(
            &self.home_dir.to_string_lossy(),
            &self.data_dir.to_string_lossy(),
            &self.workspace_root.to_string_lossy(),
        )
    }
}

pub fn physical_memory_mb() -> u64 {
    physical_memory_bytes()
        .map(|bytes| bytes / (1024 * 1024))
        .filter(|megabytes| *megabytes > 0)
        .unwrap_or(16_384)
}

fn physical_memory_bytes() -> Option<u64> {
    lattice_sys::total_memory_bytes()
}

#[cfg(all(test, any(unix, windows)))]
mod memory_tests {
    use super::{harness_enabled_from_values, physical_memory_bytes, physical_memory_mb};

    #[test]
    fn reports_memory_from_the_operating_system() {
        assert_eq!(
            physical_memory_bytes().map(|bytes| bytes / (1024 * 1024)),
            Some(physical_memory_mb())
        );
    }

    #[test]
    fn harness_defaults_on_and_honors_legacy_kill_switch() {
        assert!(harness_enabled_from_values(None, None));
        assert!(harness_enabled_from_values(Some("0"), None));
        assert!(!harness_enabled_from_values(Some("1"), None));
        assert!(!harness_enabled_from_values(Some("1"), Some("1")));
        assert!(!harness_enabled_from_values(None, Some("0")));
    }
}

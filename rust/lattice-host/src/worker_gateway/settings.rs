use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use lattice_auth::governance::policy::PolicyConfig;

pub const HARNESS_ENV: &str = "LATTICEAI_HARNESS";
pub const LEGACY_INFERENCE_ENV: &str = "LATTICEAI_LEGACY_INFERENCE";
pub const HOME_ENV: &str = "HOME";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InferencePath {
    Gateway,
    LegacyDirect,
    HarnessDisabled,
}

impl InferencePath {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Gateway => "gateway",
            Self::LegacyDirect => "legacy_direct",
            Self::HarnessDisabled => "harness_disabled",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GatewaySettings {
    legacy_inference: bool,
    harness_switch_off: bool,
    home_dir: PathBuf,
}

impl GatewaySettings {
    pub fn from_lookup(lookup: impl Fn(&str) -> Option<String>) -> Self {
        let legacy = lookup(LEGACY_INFERENCE_ENV);
        let harness = lookup(HARNESS_ENV);
        Self {
            legacy_inference: flag_value(legacy.as_deref()),
            harness_switch_off: !harness_enabled_from_values(None, harness.as_deref()),
            home_dir: lookup(HOME_ENV)
                .map(PathBuf::from)
                .unwrap_or_else(|| PathBuf::from("/")),
        }
    }

    pub fn from_env() -> Self {
        Self::from_lookup(|name| std::env::var(name).ok())
    }

    pub fn current() -> &'static Self {
        static SNAPSHOT: OnceLock<GatewaySettings> = OnceLock::new();
        SNAPSHOT.get_or_init(Self::from_env)
    }

    pub fn harness_enabled(&self) -> bool {
        !self.legacy_inference && !self.harness_switch_off
    }

    pub fn inference_path(&self) -> InferencePath {
        if self.legacy_inference {
            InferencePath::LegacyDirect
        } else if self.harness_switch_off {
            InferencePath::HarnessDisabled
        } else {
            InferencePath::Gateway
        }
    }

    pub fn home_dir(&self) -> &Path {
        &self.home_dir
    }

    pub fn harness(
        &self,
        data_dir: impl Into<PathBuf>,
        workspace_root: impl Into<PathBuf>,
    ) -> HarnessSettings {
        HarnessSettings::new(data_dir, workspace_root).with_home_dir(self.home_dir.clone())
    }
}

pub fn flag_from_env() -> bool {
    GatewaySettings::current().harness_enabled()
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
        let home_dir = GatewaySettings::current().home_dir().to_path_buf();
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
        let home_dir = &self.home_dir.to_string_lossy();
        let data_dir = &self.data_dir.to_string_lossy();
        let workspace_root = &self.workspace_root.to_string_lossy();
        let owned = |values: &[&str]| -> Vec<String> {
            values.iter().map(|value| (*value).to_string()).collect()
        };
        PolicyConfig {
            home_dir: home_dir.trim_end_matches('/').to_string(),
            data_dir: data_dir.trim_end_matches('/').to_string(),
            workspace_roots: vec![workspace_root.trim_end_matches('/').to_string()],
            cloud_allowed: false,
            egress_hosts: Vec::new(),
            sensitive_bundle_ids: owned(&[
                "com.apple.keychainaccess",
                "com.apple.Passwords",
                "com.apple.SecurityAgent",
                "com.apple.loginwindow",
                "com.apple.systempreferences",
                "com.1password.1password",
                "com.bitwarden.desktop",
                "com.agilebits.onepassword7",
                "com.dashlane.dashlanephonefinal",
                "org.keepassxc.keepassxc",
                "KeePass.exe",
                "KeePassXC.exe",
                "Bitwarden.exe",
                "1Password.exe",
                "consent.exe",
                "LogonUI.exe",
                "CredentialUIBroker.exe",
                "SecurityHealthSystray.exe",
                "org.gnome.seahorse",
                "org.kde.kwalletmanager5",
                "polkit-gnome-authentication-agent-1",
                "com.apple.AuthorizationHost",
                "com.apple.LocalAuthentication.UIAgent",
                "com.apple.CoreAuthUI",
                "com.chase.sig.android",
                "com.bankofamerica.BofA",
            ]),
            denied_path_fragments: owned(&[
                "/.ssh/",
                "/.aws/",
                "/.gnupg/",
                "/.config/gcloud/",
                "/library/keychains/",
                "/library/cookies/",
                "/.docker/config.json",
            ]),
            denied_file_names: owned(&[
                ".netrc",
                "users.json",
                "sessions.json",
                "host.json",
                "local_state.sqlite",
                "local_state.sqlite-journal",
                "local_state.sqlite-shm",
                "local_state.sqlite-wal",
                "cloud_provider.json",
                "sso_config.json",
            ]),
        }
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

#[cfg(test)]
mod snapshot_tests {
    use std::collections::BTreeMap;

    use super::{GatewaySettings, HarnessSettings, InferencePath};

    fn settings(pairs: &[(&str, &str)]) -> GatewaySettings {
        let values: BTreeMap<String, String> = pairs
            .iter()
            .map(|(key, value)| (key.to_string(), value.to_string()))
            .collect();
        GatewaySettings::from_lookup(|name| values.get(name).cloned())
    }

    #[test]
    fn the_default_routes_every_call_through_the_gateway() {
        let defaults = settings(&[]);
        assert!(defaults.harness_enabled());
        assert_eq!(defaults.inference_path(), InferencePath::Gateway);
        assert_eq!(defaults.inference_path().as_str(), "gateway");
        assert_eq!(defaults.home_dir(), std::path::Path::new("/"));
    }

    #[test]
    fn both_compatibility_switches_keep_working_during_the_verification_window() {
        let legacy = settings(&[("LATTICEAI_LEGACY_INFERENCE", "1")]);
        assert!(!legacy.harness_enabled());
        assert_eq!(legacy.inference_path(), InferencePath::LegacyDirect);
        let off = settings(&[("LATTICEAI_HARNESS", "off")]);
        assert!(!off.harness_enabled());
        assert_eq!(off.inference_path(), InferencePath::HarnessDisabled);
        let both = settings(&[
            ("LATTICEAI_HARNESS", "0"),
            ("LATTICEAI_LEGACY_INFERENCE", "1"),
        ]);
        assert_eq!(both.inference_path(), InferencePath::LegacyDirect);
        let ignored = settings(&[("LATTICEAI_LEGACY_INFERENCE", "true")]);
        assert!(ignored.harness_enabled());
    }

    #[test]
    fn the_process_snapshot_is_read_once_and_shared() {
        let first = GatewaySettings::current();
        let second = GatewaySettings::current();
        assert!(std::ptr::eq(first, second));
        assert_eq!(super::flag_from_env(), first.harness_enabled());
    }

    #[test]
    fn harness_settings_take_their_home_from_the_snapshot() {
        let explicit = settings(&[("HOME", "/home/alice")]);
        let harness = explicit.harness("/data", "/work");
        assert_eq!(
            harness,
            HarnessSettings::new("/data", "/work").with_home_dir("/home/alice")
        );
        assert_eq!(harness.brain_dir, std::path::PathBuf::from("/data/brain"));
    }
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

    #[test]
    fn policy_covers_cross_platform_authentication_surfaces() {
        let config = super::HarnessSettings::new("/data", "/work").policy_config();
        for id in [
            "consent.exe",
            "org.keepassxc.keepassxc",
            "com.apple.SecurityAgent",
            "com.bankofamerica.BofA",
        ] {
            assert!(config.sensitive_bundle_ids.iter().any(|entry| entry == id));
        }
    }
}

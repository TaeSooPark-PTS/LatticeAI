use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum IsolationLevel {
    Enforced,
    NotApplicable,
    #[default]
    Unverified,
}

impl IsolationLevel {
    pub fn is_enforced(self) -> bool {
        self == IsolationLevel::Enforced
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SandboxBackend {
    MacosSeatbelt,
    LinuxBwrap,
    WindowsJobObject,
    #[default]
    Unspecified,
}

impl SandboxBackend {
    pub fn slug(self) -> &'static str {
        match self {
            SandboxBackend::MacosSeatbelt => "macos-seatbelt",
            SandboxBackend::LinuxBwrap => "linux-bwrap",
            SandboxBackend::WindowsJobObject => "windows-job-object",
            SandboxBackend::Unspecified => "unspecified",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct SandboxIsolation {
    pub backend: SandboxBackend,
    pub filesystem: IsolationLevel,
    pub network: IsolationLevel,
    pub syscall_filter: IsolationLevel,
    pub process_limits: IsolationLevel,
    pub app_container: IsolationLevel,
}

impl SandboxIsolation {
    pub fn unmet(&self) -> Vec<&'static str> {
        let mut missing = Vec::new();
        if !self.filesystem.is_enforced() {
            missing.push("filesystem");
        }
        if !self.network.is_enforced() {
            missing.push("network");
        }
        if !self.process_limits.is_enforced() {
            missing.push("process_limits");
        }
        missing
    }

    pub fn downgrades_from(&self, plan: &SandboxIsolation) -> Vec<&'static str> {
        let pairs = [
            ("filesystem", plan.filesystem, self.filesystem),
            ("network", plan.network, self.network),
            ("syscall_filter", plan.syscall_filter, self.syscall_filter),
            ("process_limits", plan.process_limits, self.process_limits),
            ("app_container", plan.app_container, self.app_container),
        ];
        pairs
            .into_iter()
            .filter(|(_, planned, actual)| planned.is_enforced() && !actual.is_enforced())
            .map(|(name, _, _)| name)
            .collect()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SandboxReport {
    pub backend: String,
    pub ready: bool,
    pub unmet: Vec<String>,
    pub isolation: SandboxIsolation,
}

impl SandboxReport {
    pub fn from_isolation(isolation: SandboxIsolation) -> Self {
        let unmet: Vec<String> = isolation.unmet().into_iter().map(str::to_string).collect();
        Self {
            backend: isolation.backend.slug().to_string(),
            ready: unmet.is_empty(),
            unmet,
            isolation,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ViolationKind {
    WallTime,
    Memory,
    Filesystem,
    Network,
    Syscall,
    Process,
    Isolation,
    Other,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SandboxViolation {
    pub kind: ViolationKind,
    pub detail: String,
}

impl SandboxViolation {
    pub fn classify(raw: &str) -> Self {
        let lower = raw.to_ascii_lowercase();
        let kind = if lower == "wall_time_exceeded" {
            ViolationKind::WallTime
        } else if lower == "memory_exceeded" {
            ViolationKind::Memory
        } else if lower.starts_with("isolation_") {
            ViolationKind::Isolation
        } else if lower.contains("seccomp") || lower.contains("syscall") {
            ViolationKind::Syscall
        } else if lower.contains("network") || lower.contains("socket") {
            ViolationKind::Network
        } else if lower.contains("process-fork")
            || lower.contains("process-exec")
            || lower.contains("active process")
        {
            ViolationKind::Process
        } else if lower.contains("file-")
            || lower.contains("operation not permitted")
            || lower.contains("permissionerror")
            || lower.contains("eperm")
            || lower.contains("access is denied")
        {
            ViolationKind::Filesystem
        } else {
            ViolationKind::Other
        };
        Self {
            kind,
            detail: raw.to_string(),
        }
    }

    pub fn classify_all(raw: &[String]) -> Vec<Self> {
        raw.iter().map(|entry| Self::classify(entry)).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn enforced(backend: SandboxBackend) -> SandboxIsolation {
        SandboxIsolation {
            backend,
            filesystem: IsolationLevel::Enforced,
            network: IsolationLevel::Enforced,
            syscall_filter: IsolationLevel::Enforced,
            process_limits: IsolationLevel::Enforced,
            app_container: IsolationLevel::NotApplicable,
        }
    }

    #[test]
    fn default_isolation_is_unverified_and_unmet() {
        let isolation = SandboxIsolation::default();
        assert_eq!(isolation.backend, SandboxBackend::Unspecified);
        assert_eq!(
            isolation.unmet(),
            vec!["filesystem", "network", "process_limits"]
        );
    }

    #[test]
    fn every_network_policy_requires_enforced_network_isolation() {
        let mut isolation = enforced(SandboxBackend::LinuxBwrap);
        assert!(isolation.unmet().is_empty());
        isolation.network = IsolationLevel::NotApplicable;
        assert_eq!(isolation.unmet(), vec!["network"]);
    }

    #[test]
    fn downgrades_list_planned_layers_that_were_not_enforced() {
        let plan = enforced(SandboxBackend::LinuxBwrap);
        let mut actual = plan.clone();
        assert!(actual.downgrades_from(&plan).is_empty());
        actual.syscall_filter = IsolationLevel::Unverified;
        actual.app_container = IsolationLevel::Unverified;
        assert_eq!(actual.downgrades_from(&plan), vec!["syscall_filter"]);
    }

    #[test]
    fn reports_summarize_readiness() {
        let ready = SandboxReport::from_isolation(enforced(SandboxBackend::MacosSeatbelt));
        assert!(ready.ready);
        assert_eq!(ready.backend, "macos-seatbelt");
        let blocked = SandboxReport::from_isolation(SandboxIsolation::default());
        assert!(!blocked.ready);
        assert_eq!(
            blocked.unmet,
            vec!["filesystem", "network", "process_limits"]
        );
    }

    #[test]
    fn violations_are_classified_by_surface() {
        let cases = [
            ("wall_time_exceeded", ViolationKind::WallTime),
            ("memory_exceeded", ViolationKind::Memory),
            ("isolation_downgraded:network", ViolationKind::Isolation),
            ("seccomp blocked syscall ptrace", ViolationKind::Syscall),
            (
                "deny(1) network-outbound 1.1.1.1:443",
                ViolationKind::Network,
            ),
            ("deny(1) process-fork", ViolationKind::Process),
            (
                "deny(1) file-write-create /etc/x",
                ViolationKind::Filesystem,
            ),
            ("Access is denied.", ViolationKind::Filesystem),
            ("something odd", ViolationKind::Other),
        ];
        for (raw, kind) in cases {
            assert_eq!(SandboxViolation::classify(raw).kind, kind, "{raw}");
        }
        let all = SandboxViolation::classify_all(&["memory_exceeded".to_string()]);
        assert_eq!(all[0].detail, "memory_exceeded");
    }

    #[test]
    fn isolation_round_trips_and_defaults_when_missing() {
        let isolation = enforced(SandboxBackend::WindowsJobObject);
        let text = serde_json::to_string(&isolation).expect("json");
        assert!(text.contains("\"windows_job_object\""));
        let back: SandboxIsolation = serde_json::from_str(&text).expect("back");
        assert_eq!(back, isolation);
        assert_eq!(SandboxBackend::LinuxBwrap.slug(), "linux-bwrap");
        assert_eq!(SandboxBackend::MacosSeatbelt.slug(), "macos-seatbelt");
        assert_eq!(
            SandboxBackend::WindowsJobObject.slug(),
            "windows-job-object"
        );
        assert_eq!(SandboxBackend::Unspecified.slug(), "unspecified");
    }
}

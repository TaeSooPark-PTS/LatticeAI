use std::path::PathBuf;

pub const SANDBOX_EXEC: &str = "/usr/bin/sandbox-exec";

#[derive(Debug, Clone)]
pub struct SandboxConfig {
    pub data_dir: PathBuf,
    pub sandbox_exec: PathBuf,
    pub tool_dirs: Vec<PathBuf>,
    pub gate_timeout_ms: u64,
    pub spool_ceiling_bytes: u64,
    pub kernel_log_denials: bool,
    pub fork_excludes: Vec<String>,
    pub max_fork_bytes: u64,
}

impl SandboxConfig {
    pub fn new(data_dir: impl Into<PathBuf>) -> Self {
        Self {
            data_dir: data_dir.into(),
            sandbox_exec: PathBuf::from(SANDBOX_EXEC),
            tool_dirs: ["/opt/homebrew/bin", "/usr/local/bin", "/usr/bin"]
                .iter()
                .map(PathBuf::from)
                .collect(),
            gate_timeout_ms: 60_000,
            spool_ceiling_bytes: 64 * 1024 * 1024,
            kernel_log_denials: true,
            fork_excludes: vec![".git".to_string()],
            max_fork_bytes: 1024 * 1024 * 1024,
        }
    }

    pub fn from_env() -> Self {
        Self::new(lattice_core::paths::data_dir())
    }

    pub fn with_tool_dirs(mut self, dirs: Vec<PathBuf>) -> Self {
        self.tool_dirs = dirs;
        self
    }

    pub fn snapshots_dir(&self) -> PathBuf {
        self.data_dir.join("snapshots")
    }

    pub fn worktrees_dir(&self) -> PathBuf {
        self.data_dir.join("worktrees")
    }

    pub fn spool_dir(&self) -> PathBuf {
        self.data_dir.join("spool")
    }

    pub fn gate_cache_dir(&self) -> PathBuf {
        self.data_dir.join("gate-cache")
    }
}

//! Runs builds and tests of a workspace, always inside an enforced sandbox.
//!
//! [`CodeBench::build`] runs a script of the project where it is. [`CodeBench::prove`] runs a
//! test on a copy and then on copies with one defect each, to see whether the test notices.

mod mutants;
mod programs;
mod project;
mod prove;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use lattice_harness_api::code::{ExecRequest, ExecResult, SandboxExecutor, SandboxProfile};
use lattice_harness_api::ids::RunId;
use lattice_harness_api::security::NetworkPolicy;

pub use project::is_test_path;
pub use prove::{TestProof, Unproven};

use crate::tools::sandbox::ToolError;
use programs::Program;

const BUILD_MEMORY_MB: u32 = 4096;
const BUILD_PROCESSES: u32 = 256;
const TEST_MEMORY_MB: u32 = 2048;
const TEST_FILE_BYTES: u64 = 16 * 1024 * 1024;
const TEST_OUTPUT_BYTES: u64 = 64 * 1024;

/// A folder for one use. It is removed when it is dropped.
#[derive(Debug)]
struct Scratch(PathBuf);

impl Scratch {
    fn new(under: &Path) -> Result<Self, ToolError> {
        let name = crate::kernel::runs::token_urlsafe(12).map_err(setup)?;
        std::fs::create_dir_all(under).map_err(setup)?;
        let path = under.canonicalize().map_err(setup)?.join(name);
        std::fs::create_dir(&path).map_err(setup)?;
        Ok(Self(path))
    }

    fn folder(&self, name: &str) -> Result<PathBuf, ToolError> {
        let path = self.0.join(name);
        std::fs::create_dir_all(&path).map_err(setup)?;
        Ok(path)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        if let Err(error) = std::fs::remove_dir_all(&self.0) {
            tracing::warn!("a scratch folder was left behind: {error}");
        }
    }
}

fn setup(error: impl std::fmt::Display) -> ToolError {
    ToolError::tool(format!("The sandbox could not be prepared: {error}"))
}

fn text(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

/// What one run in the sandbox may use.
struct Job<'a> {
    program: &'a Program,
    args: Vec<String>,
    cwd: &'a Path,
    writable: Vec<String>,
    home: &'a Path,
    limit: Duration,
    build: bool,
}

/// Runs code of a workspace in a sandbox whose limits are enforced, or not at all.
#[derive(Clone)]
pub struct CodeBench {
    sandbox: Arc<dyn SandboxExecutor>,
    scratch: PathBuf,
}

impl std::fmt::Debug for CodeBench {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("CodeBench")
            .field("scratch", &self.scratch)
            .finish_non_exhaustive()
    }
}

impl CodeBench {
    /// Runs in `sandbox` and keeps its copies below `scratch`.
    pub fn new(sandbox: Arc<dyn SandboxExecutor>, scratch: impl Into<PathBuf>) -> Self {
        Self {
            sandbox,
            scratch: scratch.into(),
        }
    }

    async fn run(&self, job: Job<'_>) -> Result<ExecResult, ToolError> {
        let home = text(job.home);
        let mut env = BTreeMap::from([
            ("PATH".to_string(), job.program.search_path()),
            ("LANG".to_string(), "C.UTF-8".to_string()),
            ("LC_ALL".to_string(), "C.UTF-8".to_string()),
        ]);
        if cfg!(unix) {
            // WHY: some builds of Node stop when they may not read the settings of OpenSSL.
            env.insert("OPENSSL_CONF".into(), "/dev/null".into());
        }
        if cfg!(windows) && job.build {
            // WHY: Node follows links from the top of the disk, which a sandboxed program may not read.
            env.insert(
                "NODE_OPTIONS".into(),
                "--preserve-symlinks --preserve-symlinks-main".into(),
            );
            // WHY: npm hands every script to this program, which no search path leads to here.
            let system = std::env::var("SystemRoot").unwrap_or_else(|_| "C:\\Windows".into());
            env.insert("ComSpec".into(), format!("{system}\\System32\\cmd.exe"));
        }
        for name in ["HOME", "TMPDIR", "TEMP", "TMP", "npm_config_cache"] {
            env.insert(name.into(), home.clone());
        }
        let mut profile = SandboxProfile::workspace_default(text(job.cwd));
        profile.read_roots.extend(job.program.read_roots());
        profile.write_roots = job.writable;
        profile.write_roots.push(home);
        profile.env = env;
        let limits = &mut profile.limits;
        limits.wall_ms = u64::try_from(job.limit.as_millis()).unwrap_or(u64::MAX);
        limits.cpu_seconds = u32::try_from(job.limit.as_secs().max(1)).unwrap_or(u32::MAX);
        if job.build {
            limits.memory_mb = BUILD_MEMORY_MB;
            limits.max_processes = BUILD_PROCESSES;
            profile.network = NetworkPolicy::LoopbackOnly;
        } else {
            limits.memory_mb = TEST_MEMORY_MB;
            limits.max_file_bytes = TEST_FILE_BYTES;
            limits.max_output_bytes = TEST_OUTPUT_BYTES;
        }
        enforced(&self.sandbox.isolation(&profile).unmet())?;
        let result = self
            .sandbox
            .execute(ExecRequest {
                run_id: RunId::new(crate::kernel::runs::token_urlsafe(12).map_err(setup)?),
                program: text(job.program.path()),
                args: job.args,
                cwd: text(job.cwd),
                stdin: None,
                profile,
            })
            .await
            .map_err(|error| ToolError::tool(format!("The sandbox did not run it: {error}")))?;
        enforced(&result.isolation.unmet())?;
        Ok(result)
    }

    /// Runs `npm run <script>` in `workdir`, which it may write to. It reaches only this machine.
    pub async fn build(
        &self,
        root: &Path,
        workdir: &Path,
        script: &str,
        limit: Duration,
    ) -> Result<ExecResult, ToolError> {
        let (node, npm) = programs::npm(root)
            .ok_or_else(|| ToolError::tool("npm could not start: it is not installed."))?;
        let scratch = Scratch::new(&self.scratch)?;
        let workdir = workdir.canonicalize().map_err(setup)?;
        let root = root.canonicalize().map_err(setup)?;
        self.run(Job {
            program: &node,
            args: vec![text(&npm), "run".into(), script.into()],
            cwd: &workdir,
            writable: vec![text(&root)],
            home: &scratch.0,
            limit,
            build: true,
        })
        .await
    }
}

fn enforced(unmet: &[&str]) -> Result<(), ToolError> {
    if unmet.is_empty() {
        return Ok(());
    }
    Err(ToolError::tool(format!(
        "Nothing was run, because the sandbox cannot enforce its limits here: {}",
        unmet.join(", ")
    )))
}

#[cfg(test)]
mod tests;

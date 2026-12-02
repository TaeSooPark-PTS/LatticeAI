#[cfg(unix)]
use std::path::{Path, PathBuf};
use std::sync::Arc;

#[cfg(unix)]
use lattice_harness_api::code::StackTraceExtractor;
use lattice_harness_api::code::{
    ExecRequest, ExecResult, SandboxExecutor, SandboxKind, SandboxProfile,
};
use lattice_harness_api::sandbox::{IsolationLevel, SandboxBackend, SandboxIsolation};
use lattice_harness_api::tool::OutputSpool;
use lattice_harness_api::{BoxFuture, HarnessError, HarnessResult};

use crate::config::SandboxConfig;
#[cfg(unix)]
use crate::output::StreamSpooler;
use crate::spool::FileSpool;
#[cfg(unix)]
use crate::stacktrace::StackTraceParser;

pub struct SeatbeltExecutor {
    #[cfg(unix)]
    config: Arc<SandboxConfig>,
    #[cfg(unix)]
    spooler: StreamSpooler,
}

impl SeatbeltExecutor {
    pub fn new(config: SandboxConfig) -> Self {
        let spool: Arc<dyn OutputSpool> = Arc::new(FileSpool::new(&config));
        Self::with_spool(config, spool)
    }

    pub fn with_spool(config: SandboxConfig, spool: Arc<dyn OutputSpool>) -> Self {
        #[cfg(windows)]
        let _ = (config, spool);
        Self {
            #[cfg(unix)]
            config: Arc::new(config),
            #[cfg(unix)]
            spooler: StreamSpooler::new(spool),
        }
    }

    pub fn planned_isolation(profile: &SandboxProfile) -> SandboxIsolation {
        let available =
            cfg!(target_os = "macos") && crate::seatbelt::network_rules(&profile.network).is_ok();
        let level = if available {
            IsolationLevel::Enforced
        } else {
            IsolationLevel::Unverified
        };
        SandboxIsolation {
            backend: SandboxBackend::MacosSeatbelt,
            filesystem: level,
            network: level,
            syscall_filter: IsolationLevel::NotApplicable,
            process_limits: level,
            app_container: IsolationLevel::NotApplicable,
        }
    }
}

#[cfg(unix)]
impl SeatbeltExecutor {
    fn validate(&self, request: &ExecRequest) -> HarnessResult<(PathBuf, PathBuf)> {
        if !Path::new(&request.program).is_absolute() {
            return Err(HarnessError::invalid(format!(
                "program {:?} must be an absolute path",
                request.program
            )));
        }
        let program = Path::new(&request.program)
            .canonicalize()
            .map_err(|e| HarnessError::not_found(format!("program {}: {e}", request.program)))?;
        if !program.is_file() {
            return Err(HarnessError::invalid(format!(
                "program {} is not a file",
                request.program
            )));
        }
        let cwd = crate::fsutil::canonical_dir(&request.cwd)?;
        let mut roots = crate::seatbelt::canonical_roots(&request.profile.read_roots, "read")?;
        roots.extend(crate::seatbelt::canonical_roots(
            &request.profile.write_roots,
            "write",
        )?);
        if !roots.iter().any(|root| cwd.starts_with(root)) {
            return Err(HarnessError::denied(
                format!("exec cwd {}", request.cwd),
                "working directory is outside every sandbox root",
            ));
        }
        Ok((program, cwd))
    }

    pub(crate) async fn finish(
        &self,
        request: &ExecRequest,
        cwd: &Path,
        raw: crate::exec_unix::RawOutcome,
    ) -> HarnessResult<ExecResult> {
        let cap = request.profile.limits.max_output_bytes;
        let stderr_full = String::from_utf8_lossy(&raw.stderr.kept).into_owned();
        if raw.exit_code == 65 && stderr_full.contains("sandbox-exec:") {
            return Err(HarnessError::internal(format!(
                "seatbelt rejected the generated profile: {}",
                stderr_full.trim()
            )));
        }
        let mut violations = crate::seatbelt::stderr_violations(&stderr_full);
        for entry in raw.kernel_denials {
            if !violations.contains(&entry) {
                violations.push(entry);
            }
        }
        let failure =
            StackTraceParser.extract(&stderr_full, &crate::output::workspace_root(request, cwd));
        let memory = raw.memory_killed || crate::output::memory_exceeded(&stderr_full);
        if raw.timed_out && !violations.iter().any(|v| v == "wall_time_exceeded") {
            violations.push("wall_time_exceeded".to_string());
        }
        let streams = self
            .spooler
            .render_pair(&request.run_id, raw.stdout, raw.stderr, cap)
            .await?;
        Ok(ExecResult {
            exit_code: raw.exit_code,
            signal: raw.signal,
            stdout: streams.stdout,
            stderr: streams.stderr,
            stdout_handle: streams.stdout_handle,
            stderr_handle: streams.stderr_handle,
            timed_out: raw.timed_out,
            memory_exceeded: memory,
            wall_ms: raw.wall_ms,
            failure,
            sandbox_violations: violations,
            isolation: Self::planned_isolation(&request.profile),
            diagnostics: Vec::new(),
        })
    }
}

impl SandboxExecutor for SeatbeltExecutor {
    fn isolation(&self, profile: &SandboxProfile) -> SandboxIsolation {
        Self::planned_isolation(profile)
    }

    fn execute<'a>(&'a self, request: ExecRequest) -> BoxFuture<'a, HarnessResult<ExecResult>> {
        Box::pin(async move {
            match request.profile.kind {
                SandboxKind::Virtualization => {
                    return Err(HarnessError::unsupported(
                        "virtualization sandbox is not implemented",
                    ))
                }
                SandboxKind::Container => {
                    return Err(HarnessError::unsupported(
                        "container sandbox is not implemented",
                    ))
                }
                SandboxKind::Seatbelt => {}
            }
            #[cfg(windows)]
            return Err(HarnessError::unsupported("seatbelt sandbox requires macOS"));
            #[cfg(unix)]
            {
                if !cfg!(target_os = "macos") {
                    return Err(HarnessError::unsupported("seatbelt sandbox requires macOS"));
                }
                let (program, cwd) = self.validate(&request)?;
                let profile = crate::seatbelt::render(&request.profile, &program)?;
                let raw =
                    crate::exec_unix::launch(&self.config, &request, &program, &cwd, &profile)
                        .await?;
                self.finish(&request, &cwd, raw).await
            }
        })
    }
}

pub enum PlatformExecutor {
    MacOs(SeatbeltExecutor),
    Linux(crate::linux_bwrap::LinuxBwrapExecutor),
    Windows(crate::windows_job::WindowsJobExecutor),
}

impl PlatformExecutor {
    pub fn name(&self) -> &'static str {
        match self {
            PlatformExecutor::MacOs(_) => "macos-seatbelt",
            PlatformExecutor::Linux(_) => "linux-bwrap",
            PlatformExecutor::Windows(_) => "windows-job-object",
        }
    }
}

pub fn platform_isolation(profile: &SandboxProfile) -> SandboxIsolation {
    #[cfg(target_os = "macos")]
    {
        SeatbeltExecutor::planned_isolation(profile)
    }
    #[cfg(target_os = "linux")]
    {
        crate::linux_bwrap::bwrap_isolation(
            profile,
            crate::linux_bwrap::find_bwrap_binary().is_some(),
        )
    }
    #[cfg(target_os = "windows")]
    {
        crate::windows_job::windows_isolation(profile)
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
    {
        let _ = profile;
        SandboxIsolation::default()
    }
}

pub fn platform_executor(config: SandboxConfig) -> PlatformExecutor {
    #[cfg(target_os = "macos")]
    {
        PlatformExecutor::MacOs(SeatbeltExecutor::new(config))
    }
    #[cfg(target_os = "linux")]
    {
        PlatformExecutor::Linux(crate::linux_bwrap::LinuxBwrapExecutor::new(config))
    }
    #[cfg(target_os = "windows")]
    {
        PlatformExecutor::Windows(crate::windows_job::WindowsJobExecutor::new(config))
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
    {
        PlatformExecutor::MacOs(SeatbeltExecutor::new(config))
    }
}

impl SandboxExecutor for PlatformExecutor {
    fn isolation(&self, profile: &SandboxProfile) -> SandboxIsolation {
        match self {
            PlatformExecutor::MacOs(exec) => exec.isolation(profile),
            PlatformExecutor::Linux(exec) => exec.isolation(profile),
            PlatformExecutor::Windows(exec) => exec.isolation(profile),
        }
    }

    fn execute<'a>(&'a self, request: ExecRequest) -> BoxFuture<'a, HarnessResult<ExecResult>> {
        match self {
            PlatformExecutor::MacOs(exec) => exec.execute(request),
            PlatformExecutor::Linux(exec) => exec.execute(request),
            PlatformExecutor::Windows(exec) => exec.execute(request),
        }
    }
}

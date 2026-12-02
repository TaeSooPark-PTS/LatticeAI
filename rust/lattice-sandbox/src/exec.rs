#[cfg(unix)]
use std::path::{Path, PathBuf};
#[cfg(unix)]
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

#[cfg(unix)]
use lattice_harness_api::code::StackTraceExtractor;
use lattice_harness_api::code::{ExecRequest, ExecResult, SandboxExecutor, SandboxKind};
#[cfg(unix)]
use lattice_harness_api::ids::{RunId, ToolCallId};
#[cfg(unix)]
use lattice_harness_api::tool::OutputHandle;
use lattice_harness_api::tool::OutputSpool;
use lattice_harness_api::{BoxFuture, HarnessError, HarnessResult};

use crate::config::SandboxConfig;
use crate::spool::FileSpool;
#[cfg(unix)]
use crate::stacktrace::StackTraceParser;

pub struct SeatbeltExecutor {
    #[cfg(unix)]
    config: Arc<SandboxConfig>,
    #[cfg(unix)]
    spool: Arc<dyn OutputSpool>,
    #[cfg(unix)]
    sequence: AtomicU64,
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
            spool,
            #[cfg(unix)]
            sequence: AtomicU64::new(0),
        }
    }
}

#[cfg(unix)]
#[derive(Debug, Default)]
pub(crate) struct Captured {
    pub kept: Vec<u8>,
    pub total: u64,
}

#[cfg(unix)]
const MEMORY_MARKERS: &[&str] = &[
    "Cannot allocate memory",
    "MemoryError",
    "out of memory",
    "memory allocation of",
    "JavaScript heap out of memory",
    "std::bad_alloc",
];

#[cfg(unix)]
pub(crate) fn memory_exceeded(stderr: &str) -> bool {
    MEMORY_MARKERS.iter().any(|marker| stderr.contains(marker))
}

#[cfg(unix)]
fn head(text: &str, limit: usize) -> &str {
    if text.len() <= limit {
        return text;
    }
    let mut end = limit;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    &text[..end]
}

#[cfg(unix)]
impl SeatbeltExecutor {
    pub(crate) async fn render_stream(
        &self,
        run_id: &RunId,
        stream: &str,
        captured: Captured,
        cap: u64,
    ) -> HarnessResult<(String, Option<OutputHandle>)> {
        let full = String::from_utf8_lossy(&captured.kept).into_owned();
        if captured.total <= cap {
            return Ok((full, None));
        }
        let mut spooled = full.clone();
        let kept = captured.kept.len() as u64;
        if captured.total > kept {
            spooled.push_str(&format!(
                "\n[{} further bytes dropped beyond the spool ceiling]\n",
                captured.total - kept
            ));
        }
        let call = ToolCallId::new(format!(
            "exec-{}-{stream}",
            self.sequence.fetch_add(1, Ordering::Relaxed)
        ));
        let handle = self.spool.persist(run_id, &call, &spooled).await?;
        let mut shown = head(&full, cap as usize).to_string();
        shown.push_str(&format!(
            "\n[output truncated: {} bytes total; full output spooled as {}]",
            captured.total, handle.id
        ));
        Ok((shown, Some(handle)))
    }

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

    fn workspace_root(request: &ExecRequest, cwd: &Path) -> String {
        request
            .profile
            .write_roots
            .first()
            .and_then(|root| Path::new(root).canonicalize().ok())
            .unwrap_or_else(|| cwd.to_path_buf())
            .to_string_lossy()
            .into_owned()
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
        let failure = StackTraceParser.extract(&stderr_full, &Self::workspace_root(request, cwd));
        let memory = raw.memory_killed || memory_exceeded(&stderr_full);
        let (stdout, stdout_handle) = self
            .render_stream(&request.run_id, "stdout", raw.stdout, cap)
            .await?;
        let (stderr, stderr_handle) = self
            .render_stream(&request.run_id, "stderr", raw.stderr, cap)
            .await?;
        Ok(ExecResult {
            exit_code: raw.exit_code,
            signal: raw.signal,
            stdout,
            stderr,
            stdout_handle,
            stderr_handle,
            timed_out: raw.timed_out,
            memory_exceeded: memory,
            wall_ms: raw.wall_ms,
            failure,
            sandbox_violations: violations,
        })
    }
}

impl SandboxExecutor for SeatbeltExecutor {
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
    fn execute<'a>(&'a self, request: ExecRequest) -> BoxFuture<'a, HarnessResult<ExecResult>> {
        match self {
            PlatformExecutor::MacOs(exec) => exec.execute(request),
            PlatformExecutor::Linux(exec) => exec.execute(request),
            PlatformExecutor::Windows(exec) => exec.execute(request),
        }
    }
}

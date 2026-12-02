use std::sync::Arc;

use lattice_harness_api::code::{ExecRequest, ExecResult, SandboxExecutor, SandboxKind};
use lattice_harness_api::security::NetworkPolicy;
use lattice_harness_api::tool::OutputSpool;
use lattice_harness_api::{BoxFuture, HarnessError, HarnessResult};

use crate::config::SandboxConfig;
use crate::spool::FileSpool;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WindowsJobLimits {
    pub max_memory_bytes: u64,
    pub max_wall_seconds: u64,
    pub max_processes: u32,
    pub kill_on_job_close: bool,
    pub network_denied: bool,
    pub app_container_profile: String,
}

impl WindowsJobLimits {
    pub fn from_request(request: &ExecRequest) -> Self {
        let mem_mb = u64::from(request.profile.limits.memory_mb.max(64));
        Self {
            max_memory_bytes: mem_mb.saturating_mul(1024 * 1024),
            max_wall_seconds: (request.profile.limits.wall_ms.max(1000)) / 1000,
            max_processes: request.profile.limits.max_processes.max(1),
            kill_on_job_close: true,
            network_denied: matches!(request.profile.network, NetworkPolicy::DenyAll),
            app_container_profile: format!("lattice.sandbox.{}", request.run_id.0),
        }
    }
}

pub struct WindowsJobExecutor {
    _config: Arc<SandboxConfig>,
    _spool: Arc<dyn OutputSpool>,
}

impl WindowsJobExecutor {
    pub fn new(config: SandboxConfig) -> Self {
        let spool: Arc<dyn OutputSpool> = Arc::new(FileSpool::new(&config));
        Self::with_spool(config, spool)
    }

    pub fn with_spool(config: SandboxConfig, spool: Arc<dyn OutputSpool>) -> Self {
        Self {
            _config: Arc::new(config),
            _spool: spool,
        }
    }
}

impl SandboxExecutor for WindowsJobExecutor {
    fn execute<'a>(&'a self, request: ExecRequest) -> BoxFuture<'a, HarnessResult<ExecResult>> {
        Box::pin(async move {
            match request.profile.kind {
                SandboxKind::Virtualization => {
                    return Err(HarnessError::unsupported(
                        "virtualization sandbox is not implemented",
                    ))
                }
                SandboxKind::Container | SandboxKind::Seatbelt => {}
            }
            let limits = WindowsJobLimits::from_request(&request);
            #[cfg(not(target_os = "windows"))]
            {
                let _ = limits;
                Err(HarnessError::unsupported(
                    "windows job object sandbox requires Windows",
                ))
            }
            #[cfg(target_os = "windows")]
            {
                execute_with_job_object(&request, &limits).await
            }
        })
    }
}

#[cfg(target_os = "windows")]
struct OwnedJob(windows_sys::Win32::Foundation::HANDLE);

#[cfg(target_os = "windows")]
unsafe impl Send for OwnedJob {}

#[cfg(target_os = "windows")]
impl Drop for OwnedJob {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                windows_sys::Win32::Foundation::CloseHandle(self.0);
            }
        }
    }
}

#[cfg(target_os = "windows")]
async fn execute_with_job_object(
    request: &ExecRequest,
    limits: &WindowsJobLimits,
) -> HarnessResult<ExecResult> {
    use std::path::Path;
    use std::process::Stdio;
    use std::time::{Duration, Instant};

    use lattice_harness_api::code::StackTraceExtractor;
    use tokio::process::Command;
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JobObjectExtendedLimitInformation,
        SetInformationJobObject, TerminateJobObject, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
        JOB_OBJECT_LIMIT_ACTIVE_PROCESS, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
        JOB_OBJECT_LIMIT_PROCESS_MEMORY,
    };
    use windows_sys::Win32::System::Threading::{OpenProcess, PROCESS_ALL_ACCESS};

    let program = Path::new(&request.program);
    if !program.is_absolute() || !program.is_file() {
        return Err(HarnessError::invalid(format!(
            "program {} must be an existing absolute path",
            request.program
        )));
    }
    let cwd = crate::fsutil::canonical_dir(&request.cwd)?;
    let raw_job = unsafe { CreateJobObjectW(std::ptr::null(), std::ptr::null()) };
    if raw_job.is_null() {
        return Err(HarnessError::internal("CreateJobObjectW failed"));
    }
    let job = OwnedJob(raw_job);
    let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = unsafe { std::mem::zeroed() };
    info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE
        | JOB_OBJECT_LIMIT_PROCESS_MEMORY
        | JOB_OBJECT_LIMIT_ACTIVE_PROCESS;
    info.BasicLimitInformation.ActiveProcessLimit = limits.max_processes;
    info.ProcessMemoryLimit = limits.max_memory_bytes as usize;
    let configured = unsafe {
        SetInformationJobObject(
            job.0,
            JobObjectExtendedLimitInformation,
            (&raw const info).cast(),
            std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
        )
    };
    if configured == 0 {
        return Err(HarnessError::internal("SetInformationJobObject failed"));
    }
    let started = Instant::now();
    let mut cmd = Command::new(program);
    cmd.args(&request.args)
        .current_dir(&cwd)
        .env_clear()
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    for (key, value) in &request.profile.env {
        cmd.env(key, value);
    }
    let child = cmd.spawn().map_err(|error| {
        HarnessError::internal(format!("failed to spawn sandboxed child: {error}"))
    })?;
    if let Some(pid) = child.id() {
        let proc_handle = unsafe { OpenProcess(PROCESS_ALL_ACCESS, 0, pid) };
        if !proc_handle.is_null() {
            unsafe {
                AssignProcessToJobObject(job.0, proc_handle);
                CloseHandle(proc_handle);
            }
        }
    }
    let timeout = Duration::from_secs(limits.max_wall_seconds);
    let outcome = tokio::time::timeout(timeout, child.wait_with_output()).await;
    match outcome {
        Ok(Ok(out)) => {
            let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
            let stderr = String::from_utf8_lossy(&out.stderr).into_owned();
            let workspace_root = request
                .profile
                .write_roots
                .first()
                .cloned()
                .unwrap_or_else(|| cwd.to_string_lossy().into_owned());
            let failure = crate::stacktrace::StackTraceParser.extract(&stderr, &workspace_root);
            Ok(ExecResult {
                exit_code: out.status.code().unwrap_or(-1),
                signal: None,
                stdout,
                stderr,
                stdout_handle: None,
                stderr_handle: None,
                timed_out: false,
                memory_exceeded: false,
                wall_ms: started.elapsed().as_millis() as u64,
                failure,
                sandbox_violations: Vec::new(),
            })
        }
        Ok(Err(error)) => Err(HarnessError::internal(format!("wait failed: {error}"))),
        Err(_) => {
            unsafe {
                TerminateJobObject(job.0, 1);
            }
            Ok(ExecResult {
                exit_code: -1,
                signal: None,
                stdout: String::new(),
                stderr: "sandbox execution timed out".to_string(),
                stdout_handle: None,
                stderr_handle: None,
                timed_out: true,
                memory_exceeded: false,
                wall_ms: started.elapsed().as_millis() as u64,
                failure: None,
                sandbox_violations: vec!["wall_time_exceeded".to_string()],
            })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lattice_harness_api::code::SandboxProfile;
    use lattice_harness_api::ids::RunId;

    #[test]
    fn job_limits_derive_memory_timeout_and_app_container_from_profile() {
        let mut profile = SandboxProfile::workspace_default("C:\\work");
        profile.limits.memory_mb = 512;
        profile.limits.wall_ms = 15_000;
        profile.network = NetworkPolicy::DenyAll;
        let request = ExecRequest {
            run_id: RunId::new("run-win"),
            program: "C:\\Windows\\System32\\cmd.exe".into(),
            args: Vec::new(),
            cwd: "C:\\work".into(),
            stdin: None,
            profile,
        };
        let limits = WindowsJobLimits::from_request(&request);
        assert_eq!(limits.max_memory_bytes, 512 * 1024 * 1024);
        assert_eq!(limits.max_wall_seconds, 15);
        assert!(limits.kill_on_job_close);
        assert!(limits.network_denied);
        assert_eq!(limits.app_container_profile, "lattice.sandbox.run-win");
    }
}

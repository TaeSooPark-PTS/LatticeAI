use std::path::Path;
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use lattice_harness_api::code::ExecRequest;
use lattice_harness_api::{HarnessError, HarnessResult};
use tokio::io::AsyncWriteExt;

use crate::config::SandboxConfig;
use crate::limits::{self, RlimitPlan};
use crate::output::{drain, Captured};

pub(crate) struct RawOutcome {
    pub exit_code: i32,
    pub signal: Option<i32>,
    pub stdout: Captured,
    pub stderr: Captured,
    pub timed_out: bool,
    pub wall_ms: u64,
    pub kernel_denials: Vec<String>,
    pub memory_killed: bool,
}

fn spawn_memory_watchdog(
    pid: u32,
    limit: u64,
    tripped: Arc<AtomicBool>,
) -> tokio::task::JoinHandle<()> {
    lattice_base::resource::tasks::spawn(
        "sandbox.io",
        lattice_base::resource::WorkClass::current_or(
            lattice_base::resource::WorkClass::Foreground,
        ),
        async move {
            loop {
                match limits::resident_bytes(pid) {
                    Some(bytes) if bytes > limit => {
                        tripped.store(true, Ordering::SeqCst);
                        kill_group(pid);
                        return;
                    }
                    Some(_) => tokio::time::sleep(Duration::from_millis(25)).await,
                    None => return,
                }
            }
        },
    )
}

pub(crate) fn kill_group(pid: u32) {
    // SAFETY: Negating the child process group leader PID targets only the isolated process group created with `process_group(0)`.
    unsafe {
        libc::kill(-(pid as libc::pid_t), libc::SIGKILL);
    }
}

pub(crate) async fn launch(
    config: &SandboxConfig,
    request: &ExecRequest,
    program: &Path,
    cwd: &Path,
    profile: &str,
) -> HarnessResult<RawOutcome> {
    let plan = RlimitPlan::from_limits(&request.profile.limits, limits::user_process_count());
    let mut command = tokio::process::Command::from(lattice_base::sandbox_cmd::seatbelt_command(
        &config.sandbox_exec,
        profile,
        &[],
        program,
    ));
    command
        .args(&request.args)
        .current_dir(cwd)
        .env_clear()
        .envs(&request.profile.env)
        .stdin(if request.stdin.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .process_group(0)
        .kill_on_drop(true);
    // SAFETY: `limits::apply` invokes only async-signal-safe `setrlimit` syscalls without heap allocation.
    unsafe {
        command.pre_exec(move || limits::apply(&plan));
    }
    let started = Instant::now();
    let mut child = command.spawn().map_err(|e| {
        HarnessError::tool(
            "sandbox_exec",
            format!("failed to launch {}: {e}", config.sandbox_exec.display()),
            e.kind() == std::io::ErrorKind::WouldBlock,
        )
    })?;
    let pid = child.id().unwrap_or(0);
    let ceiling = config.spool_ceiling_bytes;
    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| HarnessError::internal("child stdout missing"))?;
    let stderr = child
        .stderr
        .take()
        .ok_or_else(|| HarnessError::internal("child stderr missing"))?;
    let tripped = Arc::new(AtomicBool::new(false));
    let memory_limit = u64::from(request.profile.limits.memory_mb.max(1)) * 1024 * 1024;
    let watchdog =
        (pid != 0).then(|| spawn_memory_watchdog(pid, memory_limit, Arc::clone(&tripped)));
    let stdout_task = lattice_base::resource::tasks::spawn(
        "sandbox.io",
        lattice_base::resource::WorkClass::current_or(
            lattice_base::resource::WorkClass::Foreground,
        ),
        drain(stdout, ceiling),
    );
    let stderr_task = lattice_base::resource::tasks::spawn(
        "sandbox.io",
        lattice_base::resource::WorkClass::current_or(
            lattice_base::resource::WorkClass::Foreground,
        ),
        drain(stderr, ceiling),
    );
    if let (Some(mut pipe), Some(input)) = (child.stdin.take(), request.stdin.clone()) {
        lattice_base::resource::tasks::spawn(
            "sandbox.io",
            lattice_base::resource::WorkClass::current_or(
                lattice_base::resource::WorkClass::Foreground,
            ),
            async move {
                let _ = pipe.write_all(input.as_bytes()).await;
                let _ = pipe.shutdown().await;
            },
        );
    }
    let wall = Duration::from_millis(request.profile.limits.wall_ms.max(1));
    let (status, timed_out) = match tokio::time::timeout(wall, child.wait()).await {
        Ok(status) => (status, false),
        Err(_) => {
            kill_group(pid);
            (child.wait().await, true)
        }
    };
    if let Some(watchdog) = watchdog {
        watchdog.abort();
    }
    let status = status.map_err(|e| HarnessError::internal(format!("wait for child: {e}")))?;
    kill_group(pid);
    let wall_ms = started.elapsed().as_millis() as u64;
    let join = |r: Result<Captured, tokio::task::JoinError>| r.unwrap_or_default();
    let stdout = join(stdout_task.await);
    let stderr = join(stderr_task.await);
    use std::os::unix::process::ExitStatusExt;
    let kernel_denials = if config.kernel_log_denials && pid != 0 {
        kernel_denials(pid, wall_ms).await
    } else {
        Vec::new()
    };
    Ok(RawOutcome {
        exit_code: status.code().unwrap_or(-1),
        signal: status.signal(),
        stdout,
        stderr,
        timed_out,
        wall_ms,
        kernel_denials,
        memory_killed: tripped.load(Ordering::SeqCst),
    })
}

async fn kernel_denials(pid: u32, wall_ms: u64) -> Vec<String> {
    let window = format!("{}s", wall_ms / 1000 + 5);
    let predicate = format!("sender == \"Sandbox\" AND eventMessage CONTAINS \"({pid}) deny\"");
    let mut command = tokio::process::Command::new("/usr/bin/log");
    command
        .args([
            "show",
            "--style",
            "compact",
            "--last",
            &window,
            "--predicate",
        ])
        .arg(predicate)
        .env_clear()
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    let Ok(child) = command.spawn() else {
        return Vec::new();
    };
    match tokio::time::timeout(Duration::from_secs(10), child.wait_with_output()).await {
        Ok(Ok(output)) => {
            crate::seatbelt::kernel_violations(&String::from_utf8_lossy(&output.stdout), pid)
        }
        _ => Vec::new(),
    }
}

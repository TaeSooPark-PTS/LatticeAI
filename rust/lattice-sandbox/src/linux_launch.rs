use std::os::fd::AsRawFd;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::{Duration, Instant};

use lattice_harness_api::code::ExecRequest;
use lattice_harness_api::security::NetworkPolicy;
use lattice_harness_api::{HarnessError, HarnessResult};
use tokio::io::AsyncWriteExt;

use crate::config::SandboxConfig;
use crate::limits::{self, RlimitPlan};
use crate::linux_bwrap::{build_bwrap_spec, find_bwrap_binary, RawBwrap};
use crate::output::{drain, Captured};
use crate::seccomp::{inherit_into_child, sealed_memfd, SeccompProgram};

pub(crate) fn validate(request: &ExecRequest) -> HarnessResult<(PathBuf, PathBuf)> {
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

pub(crate) async fn launch(
    config: &SandboxConfig,
    request: &ExecRequest,
    program: &Path,
    cwd: &Path,
) -> HarnessResult<RawBwrap> {
    let bwrap = find_bwrap_binary().ok_or_else(|| {
        HarnessError::not_found(
            "bubblewrap (bwrap) is not installed in /usr/bin/bwrap, /bin/bwrap or /usr/local/bin/bwrap",
        )
    })?;
    let deny_inet = matches!(request.profile.network, NetworkPolicy::DenyAll);
    let filter = SeccompProgram::native(deny_inet)?;
    let memfd = sealed_memfd(&filter.to_bytes())?;
    let seccomp_fd = memfd.as_raw_fd();
    let spec = build_bwrap_spec(request, program, cwd, Some(seccomp_fd))?;
    let plan = RlimitPlan::from_limits(&request.profile.limits, 0);
    let mut command = tokio::process::Command::new(&bwrap);
    command
        .args(&spec.args)
        .env_clear()
        .stdin(if request.stdin.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .process_group(0)
        .kill_on_drop(true);
    // SAFETY: Both `inherit_into_child` (`fcntl`) and `limits::apply_resource_limits` (`setrlimit`) are async-signal-safe and allocate nothing.
    unsafe {
        command.pre_exec(move || {
            inherit_into_child(seccomp_fd)?;
            limits::apply_resource_limits(&plan)
        });
    }
    let started = Instant::now();
    let spawned = command.spawn();
    drop(memfd);
    let mut child =
        spawned.map_err(|e| HarnessError::internal(format!("failed to spawn bwrap: {e}")))?;
    let pid = child.id().unwrap_or(0);
    let ceiling = config.spool_ceiling_bytes;
    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| HarnessError::internal("bwrap stdout missing"))?;
    let stderr = child
        .stderr
        .take()
        .ok_or_else(|| HarnessError::internal("bwrap stderr missing"))?;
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
            if pid != 0 {
                crate::exec_unix::kill_group(pid);
            }
            (child.wait().await, true)
        }
    };
    let status = status.map_err(|e| HarnessError::internal(format!("bwrap wait failed: {e}")))?;
    if pid != 0 {
        crate::exec_unix::kill_group(pid);
    }
    let join = |r: Result<Captured, tokio::task::JoinError>| r.unwrap_or_default();
    let stdout = join(stdout_task.await);
    let stderr = join(stderr_task.await);
    let stderr_text = String::from_utf8_lossy(&stderr.kept);
    if status.code() == Some(1) && stderr_text.starts_with("bwrap:") {
        return Err(HarnessError::internal(format!(
            "bubblewrap could not set up the sandbox: {}",
            stderr_text.trim()
        )));
    }
    use std::os::unix::process::ExitStatusExt;
    Ok(RawBwrap {
        exit_code: status.code().unwrap_or(-1),
        signal: status.signal(),
        stdout,
        stderr,
        timed_out,
        wall_ms: started.elapsed().as_millis() as u64,
    })
}

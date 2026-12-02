use std::path::{Path, PathBuf};
use std::sync::Arc;

use lattice_harness_api::code::{ExecRequest, ExecResult, SandboxExecutor, SandboxKind};
use lattice_harness_api::security::NetworkPolicy;
use lattice_harness_api::tool::OutputSpool;
use lattice_harness_api::{BoxFuture, HarnessError, HarnessResult};

use crate::config::SandboxConfig;
use crate::spool::FileSpool;

pub const FIXED_BWRAP_PATHS: [&str; 3] = ["/usr/bin/bwrap", "/bin/bwrap", "/usr/local/bin/bwrap"];

const SYSTEM_RO_DIRS: [&str; 6] = [
    "/usr",
    "/lib",
    "/lib64",
    "/bin",
    "/sbin",
    "/etc/alternatives",
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BwrapSpec {
    pub args: Vec<String>,
    pub seccomp_required: bool,
    pub network_isolated: bool,
}

pub fn build_bwrap_spec(
    request: &ExecRequest,
    program: &Path,
    cwd: &Path,
) -> HarnessResult<BwrapSpec> {
    let mut args = vec![
        "--unshare-all".to_string(),
        "--die-with-parent".to_string(),
        "--new-session".to_string(),
        "--proc".to_string(),
        "/proc".to_string(),
        "--dev".to_string(),
        "/dev".to_string(),
        "--tmpfs".to_string(),
        "/tmp".to_string(),
        "--clearenv".to_string(),
    ];
    let network_isolated = matches!(request.profile.network, NetworkPolicy::DenyAll);
    if !network_isolated {
        args.push("--share-net".to_string());
    }
    for dir in SYSTEM_RO_DIRS {
        if Path::new(dir).exists() {
            args.push("--ro-bind".to_string());
            args.push(dir.to_string());
            args.push(dir.to_string());
        }
    }
    for root in &request.profile.read_roots {
        let canonical = Path::new(root)
            .canonicalize()
            .unwrap_or_else(|_| PathBuf::from(root));
        let text = canonical.to_string_lossy().into_owned();
        args.push("--ro-bind".to_string());
        args.push(text.clone());
        args.push(text);
    }
    for root in &request.profile.write_roots {
        let canonical = Path::new(root)
            .canonicalize()
            .unwrap_or_else(|_| PathBuf::from(root));
        let text = canonical.to_string_lossy().into_owned();
        args.push("--bind".to_string());
        args.push(text.clone());
        args.push(text);
    }
    args.push("--chdir".to_string());
    args.push(cwd.to_string_lossy().into_owned());
    args.push("--setenv".to_string());
    args.push("PATH".to_string());
    args.push("/usr/local/bin:/usr/bin:/bin".to_string());
    args.push("--setenv".to_string());
    args.push("TMPDIR".to_string());
    args.push("/tmp".to_string());
    for (key, value) in &request.profile.env {
        args.push("--setenv".to_string());
        args.push(key.clone());
        args.push(value.clone());
    }
    args.push("--".to_string());
    args.push(program.to_string_lossy().into_owned());
    args.extend(request.args.iter().cloned());
    Ok(BwrapSpec {
        args,
        seccomp_required: true,
        network_isolated,
    })
}

pub fn find_bwrap_binary() -> Option<PathBuf> {
    FIXED_BWRAP_PATHS
        .iter()
        .map(PathBuf::from)
        .find(|path| path.is_file())
}

pub struct LinuxBwrapExecutor {
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    config: Arc<SandboxConfig>,
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    spool: Arc<dyn OutputSpool>,
}

impl LinuxBwrapExecutor {
    pub fn new(config: SandboxConfig) -> Self {
        let spool: Arc<dyn OutputSpool> = Arc::new(FileSpool::new(&config));
        Self::with_spool(config, spool)
    }

    pub fn with_spool(config: SandboxConfig, spool: Arc<dyn OutputSpool>) -> Self {
        Self {
            config: Arc::new(config),
            spool,
        }
    }
}

impl SandboxExecutor for LinuxBwrapExecutor {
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
            #[cfg(not(target_os = "linux"))]
            {
                let _ = request;
                Err(HarnessError::unsupported(
                    "linux bwrap sandbox requires Linux",
                ))
            }
            #[cfg(target_os = "linux")]
            {
                use std::process::Stdio;
                use std::time::{Duration, Instant};

                use lattice_harness_api::code::StackTraceExtractor;
                use tokio::process::Command;

                let bwrap = find_bwrap_binary().ok_or_else(|| {
                    HarnessError::not_found(
                        "bubblewrap (bwrap) is not installed in /usr/bin/bwrap or /bin/bwrap",
                    )
                })?;
                let program = Path::new(&request.program).canonicalize().map_err(|e| {
                    HarnessError::not_found(format!("program {}: {e}", request.program))
                })?;
                let cwd = crate::fsutil::canonical_dir(&request.cwd)?;
                let spec = build_bwrap_spec(&request, &program, &cwd)?;
                let started = Instant::now();
                let mut cmd = Command::new(&bwrap);
                cmd.args(&spec.args)
                    .stdin(Stdio::null())
                    .stdout(Stdio::piped())
                    .stderr(Stdio::piped())
                    .kill_on_drop(true);
                let child = cmd
                    .spawn()
                    .map_err(|e| HarnessError::internal(format!("failed to spawn bwrap: {e}")))?;
                let timeout = Duration::from_millis(request.profile.limits.wall_ms.max(1000));
                let output = match tokio::time::timeout(timeout, child.wait_with_output()).await {
                    Ok(Ok(out)) => (out, false),
                    Ok(Err(e)) => {
                        return Err(HarnessError::internal(format!("bwrap wait failed: {e}")))
                    }
                    Err(_) => {
                        return Ok(ExecResult {
                            exit_code: -1,
                            signal: Some(9),
                            stdout: String::new(),
                            stderr: "sandbox execution timed out".to_string(),
                            stdout_handle: None,
                            stderr_handle: None,
                            timed_out: true,
                            memory_exceeded: false,
                            wall_ms: started.elapsed().as_millis() as u64,
                            failure: None,
                            sandbox_violations: vec!["wall_time_exceeded".to_string()],
                        });
                    }
                };
                let (out, timed_out) = output;
                let stdout_text = String::from_utf8_lossy(&out.stdout).into_owned();
                let stderr_text = String::from_utf8_lossy(&out.stderr).into_owned();
                let workspace_root = request
                    .profile
                    .write_roots
                    .first()
                    .cloned()
                    .unwrap_or_else(|| cwd.to_string_lossy().into_owned());
                let failure =
                    crate::stacktrace::StackTraceParser.extract(&stderr_text, &workspace_root);
                Ok(ExecResult {
                    exit_code: out.status.code().unwrap_or(-1),
                    signal: None,
                    stdout: stdout_text,
                    stderr: stderr_text,
                    stdout_handle: None,
                    stderr_handle: None,
                    timed_out,
                    memory_exceeded: false,
                    wall_ms: started.elapsed().as_millis() as u64,
                    failure,
                    sandbox_violations: Vec::new(),
                })
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lattice_harness_api::code::SandboxProfile;
    use lattice_harness_api::ids::RunId;

    #[test]
    fn bwrap_spec_isolates_namespaces_and_binds_roots() {
        let dir = tempfile::tempdir().expect("dir");
        let ro = dir.path().join("ro");
        let rw = dir.path().join("rw");
        std::fs::create_dir_all(&ro).expect("ro");
        std::fs::create_dir_all(&rw).expect("rw");
        let mut profile = SandboxProfile::workspace_default(rw.to_string_lossy().into_owned());
        profile.read_roots = vec![ro.to_string_lossy().into_owned()];
        profile.write_roots = vec![rw.to_string_lossy().into_owned()];
        profile.network = NetworkPolicy::DenyAll;
        profile.env.insert("CUSTOM".into(), "1".into());
        let request = ExecRequest {
            run_id: RunId::new("run-1"),
            program: "/bin/echo".into(),
            args: vec!["hello".into()],
            cwd: rw.to_string_lossy().into_owned(),
            stdin: None,
            profile,
        };
        let spec = build_bwrap_spec(&request, Path::new("/bin/echo"), &rw).expect("spec");
        assert!(spec.network_isolated);
        assert!(spec.seccomp_required);
        assert!(spec.args.contains(&"--unshare-all".to_string()));
        assert!(spec.args.contains(&"--die-with-parent".to_string()));
        assert!(spec.args.contains(&"--clearenv".to_string()));
        assert!(!spec.args.contains(&"--share-net".to_string()));
        assert!(spec.args.contains(&"--ro-bind".to_string()));
        assert!(spec.args.contains(&"--bind".to_string()));
        assert!(spec.args.contains(&"CUSTOM".to_string()));
    }
}

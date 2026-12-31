use std::path::{Path, PathBuf};
use std::sync::Arc;

use lattice_base::sandbox_cmd::{
    bwrap_base_args, bwrap_ro_bind_args, is_loopback_host, ExternalModelRootsConfig,
};
use lattice_harness_api::code::{
    ExecRequest, ExecResult, SandboxExecutor, SandboxKind, SandboxProfile,
};
use lattice_harness_api::sandbox::{IsolationLevel, SandboxBackend, SandboxIsolation};
use lattice_harness_api::security::NetworkPolicy;
use lattice_harness_api::tool::OutputSpool;
use lattice_harness_api::{BoxFuture, HarnessError, HarnessResult};

use crate::config::SandboxConfig;
#[cfg(any(target_os = "linux", test))]
use crate::output::{Captured, StreamSpooler};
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
    pub seccomp_fd: Option<i32>,
    pub network_isolated: bool,
}

fn bind_args(
    args: &mut Vec<String>,
    flag: &str,
    roots: &[String],
    kind: &str,
) -> HarnessResult<Vec<PathBuf>> {
    let canonical = crate::seatbelt::canonical_roots(roots, kind)?;
    for path in &canonical {
        let text = path.to_string_lossy().into_owned();
        args.push(flag.to_string());
        args.push(text.clone());
        args.push(text);
    }
    Ok(canonical)
}

fn network_policy_supported(policy: &NetworkPolicy) -> bool {
    match policy {
        NetworkPolicy::DenyAll | NetworkPolicy::LoopbackOnly => true,
        NetworkPolicy::Allowlist { hosts } => hosts.iter().all(|h| is_loopback_host(h)),
    }
}

pub fn build_bwrap_spec(
    request: &ExecRequest,
    program: &Path,
    cwd: &Path,
    seccomp_fd: Option<i32>,
) -> HarnessResult<BwrapSpec> {
    build_bwrap_spec_with_model_roots(
        request,
        program,
        cwd,
        seccomp_fd,
        &[],
        &ExternalModelRootsConfig::default(),
    )
}

pub fn build_bwrap_spec_with_model_roots(
    request: &ExecRequest,
    program: &Path,
    cwd: &Path,
    seccomp_fd: Option<i32>,
    external_model_roots: &[String],
    model_policy: &ExternalModelRootsConfig,
) -> HarnessResult<BwrapSpec> {
    if !network_policy_supported(&request.profile.network) {
        return Err(HarnessError::unsupported(
            "linux bwrap cannot enforce non-loopback host allowlist without egress gateway",
        ));
    }
    let validated_models =
        crate::seatbelt::validated_external_model_roots(external_model_roots, model_policy)?;
    let mut args = bwrap_base_args(true);
    let network_isolated = true;
    for dir in SYSTEM_RO_DIRS {
        if Path::new(dir).exists() {
            args.push("--ro-bind".to_string());
            args.push(dir.to_string());
            args.push(dir.to_string());
        }
    }
    let bound_ro = bind_args(&mut args, "--ro-bind", &request.profile.read_roots, "read")?;
    let extra_models: Vec<PathBuf> = validated_models
        .into_iter()
        .filter(|path| !bound_ro.contains(path))
        .collect();
    args.extend(bwrap_ro_bind_args(&extra_models));
    let _ = bind_args(&mut args, "--bind", &request.profile.write_roots, "write")?;
    args.push("--chdir".to_string());
    args.push(cwd.to_string_lossy().into_owned());
    for (key, value) in [("PATH", "/usr/local/bin:/usr/bin:/bin"), ("TMPDIR", "/tmp")] {
        args.push("--setenv".to_string());
        args.push(key.to_string());
        args.push(value.to_string());
    }
    for (key, value) in &request.profile.env {
        args.push("--setenv".to_string());
        args.push(key.clone());
        args.push(value.clone());
    }
    if let Some(fd) = seccomp_fd {
        args.push("--seccomp".to_string());
        args.push(fd.to_string());
    }
    args.push("--".to_string());
    args.push(program.to_string_lossy().into_owned());
    args.extend(request.args.iter().cloned());
    Ok(BwrapSpec {
        args,
        seccomp_required: true,
        seccomp_fd,
        network_isolated,
    })
}

pub fn find_bwrap_binary() -> Option<PathBuf> {
    FIXED_BWRAP_PATHS
        .iter()
        .map(PathBuf::from)
        .find(|path| path.is_file())
}

pub fn bwrap_isolation(profile: &SandboxProfile, bwrap_available: bool) -> SandboxIsolation {
    let native = cfg!(target_os = "linux")
        && bwrap_available
        && crate::seccomp::SeccompArch::native().is_some();
    let level = |ok: bool| {
        if ok {
            IsolationLevel::Enforced
        } else {
            IsolationLevel::Unverified
        }
    };
    let network_ok = network_policy_supported(&profile.network);
    SandboxIsolation {
        backend: SandboxBackend::LinuxBwrap,
        filesystem: level(native),
        network: level(native && network_ok),
        syscall_filter: level(native),
        process_limits: level(native),
        app_container: IsolationLevel::NotApplicable,
    }
}

#[cfg(any(target_os = "linux", test))]
pub(crate) fn bwrap_violations(timed_out: bool, memory: bool, stderr: &str) -> Vec<String> {
    let mut violations = crate::seatbelt::stderr_violations(stderr);
    if timed_out {
        violations.push("wall_time_exceeded".to_string());
    }
    if memory {
        violations.push("memory_exceeded".to_string());
    }
    violations
}

pub struct LinuxBwrapExecutor {
    config: Arc<SandboxConfig>,
    #[cfg(any(target_os = "linux", test))]
    spooler: StreamSpooler,
}

impl LinuxBwrapExecutor {
    pub fn new(config: SandboxConfig) -> Self {
        let spool: Arc<dyn OutputSpool> = Arc::new(FileSpool::new(&config));
        Self::with_spool(config, spool)
    }

    pub fn with_spool(config: SandboxConfig, spool: Arc<dyn OutputSpool>) -> Self {
        #[cfg(not(any(target_os = "linux", test)))]
        let _ = spool;
        Self {
            config: Arc::new(config),
            #[cfg(any(target_os = "linux", test))]
            spooler: StreamSpooler::new(spool),
        }
    }
}

#[cfg(any(target_os = "linux", test))]
impl LinuxBwrapExecutor {
    pub(crate) async fn finish(
        &self,
        request: &ExecRequest,
        cwd: &Path,
        raw: RawBwrap,
    ) -> HarnessResult<ExecResult> {
        use lattice_harness_api::code::StackTraceExtractor;

        let stderr_full = String::from_utf8_lossy(&raw.stderr.kept).into_owned();
        let failure = crate::stacktrace::StackTraceParser
            .extract(&stderr_full, &crate::output::workspace_root(request, cwd));
        let memory = crate::output::memory_exceeded(&stderr_full);
        let violations = bwrap_violations(raw.timed_out, memory, &stderr_full);
        let streams = self
            .spooler
            .render_pair(
                &request.run_id,
                raw.stdout,
                raw.stderr,
                request.profile.limits.max_output_bytes,
            )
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
            isolation: bwrap_isolation(&request.profile, true),
            diagnostics: Vec::new(),
        })
    }
}

#[cfg(any(target_os = "linux", test))]
pub(crate) struct RawBwrap {
    pub exit_code: i32,
    pub signal: Option<i32>,
    pub stdout: Captured,
    pub stderr: Captured,
    pub timed_out: bool,
    pub wall_ms: u64,
}

impl SandboxExecutor for LinuxBwrapExecutor {
    fn isolation(&self, profile: &SandboxProfile) -> SandboxIsolation {
        bwrap_isolation(profile, find_bwrap_binary().is_some())
    }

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
                let _ = (&self.config, &request);
                Err(HarnessError::unsupported(
                    "linux bwrap sandbox requires Linux",
                ))
            }
            #[cfg(target_os = "linux")]
            {
                let (program, cwd) = crate::linux_launch::validate(&request)?;
                let raw =
                    crate::linux_launch::launch(&self.config, &request, &program, &cwd).await?;
                self.finish(&request, &cwd, raw).await
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lattice_harness_api::code::SandboxProfile;
    use lattice_harness_api::ids::RunId;
    use lattice_harness_api::tool::OutputHandle;

    fn request_in(rw: &Path, ro: &Path) -> ExecRequest {
        let mut profile = SandboxProfile::workspace_default(rw.to_string_lossy().into_owned());
        profile.read_roots = vec![ro.to_string_lossy().into_owned()];
        profile.write_roots = vec![rw.to_string_lossy().into_owned()];
        profile.network = NetworkPolicy::DenyAll;
        profile.env.insert("CUSTOM".into(), "1".into());
        ExecRequest {
            run_id: RunId::new("run-1"),
            program: "/bin/echo".into(),
            args: vec!["hello".into()],
            cwd: rw.to_string_lossy().into_owned(),
            stdin: None,
            profile,
        }
    }

    #[test]
    fn bwrap_spec_isolates_namespaces_and_binds_roots() {
        let dir = tempfile::tempdir().expect("dir");
        let ro = dir.path().join("ro");
        let rw = dir.path().join("rw");
        std::fs::create_dir_all(&ro).expect("ro");
        std::fs::create_dir_all(&rw).expect("rw");
        let request = request_in(&rw, &ro);
        let spec = build_bwrap_spec(&request, Path::new("/bin/echo"), &rw, None).expect("spec");
        assert!(spec.network_isolated);
        assert!(spec.seccomp_required);
        assert!(spec.args.contains(&"--unshare-all".to_string()));
        assert!(spec.args.contains(&"--die-with-parent".to_string()));
        assert!(spec.args.contains(&"--clearenv".to_string()));
        assert!(!spec.args.contains(&"--share-net".to_string()));
        assert!(spec.args.contains(&"--ro-bind".to_string()));
        assert!(spec.args.contains(&"--bind".to_string()));
        assert!(spec.args.contains(&"CUSTOM".to_string()));
        assert!(!spec.args.contains(&"--seccomp".to_string()));
    }

    #[test]
    fn seccomp_fd_is_passed_before_the_program_separator() {
        let dir = tempfile::tempdir().expect("dir");
        let request = request_in(dir.path(), dir.path());
        let spec =
            build_bwrap_spec(&request, Path::new("/bin/echo"), dir.path(), Some(7)).expect("spec");
        assert_eq!(spec.seccomp_fd, Some(7));
        let flag = spec
            .args
            .iter()
            .position(|arg| arg == "--seccomp")
            .expect("--seccomp present");
        assert_eq!(spec.args[flag + 1], "7");
        let separator = spec.args.iter().position(|arg| arg == "--").expect("--");
        assert!(flag < separator);
        assert_eq!(spec.args[separator + 1], "/bin/echo");
        assert_eq!(spec.args.last().map(String::as_str), Some("hello"));
    }

    #[test]
    fn loopback_keeps_private_netns_and_non_loopback_allowlist_is_rejected() {
        let dir = tempfile::tempdir().expect("dir");
        let mut request = request_in(dir.path(), dir.path());
        request.profile.network = NetworkPolicy::LoopbackOnly;
        let spec = build_bwrap_spec(&request, Path::new("/bin/echo"), dir.path(), None)
            .expect("loopback spec");
        assert!(spec.network_isolated);
        assert!(!spec.args.contains(&"--share-net".to_string()));

        request.profile.network = NetworkPolicy::Allowlist {
            hosts: vec!["127.0.0.1:4825".into(), "localhost:8080".into()],
        };
        let loopback_allow = build_bwrap_spec(&request, Path::new("/bin/echo"), dir.path(), None)
            .expect("loopback allowlist spec");
        assert!(loopback_allow.network_isolated);
        assert!(!loopback_allow.args.contains(&"--share-net".to_string()));

        request.profile.network = NetworkPolicy::Allowlist {
            hosts: vec!["example.com".into()],
        };
        let err = build_bwrap_spec(&request, Path::new("/bin/echo"), dir.path(), None)
            .expect_err("non-loopback allowlist must be rejected without --share-net");
        assert!(err.to_string().contains("non-loopback host allowlist"));
        let isolation = bwrap_isolation(&request.profile, true);
        assert_eq!(isolation.network, IsolationLevel::Unverified);
        assert!(isolation.unmet().contains(&"network"));
    }

    #[test]
    fn isolation_plan_requires_bwrap_and_reports_seccomp() {
        let profile = SandboxProfile::workspace_default("/work");
        let missing = bwrap_isolation(&profile, false);
        assert_eq!(missing.backend, SandboxBackend::LinuxBwrap);
        assert_eq!(missing.filesystem, IsolationLevel::Unverified);
        assert!(!missing.unmet().is_empty());
        let present = bwrap_isolation(&profile, true);
        if cfg!(target_os = "linux") {
            assert_eq!(present.syscall_filter, IsolationLevel::Enforced);
            assert!(present.unmet().is_empty());
        } else {
            assert_eq!(present.syscall_filter, IsolationLevel::Unverified);
        }
        assert_eq!(present.app_container, IsolationLevel::NotApplicable);
    }

    #[test]
    fn violations_record_timeouts_memory_and_permission_denials() {
        let violations = bwrap_violations(true, true, "cat: /etc/shadow: Operation not permitted");
        assert!(violations
            .iter()
            .any(|v| v.contains("Operation not permitted")));
        assert!(violations.contains(&"wall_time_exceeded".to_string()));
        assert!(violations.contains(&"memory_exceeded".to_string()));
        assert!(bwrap_violations(false, false, "ok").is_empty());
    }

    struct MemorySpool;

    impl OutputSpool for MemorySpool {
        fn persist<'a>(
            &'a self,
            run_id: &'a RunId,
            call_id: &'a lattice_harness_api::ids::ToolCallId,
            content: &'a str,
        ) -> BoxFuture<'a, HarnessResult<OutputHandle>> {
            let bytes = content.len() as u64;
            let id = format!("{}/{}", run_id.as_str(), call_id.as_str());
            Box::pin(async move {
                Ok(OutputHandle {
                    id: lattice_harness_api::ids::HandleId::new(id),
                    path: "/spool".into(),
                    bytes,
                    sha256: String::new(),
                    media_type: "text/plain".into(),
                })
            })
        }
    }

    #[tokio::test]
    async fn oversized_output_is_spooled_with_handles() {
        let dir = tempfile::tempdir().expect("dir");
        let executor =
            LinuxBwrapExecutor::with_spool(SandboxConfig::new(dir.path()), Arc::new(MemorySpool));
        let mut request = request_in(dir.path(), dir.path());
        request.profile.limits.max_output_bytes = 8;
        let mut stdout = Captured::default();
        stdout.push(&[b'a'; 32], 1024);
        let mut stderr = Captured::default();
        stderr.push(&[b'b'; 40], 1024);
        let raw = RawBwrap {
            exit_code: 0,
            signal: None,
            stdout,
            stderr,
            timed_out: false,
            wall_ms: 3,
        };
        let result = executor
            .finish(&request, dir.path(), raw)
            .await
            .expect("finish");
        assert_eq!(result.stdout_handle.expect("stdout handle").bytes, 32);
        assert_eq!(result.stderr_handle.expect("stderr handle").bytes, 40);
        assert!(result.stdout.contains("output truncated: 32 bytes total"));
        assert_eq!(result.isolation.backend, SandboxBackend::LinuxBwrap);
    }

    #[tokio::test]
    async fn non_linux_hosts_refuse_bwrap_execution() {
        let dir = tempfile::tempdir().expect("dir");
        let executor = LinuxBwrapExecutor::new(SandboxConfig::new(dir.path()));
        let mut request = request_in(dir.path(), dir.path());
        request.profile.kind = SandboxKind::Virtualization;
        assert!(executor.execute(request.clone()).await.is_err());
        if !cfg!(target_os = "linux") {
            request.profile.kind = SandboxKind::Container;
            let error = executor.execute(request).await.expect_err("non-linux");
            assert!(error.to_string().contains("requires Linux"));
        }
    }

    #[test]
    fn bwrap_mounts_external_model_roots_read_only_and_rejects_escapes() {
        let dir = tempfile::tempdir().expect("dir");
        let work = dir.path().join("work");
        let home = dir.path().join("home");
        let lmstudio = home
            .join(".cache")
            .join("lm-studio")
            .join("models")
            .join("gemma");
        let custom = dir.path().join("custom").join("mistral");
        let downloads = home.join("Downloads").join("model");
        let outside = dir.path().join("outside");
        for path in [&work, &lmstudio, &custom, &downloads, &outside] {
            std::fs::create_dir_all(path).expect("mkdir");
        }
        let request = request_in(&work, &work);
        let policy = ExternalModelRootsConfig {
            home_dir: Some(home.clone()),
            custom_dirs: vec![dir.path().join("custom")],
            include_downloads: false,
            ..ExternalModelRootsConfig::default()
        };
        let spec = build_bwrap_spec_with_model_roots(
            &request,
            Path::new("/bin/echo"),
            &work,
            None,
            &[
                lmstudio.to_string_lossy().into_owned(),
                custom.to_string_lossy().into_owned(),
            ],
            &policy,
        )
        .expect("allowed external roots");

        let has_bind = |flag: &str, path: &Path| {
            let text = path
                .canonicalize()
                .expect("canon")
                .to_string_lossy()
                .into_owned();
            spec.args
                .windows(3)
                .any(|w| w[0] == flag && w[1] == text && w[2] == text)
        };
        assert!(has_bind("--ro-bind", &lmstudio));
        assert!(has_bind("--ro-bind", &custom));
        assert!(!has_bind("--bind", &lmstudio));
        assert!(!has_bind("--bind", &custom));

        let outside_err = build_bwrap_spec_with_model_roots(
            &request,
            Path::new("/bin/echo"),
            &work,
            None,
            &[outside.to_string_lossy().into_owned()],
            &policy,
        )
        .expect_err("outside path rejected");
        assert!(matches!(outside_err, HarnessError::PolicyDenied { .. }));

        let dl_err = build_bwrap_spec_with_model_roots(
            &request,
            Path::new("/bin/echo"),
            &work,
            None,
            &[downloads.to_string_lossy().into_owned()],
            &policy,
        )
        .expect_err("downloads rejected without opt-in");
        assert!(matches!(dl_err, HarnessError::PolicyDenied { .. }));

        let traversal = custom.join("..").join("..").join("outside");
        let traversal_err = build_bwrap_spec_with_model_roots(
            &request,
            Path::new("/bin/echo"),
            &work,
            None,
            &[traversal.to_string_lossy().into_owned()],
            &policy,
        )
        .expect_err("traversal rejected");
        assert!(matches!(traversal_err, HarnessError::InvalidInput { .. }));

        #[cfg(unix)]
        {
            let escape_link = lmstudio.join("escape");
            std::os::unix::fs::symlink(&outside, &escape_link).expect("symlink");
            let link_err = build_bwrap_spec_with_model_roots(
                &request,
                Path::new("/bin/echo"),
                &work,
                None,
                &[escape_link.to_string_lossy().into_owned()],
                &policy,
            )
            .expect_err("symlink escape rejected");
            assert!(matches!(link_err, HarnessError::PolicyDenied { .. }));
        }

        let mut opted_in = policy;
        opted_in.include_downloads = true;
        let dl_spec = build_bwrap_spec_with_model_roots(
            &request,
            Path::new("/bin/echo"),
            &work,
            None,
            &[downloads.to_string_lossy().into_owned()],
            &opted_in,
        )
        .expect("downloads allowed when opted in");
        let dl_text = downloads
            .canonicalize()
            .expect("canon")
            .to_string_lossy()
            .into_owned();
        assert!(dl_spec
            .args
            .windows(3)
            .any(|w| w[0] == "--ro-bind" && w[1] == dl_text && w[2] == dl_text));
        assert!(!dl_spec
            .args
            .windows(3)
            .any(|w| w[0] == "--bind" && w[1] == dl_text && w[2] == dl_text));
    }

    #[test]
    fn bwrap_rejects_root_and_traversal_in_profile_roots() {
        let dir = tempfile::tempdir().expect("dir");
        let mut request = request_in(dir.path(), dir.path());
        let fs_root = dir
            .path()
            .ancestors()
            .last()
            .expect("filesystem root")
            .to_string_lossy()
            .into_owned();
        request.profile.read_roots = vec![fs_root];
        assert!(matches!(
            build_bwrap_spec(&request, Path::new("/bin/echo"), dir.path(), None),
            Err(HarnessError::PolicyDenied { .. })
        ));
        request.profile.read_roots = vec![dir.path().join("..").to_string_lossy().into_owned()];
        assert!(matches!(
            build_bwrap_spec(&request, Path::new("/bin/echo"), dir.path(), None),
            Err(HarnessError::InvalidInput { .. })
        ));
    }
}

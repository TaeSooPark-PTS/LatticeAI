use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use lattice_harness_api::code::{
    ExecRequest, ExecResult, SandboxExecutor, SandboxKind, SandboxProfile,
};
use lattice_harness_api::sandbox::{IsolationLevel, SandboxBackend, SandboxIsolation};
use lattice_harness_api::security::NetworkPolicy;
use lattice_harness_api::tool::OutputSpool;
use lattice_harness_api::{BoxFuture, HarnessError, HarnessResult};

use crate::config::SandboxConfig;
#[cfg(any(target_os = "windows", test))]
use crate::output::{Captured, StreamSpooler};
use crate::spool::FileSpool;

const APP_CONTAINER_NAME_MAX: usize = 64;
const APP_CONTAINER_PREFIX: &str = "lattice.sandbox.";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WindowsJobLimits {
    pub max_memory_bytes: u64,
    pub max_wall_seconds: u64,
    pub max_wall_ms: u64,
    pub max_processes: u32,
    pub kill_on_job_close: bool,
    pub network_denied: bool,
    pub app_container_profile: String,
}

pub fn app_container_name(run_id: &str) -> String {
    let cleaned: String = run_id
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == '.' {
                c
            } else {
                '_'
            }
        })
        .collect();
    let room = APP_CONTAINER_NAME_MAX - APP_CONTAINER_PREFIX.len();
    if cleaned.len() <= room {
        return format!("{APP_CONTAINER_PREFIX}{cleaned}");
    }
    let digest = crate::fsutil::sha256_hex(run_id.as_bytes());
    format!(
        "{APP_CONTAINER_PREFIX}{}.{}",
        &cleaned[..room - 17],
        &digest[..16]
    )
}

impl WindowsJobLimits {
    pub fn from_request(request: &ExecRequest) -> Self {
        let mem_mb = u64::from(request.profile.limits.memory_mb.max(64));
        let wall_ms = request.profile.limits.wall_ms.max(1000);
        Self {
            max_memory_bytes: mem_mb.saturating_mul(1024 * 1024),
            max_wall_seconds: wall_ms / 1000,
            max_wall_ms: wall_ms,
            max_processes: request.profile.limits.max_processes.max(1),
            kill_on_job_close: true,
            network_denied: !matches!(request.profile.network, NetworkPolicy::Allowlist { .. }),
            app_container_profile: app_container_name(request.run_id.as_str()),
        }
    }
}

pub fn quote_windows_arg(arg: &str) -> String {
    if !arg.is_empty() && !arg.contains([' ', '\t', '\n', '\u{0b}', '"']) {
        return arg.to_string();
    }
    let mut out = String::with_capacity(arg.len() + 2);
    out.push('"');
    let mut backslashes = 0usize;
    for c in arg.chars() {
        match c {
            '\\' => backslashes += 1,
            '"' => {
                out.extend(std::iter::repeat_n('\\', backslashes * 2 + 1));
                out.push('"');
                backslashes = 0;
            }
            other => {
                out.extend(std::iter::repeat_n('\\', backslashes));
                out.push(other);
                backslashes = 0;
            }
        }
    }
    out.extend(std::iter::repeat_n('\\', backslashes * 2));
    out.push('"');
    out
}

pub fn command_line(program: &str, args: &[String]) -> String {
    let mut parts = Vec::with_capacity(args.len() + 1);
    parts.push(quote_windows_arg(program));
    parts.extend(args.iter().map(|arg| quote_windows_arg(arg)));
    parts.join(" ")
}

pub fn environment_block(env: &BTreeMap<String, String>) -> HarnessResult<Vec<u16>> {
    let mut entries: Vec<(&String, &String)> = env.iter().collect();
    entries.sort_by_key(|(key, _)| key.to_uppercase());
    let mut block = Vec::new();
    for (key, value) in entries {
        if key.is_empty() || key.contains(['=', '\0']) || value.contains('\0') {
            return Err(HarnessError::invalid(format!(
                "environment variable {key:?} cannot be passed to a Windows sandbox"
            )));
        }
        block.extend(format!("{key}={value}").encode_utf16());
        block.push(0);
    }
    if block.is_empty() {
        block.push(0);
    }
    block.push(0);
    Ok(block)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RootGrant {
    pub path: PathBuf,
    pub write: bool,
}

pub fn root_grants(read_roots: &[PathBuf], write_roots: &[PathBuf]) -> Vec<RootGrant> {
    let mut grants: BTreeMap<PathBuf, bool> = BTreeMap::new();
    for root in read_roots {
        grants.entry(root.clone()).or_insert(false);
    }
    for root in write_roots {
        grants.insert(root.clone(), true);
    }
    grants
        .into_iter()
        .map(|(path, write)| RootGrant { path, write })
        .collect()
}

pub fn plain_path(path: &Path) -> PathBuf {
    let text = path.to_string_lossy();
    match text.strip_prefix(r"\\?\") {
        Some(rest) if rest.as_bytes().get(1) == Some(&b':') => PathBuf::from(rest),
        _ => path.to_path_buf(),
    }
}

pub fn windows_isolation(profile: &SandboxProfile) -> SandboxIsolation {
    let native = cfg!(target_os = "windows");
    let level = |ok: bool| {
        if ok {
            IsolationLevel::Enforced
        } else {
            IsolationLevel::Unverified
        }
    };
    let network_ok = !matches!(profile.network, NetworkPolicy::Allowlist { .. });
    SandboxIsolation {
        backend: SandboxBackend::WindowsJobObject,
        filesystem: level(native),
        network: level(native && network_ok),
        syscall_filter: IsolationLevel::NotApplicable,
        process_limits: level(native),
        app_container: level(native),
    }
}

#[cfg(any(target_os = "windows", test))]
pub(crate) fn job_violations(timed_out: bool, memory: bool, stderr: &str) -> Vec<String> {
    let mut violations: Vec<String> = stderr
        .lines()
        .map(str::trim)
        .filter(|line| line.contains("Access is denied") || line.contains("EPERM"))
        .map(str::to_string)
        .collect();
    violations.dedup();
    if timed_out {
        violations.push("wall_time_exceeded".to_string());
    }
    if memory {
        violations.push("memory_exceeded".to_string());
    }
    violations
}

#[cfg(any(target_os = "windows", test))]
pub(crate) struct RawJob {
    pub exit_code: i32,
    pub stdout: Captured,
    pub stderr: Captured,
    pub timed_out: bool,
    pub memory_peaked: bool,
    pub wall_ms: u64,
}

pub struct WindowsJobExecutor {
    config: Arc<SandboxConfig>,
    #[cfg(any(target_os = "windows", test))]
    spooler: StreamSpooler,
    acl_lock: Arc<std::sync::Mutex<()>>,
}

impl WindowsJobExecutor {
    pub fn new(config: SandboxConfig) -> Self {
        let spool: Arc<dyn OutputSpool> = Arc::new(FileSpool::new(&config));
        Self::with_spool(config, spool)
    }

    pub fn with_spool(config: SandboxConfig, spool: Arc<dyn OutputSpool>) -> Self {
        #[cfg(not(any(target_os = "windows", test)))]
        let _ = spool;
        Self {
            config: Arc::new(config),
            #[cfg(any(target_os = "windows", test))]
            spooler: StreamSpooler::new(spool),
            acl_lock: Arc::new(std::sync::Mutex::new(())),
        }
    }
}

#[cfg(any(target_os = "windows", test))]
impl WindowsJobExecutor {
    pub(crate) async fn finish(
        &self,
        request: &ExecRequest,
        cwd: &Path,
        raw: RawJob,
    ) -> HarnessResult<ExecResult> {
        use lattice_harness_api::code::StackTraceExtractor;

        let stderr_full = String::from_utf8_lossy(&raw.stderr.kept).into_owned();
        let failure = crate::stacktrace::StackTraceParser
            .extract(&stderr_full, &crate::output::workspace_root(request, cwd));
        let memory = raw.memory_peaked || crate::output::memory_exceeded(&stderr_full);
        let violations = job_violations(raw.timed_out, memory, &stderr_full);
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
            signal: None,
            stdout: streams.stdout,
            stderr: streams.stderr,
            stdout_handle: streams.stdout_handle,
            stderr_handle: streams.stderr_handle,
            timed_out: raw.timed_out,
            memory_exceeded: memory,
            wall_ms: raw.wall_ms,
            failure,
            sandbox_violations: violations,
            isolation: windows_isolation(&request.profile),
            diagnostics: Vec::new(),
        })
    }
}

impl SandboxExecutor for WindowsJobExecutor {
    fn isolation(&self, profile: &SandboxProfile) -> SandboxIsolation {
        windows_isolation(profile)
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
            let limits = WindowsJobLimits::from_request(&request);
            #[cfg(not(target_os = "windows"))]
            {
                let _ = (limits, &self.config, &self.acl_lock);
                Err(HarnessError::unsupported(
                    "windows job object sandbox requires Windows",
                ))
            }
            #[cfg(target_os = "windows")]
            {
                let (program, cwd) = crate::windows_launch::validate(&request)?;
                let raw = crate::windows_launch::run(
                    &self.config,
                    Arc::clone(&self.acl_lock),
                    &request,
                    &limits,
                    &program,
                    &cwd,
                )
                .await?;
                self.finish(&request, &cwd, raw).await
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lattice_harness_api::ids::RunId;

    fn request_with(network: NetworkPolicy, run: &str) -> ExecRequest {
        let mut profile = SandboxProfile::workspace_default("C:\\work");
        profile.limits.memory_mb = 512;
        profile.limits.wall_ms = 15_000;
        profile.network = network;
        ExecRequest {
            run_id: RunId::new(run),
            program: "C:\\Windows\\System32\\cmd.exe".into(),
            args: Vec::new(),
            cwd: "C:\\work".into(),
            stdin: None,
            profile,
        }
    }

    #[test]
    fn job_limits_derive_memory_timeout_and_app_container_from_profile() {
        let limits =
            WindowsJobLimits::from_request(&request_with(NetworkPolicy::DenyAll, "run-win"));
        assert_eq!(limits.max_memory_bytes, 512 * 1024 * 1024);
        assert_eq!(limits.max_wall_seconds, 15);
        assert_eq!(limits.max_wall_ms, 15_000);
        assert!(limits.kill_on_job_close);
        assert!(limits.network_denied);
        assert_eq!(limits.app_container_profile, "lattice.sandbox.run-win");
        let loopback =
            WindowsJobLimits::from_request(&request_with(NetworkPolicy::LoopbackOnly, "r"));
        assert!(loopback.network_denied);
        let allow = WindowsJobLimits::from_request(&request_with(
            NetworkPolicy::Allowlist {
                hosts: vec!["example.com".into()],
            },
            "r",
        ));
        assert!(!allow.network_denied);
    }

    #[test]
    fn app_container_names_are_sanitized_and_bounded() {
        assert_eq!(app_container_name("a/b c"), "lattice.sandbox.a_b_c");
        let long = "x".repeat(200);
        let name = app_container_name(&long);
        assert_eq!(name.len(), APP_CONTAINER_NAME_MAX);
        assert!(name.starts_with(APP_CONTAINER_PREFIX));
        assert_ne!(name, app_container_name(&"x".repeat(201)));
    }

    #[test]
    fn arguments_are_quoted_for_the_msvc_runtime() {
        assert_eq!(quote_windows_arg("plain"), "plain");
        assert_eq!(quote_windows_arg(""), "\"\"");
        assert_eq!(quote_windows_arg("two words"), "\"two words\"");
        assert_eq!(quote_windows_arg("say \"hi\""), "\"say \\\"hi\\\"\"");
        assert_eq!(
            quote_windows_arg("C:\\dir with space\\"),
            "\"C:\\dir with space\\\\\""
        );
        assert_eq!(
            command_line("C:\\Program Files\\x.exe", &["/c".into(), "echo hi".into()]),
            "\"C:\\Program Files\\x.exe\" /c \"echo hi\""
        );
    }

    #[test]
    fn environment_blocks_are_sorted_and_double_terminated() {
        let empty = environment_block(&BTreeMap::new()).expect("empty");
        assert_eq!(empty, vec![0, 0]);
        let mut env = BTreeMap::new();
        env.insert("b".to_string(), "2".to_string());
        env.insert("A".to_string(), "1".to_string());
        let block = environment_block(&env).expect("block");
        let text = String::from_utf16(&block).expect("utf16");
        assert_eq!(text, "A=1\0b=2\0\0");
        env.insert("BAD=KEY".to_string(), "x".to_string());
        assert!(environment_block(&env).is_err());
    }

    #[test]
    fn root_grants_merge_read_and_write_roots() {
        let read = vec![PathBuf::from("C:\\a"), PathBuf::from("C:\\b")];
        let write = vec![PathBuf::from("C:\\b")];
        let grants = root_grants(&read, &write);
        assert_eq!(
            grants,
            vec![
                RootGrant {
                    path: PathBuf::from("C:\\a"),
                    write: false
                },
                RootGrant {
                    path: PathBuf::from("C:\\b"),
                    write: true
                },
            ]
        );
    }

    #[test]
    fn verbatim_drive_paths_are_made_plain() {
        assert_eq!(
            plain_path(Path::new(r"\\?\C:\work")),
            PathBuf::from(r"C:\work")
        );
        assert_eq!(
            plain_path(Path::new(r"\\?\UNC\server\share")),
            PathBuf::from(r"\\?\UNC\server\share")
        );
    }

    #[test]
    fn isolation_plan_reports_app_container_and_refuses_allowlists() {
        let profile = SandboxProfile::workspace_default("C:\\work");
        let plan = windows_isolation(&profile);
        assert_eq!(plan.backend, SandboxBackend::WindowsJobObject);
        assert_eq!(plan.syscall_filter, IsolationLevel::NotApplicable);
        if cfg!(target_os = "windows") {
            assert!(plan.unmet().is_empty());
            assert_eq!(plan.app_container, IsolationLevel::Enforced);
        } else {
            assert_eq!(plan.app_container, IsolationLevel::Unverified);
        }
        let mut allow = profile.clone();
        allow.network = NetworkPolicy::Allowlist { hosts: vec![] };
        assert!(windows_isolation(&allow).unmet().contains(&"network"));
    }

    #[test]
    fn violations_capture_denials_timeouts_and_memory() {
        let violations = job_violations(true, true, "Access is denied.\nAccess is denied.\nok");
        assert_eq!(
            violations,
            vec![
                "Access is denied.".to_string(),
                "wall_time_exceeded".to_string(),
                "memory_exceeded".to_string()
            ]
        );
    }

    #[tokio::test]
    async fn oversized_output_is_spooled_and_isolation_is_attached() {
        let dir = tempfile::tempdir().expect("dir");
        let executor = WindowsJobExecutor::new(SandboxConfig::new(dir.path()));
        let mut request = request_with(NetworkPolicy::DenyAll, "run-spool");
        request.profile.limits.max_output_bytes = 4;
        let mut stdout = Captured::default();
        stdout.push(b"0123456789", 1024);
        let raw = RawJob {
            exit_code: 0,
            stdout,
            stderr: Captured::default(),
            timed_out: false,
            memory_peaked: false,
            wall_ms: 1,
        };
        let result = executor
            .finish(&request, dir.path(), raw)
            .await
            .expect("finish");
        let handle = result.stdout_handle.expect("spooled");
        assert_eq!(handle.bytes, 10);
        assert!(result.stdout.contains("full output spooled as"));
        assert_eq!(result.isolation.backend, SandboxBackend::WindowsJobObject);
    }

    #[tokio::test]
    async fn non_windows_hosts_refuse_job_execution() {
        let dir = tempfile::tempdir().expect("dir");
        let executor = WindowsJobExecutor::new(SandboxConfig::new(dir.path()));
        let mut request = request_with(NetworkPolicy::DenyAll, "run-x");
        request.profile.kind = SandboxKind::Virtualization;
        assert!(executor.execute(request.clone()).await.is_err());
        if !cfg!(target_os = "windows") {
            request.profile.kind = SandboxKind::Container;
            let error = executor.execute(request).await.expect_err("non-windows");
            assert!(error.to_string().contains("requires Windows"));
        }
    }
}

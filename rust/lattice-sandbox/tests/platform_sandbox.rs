#![cfg(any(target_os = "linux", windows))]

use lattice_harness_api::code::{ExecRequest, SandboxProfile};
use lattice_harness_api::ids::RunId;

static NEXT_RUN: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

fn request(root: &str, program: &str, args: &[&str]) -> ExecRequest {
    let run = NEXT_RUN.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    ExecRequest {
        run_id: RunId::new(format!("run-platform-{}-{run}", std::process::id())),
        program: program.to_string(),
        args: args.iter().map(|a| a.to_string()).collect(),
        cwd: root.to_string(),
        stdin: None,
        profile: SandboxProfile::workspace_default(root),
    }
}

#[cfg(target_os = "linux")]
mod linux {
    use super::request;
    use lattice_harness_api::code::SandboxExecutor;
    use lattice_harness_api::sandbox::{IsolationLevel, SandboxBackend};
    use lattice_sandbox::linux_bwrap::find_bwrap_binary;
    use lattice_sandbox::{LinuxBwrapExecutor, SandboxConfig};

    struct Env {
        _data: tempfile::TempDir,
        work: tempfile::TempDir,
        executor: LinuxBwrapExecutor,
    }

    fn usable() -> bool {
        let Some(bwrap) = find_bwrap_binary() else {
            eprintln!("skipping: bubblewrap is not installed");
            return false;
        };
        let probe = std::process::Command::new(bwrap)
            .args(["--unshare-all", "--ro-bind", "/", "/", "/bin/true"])
            .status();
        let ok = probe.map(|status| status.success()).unwrap_or(false);
        if !ok {
            eprintln!("skipping: bubblewrap cannot create namespaces on this host");
        }
        ok
    }

    fn env() -> Option<Env> {
        if !usable() {
            return None;
        }
        let data = tempfile::tempdir().expect("data");
        let work = tempfile::tempdir().expect("work");
        let executor = LinuxBwrapExecutor::new(SandboxConfig::new(data.path()));
        Some(Env {
            _data: data,
            work,
            executor,
        })
    }

    fn root(env: &Env) -> String {
        env.work
            .path()
            .canonicalize()
            .expect("canonical")
            .to_string_lossy()
            .into_owned()
    }

    #[tokio::test]
    async fn runs_inside_bwrap_with_seccomp_and_a_cleared_environment() {
        let Some(env) = env() else { return };
        let req = request(
            &root(&env),
            "/bin/sh",
            &["-c", "echo hi; echo ${HOME:-unset}"],
        );
        let result = env.executor.execute(req).await.expect("exec");
        assert!(result.succeeded(), "{result:?}");
        assert_eq!(result.stdout, "hi\nunset\n");
        assert_eq!(result.isolation.backend, SandboxBackend::LinuxBwrap);
        assert_eq!(result.isolation.syscall_filter, IsolationLevel::Enforced);
    }

    #[tokio::test]
    async fn writes_stay_inside_the_bound_root() {
        let Some(env) = env() else { return };
        let outside = tempfile::tempdir().expect("outside");
        let target = outside.path().join("escape.txt");
        let script = format!("echo in > inside.txt && echo out > {}", target.display());
        let req = request(&root(&env), "/bin/sh", &["-c", &script]);
        let result = env.executor.execute(req).await.expect("exec");
        assert!(!result.succeeded(), "{result:?}");
        assert!(env.work.path().join("inside.txt").exists());
        assert!(!target.exists());
    }

    #[tokio::test]
    async fn seccomp_refuses_namespace_creation_and_inet_sockets() {
        let Some(env) = env() else { return };
        let req = request(&root(&env), "/usr/bin/unshare", &["--user", "/bin/true"]);
        let result = env.executor.execute(req).await.expect("exec");
        assert!(!result.succeeded(), "{result:?}");
        assert!(
            result
                .sandbox_violations
                .iter()
                .any(|v| v.contains("Operation not permitted")),
            "{result:?}"
        );
        let req = request(
            &root(&env),
            "/bin/bash",
            &["-c", "exec 3<>/dev/tcp/127.0.0.1/9"],
        );
        let result = env.executor.execute(req).await.expect("exec");
        assert!(!result.succeeded(), "{result:?}");
        assert!(
            result.stderr.contains("Address family not supported"),
            "{result:?}"
        );
    }

    #[tokio::test]
    async fn wall_clock_limit_and_output_spooling_apply() {
        let Some(env) = env() else { return };
        let mut req = request(&root(&env), "/bin/sh", &["-c", "while :; do :; done"]);
        req.profile.limits.wall_ms = 700;
        let result = env.executor.execute(req).await.expect("exec");
        assert!(result.timed_out, "{result:?}");
        assert!(result
            .sandbox_violations
            .contains(&"wall_time_exceeded".to_string()));
        let mut req = request(
            &root(&env),
            "/bin/sh",
            &["-c", "head -c 50000 /dev/zero | tr '\\0' y"],
        );
        req.profile.limits.max_output_bytes = 1000;
        let result = env.executor.execute(req).await.expect("exec");
        assert!(result.succeeded(), "{result:?}");
        let handle = result.stdout_handle.expect("spooled");
        assert_eq!(handle.bytes, 50_000);
        assert!(result.stdout.contains("output truncated: 50000 bytes"));
    }

    #[tokio::test]
    async fn stdin_is_delivered() {
        let Some(env) = env() else { return };
        let mut req = request(&root(&env), "/bin/cat", &[]);
        req.stdin = Some("piped".into());
        let result = env.executor.execute(req).await.expect("exec");
        assert_eq!(result.stdout, "piped", "{result:?}");
    }
}

#[cfg(windows)]
mod windows {
    use super::request;
    use lattice_harness_api::code::SandboxExecutor;
    use lattice_harness_api::sandbox::{IsolationLevel, SandboxBackend};
    use lattice_sandbox::{SandboxConfig, WindowsJobExecutor};

    fn cmd() -> String {
        let root = std::env::var("SystemRoot").unwrap_or_else(|_| "C:\\Windows".to_string());
        format!("{root}\\System32\\cmd.exe")
    }

    fn setup() -> (tempfile::TempDir, tempfile::TempDir, WindowsJobExecutor) {
        let data = tempfile::tempdir().expect("data");
        let work = tempfile::tempdir().expect("work");
        let executor = WindowsJobExecutor::new(SandboxConfig::new(data.path()));
        (data, work, executor)
    }

    fn root(dir: &tempfile::TempDir) -> String {
        dir.path().to_string_lossy().into_owned()
    }

    #[tokio::test]
    async fn runs_inside_an_app_container_job() {
        let (_data, work, executor) = setup();
        let req = request(&root(&work), &cmd(), &["/c", "echo hello"]);
        let result = executor.execute(req).await.expect("exec");
        assert!(result.succeeded(), "{result:?}");
        assert_eq!(result.stdout.trim(), "hello");
        assert_eq!(result.isolation.backend, SandboxBackend::WindowsJobObject);
        assert_eq!(result.isolation.app_container, IsolationLevel::Enforced);
    }

    #[tokio::test]
    async fn writes_are_limited_to_granted_roots() {
        let (_data, work, executor) = setup();
        let outside = tempfile::tempdir().expect("outside");
        let target = outside.path().join("escape.txt");
        let script = format!("echo in> inside.txt & echo out> {}", target.display());
        let req = request(&root(&work), &cmd(), &["/c", &script]);
        let result = executor.execute(req).await.expect("exec");
        assert!(work.path().join("inside.txt").exists(), "{result:?}");
        assert!(!target.exists(), "{result:?}");
    }

    #[tokio::test]
    async fn wall_clock_limit_terminates_the_job_and_output_is_spooled() {
        let (_data, work, executor) = setup();
        let mut req = request(&root(&work), &cmd(), &["/c", "for /l %i in (0,0,1) do rem"]);
        req.profile.limits.wall_ms = 1_500;
        let result = executor.execute(req).await.expect("exec");
        assert!(result.timed_out, "{result:?}");
        assert!(result
            .sandbox_violations
            .contains(&"wall_time_exceeded".to_string()));
        let mut req = request(
            &root(&work),
            &cmd(),
            &[
                "/c",
                "for /l %i in (1,1,200) do @echo yyyyyyyyyyyyyyyyyyyyyyyyyyyyyy",
            ],
        );
        req.profile.limits.max_output_bytes = 1_000;
        let result = executor.execute(req).await.expect("exec");
        assert!(result.succeeded(), "{result:?}");
        let handle = result.stdout_handle.expect("spooled");
        assert!(handle.bytes > 1_000);
        assert!(result.stdout.contains("output truncated"));
    }

    #[tokio::test]
    async fn stdin_is_delivered() {
        let (_data, work, executor) = setup();
        let root_dir = std::env::var("SystemRoot").unwrap_or_else(|_| "C:\\Windows".to_string());
        let more = format!("{root_dir}\\System32\\more.com");
        let mut req = request(&root(&work), &more, &[]);
        req.stdin = Some("piped\r\n".into());
        let result = executor.execute(req).await.expect("exec");
        assert!(result.stdout.contains("piped"), "{result:?}");
    }
}

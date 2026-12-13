use lattice_harness_api::code::{ExecRequest, SandboxExecutor, SandboxKind, SandboxProfile};
use lattice_harness_api::ids::RunId;
use lattice_harness_api::security::NetworkPolicy;
use lattice_harness_api::HarnessError;
use lattice_sandbox::{seatbelt, SandboxConfig, SeatbeltExecutor};

fn config(data: &std::path::Path, kernel_log: bool) -> SandboxConfig {
    let mut config = SandboxConfig::new(data);
    config.kernel_log_denials = kernel_log;
    config
}

fn request(root: &str, program: &str, args: &[&str]) -> ExecRequest {
    ExecRequest {
        run_id: RunId::new("run-x"),
        program: program.to_string(),
        args: args.iter().map(|a| a.to_string()).collect(),
        cwd: root.to_string(),
        stdin: None,
        profile: SandboxProfile::workspace_default(root),
    }
}

#[test]
fn default_profile_denies_by_default_and_has_no_network() {
    let dir = tempfile::tempdir().expect("dir");
    let root = dir.path().to_string_lossy().into_owned();
    let profile = SandboxProfile::workspace_default(&root);
    let text = seatbelt::render(&profile, std::path::Path::new("/usr/bin/true")).expect("render");
    let canonical = dir.path().canonicalize().expect("canonical");
    assert!(text.contains("(deny default)"));
    assert!(!text.contains("network"), "{text}");
    assert!(text.contains(&format!(
        "(allow file-write* (subpath {}))",
        seatbelt::quote(&canonical.to_string_lossy())
    )));
    assert!(text.contains("(allow process-exec (literal \"/usr/bin/true\"))"));
    assert!(
        !text.contains("(allow file-read-metadata)\n"),
        "metadata must never be granted machine-wide: {text}"
    );
    let metadata = text
        .lines()
        .find(|line| line.starts_with("(allow file-read-metadata"))
        .expect("a scoped metadata rule");
    assert!(metadata.contains("(literal \"/\")"), "{metadata}");
    assert!(metadata.contains(&format!(
        "(subpath {})",
        seatbelt::quote(&canonical.to_string_lossy())
    )));
    for ancestor in canonical.ancestors().skip(1) {
        assert!(
            metadata.contains(&format!(
                "(literal {})",
                seatbelt::quote(&ancestor.to_string_lossy())
            )),
            "{} must be resolvable: {metadata}",
            ancestor.display()
        );
    }
    let home = std::env::var("HOME").unwrap_or_else(|_| "/Users/nobody".into());
    assert!(!metadata.contains(&format!("(subpath {})", seatbelt::quote(&home))));
    assert!(!metadata.contains(".ssh"));
}

#[test]
fn ancestors_are_unique_and_exclude_the_root() {
    let list = seatbelt::ancestors(&[
        std::path::PathBuf::from("/a/b/c"),
        std::path::PathBuf::from("/a/b/d"),
    ]);
    assert_eq!(
        list,
        vec![
            std::path::PathBuf::from("/a/b"),
            std::path::PathBuf::from("/a")
        ]
    );
}

#[test]
fn network_policies_map_to_seatbelt_or_refuse() {
    assert!(seatbelt::network_rules(&NetworkPolicy::DenyAll)
        .expect("deny")
        .is_empty());
    let loopback = seatbelt::network_rules(&NetworkPolicy::LoopbackOnly).expect("loopback");
    assert!(loopback.contains("localhost:*"));
    let local = NetworkPolicy::Allowlist {
        hosts: vec!["127.0.0.1:8080".to_string()],
    };
    assert!(seatbelt::network_rules(&local).is_ok());
    let remote = NetworkPolicy::Allowlist {
        hosts: vec!["example.com".to_string()],
    };
    assert!(matches!(
        seatbelt::network_rules(&remote),
        Err(HarnessError::Unsupported { .. })
    ));
}

#[test]
fn quoting_escapes_profile_metacharacters() {
    assert_eq!(seatbelt::quote("a\"b\\c"), "\"a\\\"b\\\\c\"");
}

#[test]
fn kernel_log_lines_are_filtered_by_pid() {
    let log = "2026 E kernel (Sandbox) Sandbox: perl(42) deny(1) file-write-create /tmp/x\n\
               2026 E kernel (Sandbox) Sandbox: perl(42) deny(1) file-ioctl path:/dev/dtracehelper\n\
               2026 E kernel (Sandbox) Sandbox: perl(43) deny(1) network-outbound remote:*:9\n";
    let found = seatbelt::kernel_violations(log, 42);
    assert_eq!(
        found,
        vec!["perl(42) deny(1) file-write-create /tmp/x".to_string()]
    );
}

#[tokio::test]
async fn non_seatbelt_kinds_are_unsupported() {
    let data = tempfile::tempdir().expect("data");
    let work = tempfile::tempdir().expect("work");
    let executor = SeatbeltExecutor::new(config(data.path(), false));
    for kind in [SandboxKind::Virtualization, SandboxKind::Container] {
        let mut req = request(&work.path().to_string_lossy(), "/usr/bin/true", &[]);
        req.profile.kind = kind;
        let err = executor.execute(req).await.expect_err("unsupported");
        assert!(matches!(err, HarnessError::Unsupported { .. }), "{err:?}");
    }
}

#[cfg(not(target_os = "macos"))]
#[tokio::test]
async fn seatbelt_is_unsupported_off_macos() {
    let data = tempfile::tempdir().expect("data");
    let work = tempfile::tempdir().expect("work");
    let executor = SeatbeltExecutor::new(config(data.path(), false));
    let err = executor
        .execute(request(&work.path().to_string_lossy(), "/bin/true", &[]))
        .await
        .expect_err("unsupported");
    assert!(matches!(err, HarnessError::Unsupported { .. }));
}

#[cfg(target_os = "macos")]
mod macos {
    use std::collections::BTreeMap;
    use std::sync::Arc;

    use lattice_harness::mock::MemorySpool;
    use lattice_harness_api::code::ResourceLimits;

    use super::*;

    const PERL: &str = "/usr/bin/perl";

    struct Env {
        _data: tempfile::TempDir,
        work: tempfile::TempDir,
        spool: Arc<MemorySpool>,
        executor: SeatbeltExecutor,
    }

    fn env(kernel_log: bool) -> Env {
        let data = tempfile::tempdir().expect("data");
        let work = tempfile::tempdir().expect("work");
        let spool = Arc::new(MemorySpool::default());
        let executor = SeatbeltExecutor::with_spool(config(data.path(), kernel_log), spool.clone());
        Env {
            _data: data,
            work,
            spool,
            executor,
        }
    }

    impl Env {
        fn root(&self) -> String {
            self.work.path().to_string_lossy().into_owned()
        }
    }

    #[tokio::test]
    async fn runs_inside_seatbelt_with_a_cleared_environment() {
        let env = env(false);
        let mut req = request(
            &env.root(),
            PERL,
            &[
                "-e",
                "print exists $ENV{HOME} ? 'home' : 'nohome'; print qq(:$ENV{LATTICE_X});",
            ],
        );
        req.profile.env = BTreeMap::from([("LATTICE_X".to_string(), "set".to_string())]);
        let result = env.executor.execute(req).await.expect("exec");
        assert!(result.succeeded(), "{result:?}");
        assert_eq!(result.stdout, "nohome:set");
        assert!(result.sandbox_violations.is_empty(), "{result:?}");
    }

    #[tokio::test]
    async fn writes_inside_the_root_succeed_and_outside_are_denied() {
        let env = env(true);
        let outside = tempfile::tempdir().expect("outside");
        let inside_file = env.work.path().join("ok.txt");
        let outside_file = outside.path().join("escape.txt");
        let script = format!(
            "open(F, '>', '{}') or die qq(inside: $!); print F 'x'; close F; open(G, '>', '{}') or die qq(outside: $!);",
            inside_file.display(),
            outside_file.display()
        );
        let result = env
            .executor
            .execute(request(&env.root(), PERL, &["-e", &script]))
            .await
            .expect("exec");
        assert!(inside_file.exists(), "{result:?}");
        assert!(!outside_file.exists());
        assert_ne!(result.exit_code, 0);
        assert!(
            result.stderr.contains("outside: Operation not permitted"),
            "{result:?}"
        );
        assert!(
            result
                .sandbox_violations
                .iter()
                .any(|v| v.contains("Operation not permitted")),
            "{result:?}"
        );
    }

    #[tokio::test]
    async fn paths_outside_the_roots_cannot_even_be_probed() {
        let env = env(false);
        let outside = tempfile::tempdir().expect("outside");
        let secret = outside.path().join("id_ed25519");
        std::fs::write(&secret, "key").expect("secret");
        let inside = env.work.path().join("visible.txt");
        std::fs::write(&inside, "x").expect("inside");
        let script = format!(
            "print((-e '{}') ? 'seen' : 'hidden'); print((-e '{}') ? ':inside' : ':missing');",
            secret.display(),
            inside.display()
        );
        let result = env
            .executor
            .execute(request(&env.root(), PERL, &["-e", &script]))
            .await
            .expect("exec");
        assert!(result.succeeded(), "{result:?}");
        assert_eq!(result.stdout, "hidden:inside", "{result:?}");
    }

    #[tokio::test]
    async fn sockets_are_denied_under_the_default_profile() {
        let env = env(false);
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
        let port = listener.local_addr().expect("addr").port();
        let script = format!(
            "use IO::Socket::INET; IO::Socket::INET->new(PeerAddr => '127.0.0.1', PeerPort => {port}, Proto => 'tcp') or die qq(socket: $!); print 'connected';"
        );
        let result = env
            .executor
            .execute(request(&env.root(), PERL, &["-e", &script]))
            .await
            .expect("exec");
        assert!(!result.stdout.contains("connected"), "{result:?}");
        assert!(
            result
                .sandbox_violations
                .iter()
                .any(|v| v.contains("socket: Operation not permitted")),
            "{result:?}"
        );
        let mut loopback = request(&env.root(), PERL, &["-e", &script]);
        loopback.profile.network = NetworkPolicy::LoopbackOnly;
        let allowed = env.executor.execute(loopback).await.expect("exec");
        assert_eq!(allowed.stdout, "connected", "{allowed:?}");
    }

    #[tokio::test]
    async fn wall_clock_limit_kills_a_busy_loop() {
        let env = env(false);
        let mut req = request(&env.root(), PERL, &["-e", "1 while 1"]);
        req.profile.limits = ResourceLimits {
            wall_ms: 700,
            cpu_seconds: 60,
            ..ResourceLimits::default()
        };
        let result = env.executor.execute(req).await.expect("exec");
        assert!(result.timed_out, "{result:?}");
        assert!(!result.succeeded());
        assert_eq!(result.signal, Some(libc::SIGKILL));
        assert!(result.wall_ms < 10_000);
    }

    #[tokio::test]
    async fn cpu_limit_kills_a_busy_loop() {
        let env = env(false);
        let mut req = request(&env.root(), PERL, &["-e", "1 while 1"]);
        req.profile.limits = ResourceLimits {
            wall_ms: 30_000,
            cpu_seconds: 1,
            ..ResourceLimits::default()
        };
        let result = env.executor.execute(req).await.expect("exec");
        assert!(!result.timed_out, "{result:?}");
        assert!(
            matches!(result.signal, Some(s) if s == libc::SIGXCPU || s == libc::SIGKILL),
            "{result:?}"
        );
        assert!(result.wall_ms < 20_000);
    }

    #[tokio::test]
    async fn file_size_limit_stops_large_writes() {
        let env = env(false);
        let target = env.work.path().join("big.bin");
        let script = format!(
            "$SIG{{XFSZ}} = 'IGNORE'; open(F, '>', '{}') or die; for (1..64) {{ print F ('x' x 65536) or die qq(write: $!) }} close F or die qq(close: $!);",
            target.display()
        );
        let mut req = request(&env.root(), PERL, &["-e", &script]);
        req.profile.limits.max_file_bytes = 100_000;
        let result = env.executor.execute(req).await.expect("exec");
        assert!(!result.succeeded(), "{result:?}");
        let size = std::fs::metadata(&target).map(|m| m.len()).unwrap_or(0);
        assert!(size <= 100_000, "file grew to {size}");
    }

    #[tokio::test]
    async fn memory_limit_kills_a_growing_process() {
        let env = env(false);
        let mut req = request(
            &env.root(),
            PERL,
            &["-e", "my @k; while (1) { push @k, 'z' x 1048576 }"],
        );
        req.profile.limits = ResourceLimits {
            memory_mb: 64,
            wall_ms: 30_000,
            ..ResourceLimits::default()
        };
        let result = env.executor.execute(req).await.expect("exec");
        assert!(result.memory_exceeded, "{result:?}");
        assert!(!result.timed_out);
        assert!(!result.succeeded());
    }

    #[tokio::test]
    async fn output_over_the_cap_is_spooled() {
        let env = env(false);
        let mut req = request(&env.root(), PERL, &["-e", "print 'y' x 50000"]);
        req.profile.limits.max_output_bytes = 1000;
        let result = env.executor.execute(req).await.expect("exec");
        assert!(result.succeeded(), "{result:?}");
        let handle = result.stdout_handle.expect("spooled");
        assert_eq!(handle.bytes, 50_000);
        assert!(result.stdout.starts_with(&"y".repeat(1000)));
        assert!(result.stdout.contains("output truncated: 50000 bytes"));
        assert_eq!(env.spool.stored()[0].len(), 50_000);
        assert!(result.stderr_handle.is_none());
    }

    #[tokio::test]
    async fn stdin_is_delivered() {
        let env = env(false);
        let mut req = request(&env.root(), PERL, &["-ne", "print uc"]);
        req.stdin = Some("hello\n".to_string());
        let result = env.executor.execute(req).await.expect("exec");
        assert_eq!(result.stdout, "HELLO\n");
    }

    #[tokio::test]
    async fn invalid_requests_are_rejected_before_launch() {
        let env = env(false);
        let relative = env
            .executor
            .execute(request(&env.root(), "perl", &["-e", "1"]))
            .await
            .expect_err("relative program");
        assert!(matches!(relative, HarnessError::InvalidInput { .. }));
        let other = tempfile::tempdir().expect("other");
        let mut req = request(&env.root(), PERL, &["-e", "1"]);
        req.cwd = other.path().to_string_lossy().into_owned();
        let denied = env
            .executor
            .execute(req)
            .await
            .expect_err("cwd outside roots");
        assert!(matches!(denied, HarnessError::PolicyDenied { .. }));
    }
}

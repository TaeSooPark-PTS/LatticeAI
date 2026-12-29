use std::path::Path;
use std::process::Stdio;

use lattice_egress::child::{confine, ChildReach};
use tokio::process::{Child, Command};

use super::command::{HostProbe, WorkerCommand};
use super::worker_env::{log_paths, open_log, worker_env};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SignalOutcome {
    Delivered,
    Gone,
    Unsupported,
}

#[cfg(unix)]
fn raw_signal(pid: u32, signal: i32) -> SignalOutcome {
    // SAFETY: `kill` takes plain values and only signals; an invalid pid yields an error code, never undefined behaviour.
    let rc = unsafe { libc::kill(pid as libc::pid_t, signal) };
    if rc == 0 {
        SignalOutcome::Delivered
    } else {
        SignalOutcome::Gone
    }
}

#[cfg(unix)]
pub fn terminate(pid: u32) -> SignalOutcome {
    raw_signal(pid, libc::SIGTERM)
}

#[cfg(unix)]
pub fn force_kill(pid: u32) -> SignalOutcome {
    raw_signal(pid, libc::SIGKILL)
}

#[cfg(unix)]
pub fn is_alive(pid: u32) -> bool {
    raw_signal(pid, 0) == SignalOutcome::Delivered
}

#[cfg(not(unix))]
pub fn terminate(_pid: u32) -> SignalOutcome {
    SignalOutcome::Unsupported
}

#[cfg(not(unix))]
pub fn force_kill(_pid: u32) -> SignalOutcome {
    SignalOutcome::Unsupported
}

#[cfg(windows)]
pub fn is_alive(pid: u32) -> bool {
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
    use windows_sys::Win32::Foundation::{ERROR_INVALID_PARAMETER, WAIT_OBJECT_0};
    use windows_sys::Win32::System::Threading::{
        OpenProcess, WaitForSingleObject, PROCESS_SYNCHRONIZE,
    };

    // SAFETY: `OpenProcess` takes plain values and returns either a fresh handle or null, which is checked next.
    let raw = unsafe { OpenProcess(PROCESS_SYNCHRONIZE, 0, pid) };
    if raw.is_null() {
        return std::io::Error::last_os_error().raw_os_error()
            != Some(ERROR_INVALID_PARAMETER as i32);
    }
    // SAFETY: `raw` is a non-null handle just returned by OpenProcess that nothing else owns, so OwnedHandle may close it.
    let handle = unsafe { OwnedHandle::from_raw_handle(raw) };
    // SAFETY: `handle` is a live process handle with SYNCHRONIZE access; a zero timeout only polls its state.
    let status = unsafe { WaitForSingleObject(handle.as_raw_handle(), 0) };
    status != WAIT_OBJECT_0
}

#[cfg(not(any(unix, windows)))]
pub fn is_alive(_pid: u32) -> bool {
    true
}

#[derive(Debug, Clone, Copy, Default)]
pub struct WorkerDirs<'a> {
    pub runtime: Option<&'a Path>,
    pub logs: Option<&'a Path>,
}

pub fn spawn_worker(
    command: &WorkerCommand,
    port: u16,
    gateway_port: Option<u16>,
    dirs: WorkerDirs<'_>,
    probe: &dyn HostProbe,
    extra_env: &[(String, String)],
    token: Option<&crate::supervisor::WorkerToken>,
) -> std::io::Result<Child> {
    let WorkerDirs {
        runtime: runtime_dir,
        logs: log_dir,
    } = dirs;
    let confined = confine(&command.program, &command.args, ChildReach::ThisMachine);
    let mut cmd = Command::from(confined);
    for (key, value) in worker_env(command, port, gateway_port, runtime_dir, probe) {
        cmd.env(key, value);
    }
    cmd.env(crate::supervisor::WORKER_PORT_ENV, port.to_string());
    cmd.env(
        crate::supervisor::WORKER_HOST_PID_ENV,
        std::process::id().to_string(),
    );
    match token {
        Some(token) => {
            cmd.env(crate::supervisor::WORKER_TOKEN_ENV, token.expose());
        }
        None => {
            cmd.env_remove(crate::supervisor::WORKER_TOKEN_ENV);
        }
    }
    for (key, value) in extra_env {
        cmd.env(key, value);
    }
    match (&command.cwd, runtime_dir) {
        (Some(cwd), _) => {
            cmd.current_dir(cwd);
        }
        (None, Some(runtime)) => {
            cmd.current_dir(runtime);
        }
        (None, None) => {}
    }
    cmd.stdin(Stdio::null());
    match log_dir {
        Some(dir) => {
            let (out_path, err_path) = log_paths(dir);
            match open_log(&out_path) {
                Ok(file) => {
                    cmd.stdout(Stdio::from(file));
                }
                Err(_) => {
                    cmd.stdout(Stdio::null());
                }
            }
            match open_log(&err_path) {
                Ok(file) => {
                    cmd.stderr(Stdio::from(file));
                }
                Err(_) => {
                    cmd.stderr(Stdio::null());
                }
            }
        }
        None => {
            cmd.stdout(Stdio::null()).stderr(Stdio::null());
        }
    }
    cmd.kill_on_drop(true);
    let child = cmd.spawn()?;
    #[cfg(windows)]
    if let Some(id) = child.id() {
        if let Err(error) = lattice_sys::held::end_with_this_program(id) {
            tracing::warn!("the worker would outlive a killed host: {error}");
        }
    }
    Ok(child)
}

#[cfg(test)]
mod tests {
    use super::super::command::{CommandOrigin, StaticProbe};
    use super::*;
    use std::time::Duration;

    #[cfg(unix)]
    fn sh_command(script: &str) -> WorkerCommand {
        WorkerCommand {
            program: "/bin/sh".into(),
            args: vec!["-c".into(), script.into()],
            cwd: None,
            python_root: None,
            origin: CommandOrigin::EnvOverride,
        }
    }

    fn worker_fixture_command() -> WorkerCommand {
        WorkerCommand {
            program: std::env::current_exe()
                .expect("test executable")
                .to_string_lossy()
                .into_owned(),
            args: [
                "--exact",
                "supervisor::process::tests::worker_fixture",
                "--nocapture",
            ]
            .map(str::to_string)
            .into(),
            cwd: None,
            python_root: None,
            origin: CommandOrigin::EnvOverride,
        }
    }

    fn fixture_env(operation: &str, output: Option<&Path>) -> Vec<(String, String)> {
        let mut env = vec![("LATTICEAI_TEST_WORKER_FIXTURE".into(), operation.into())];
        if let Some(output) = output {
            env.push((
                "LATTICEAI_TEST_WORKER_OUTPUT".into(),
                output.to_string_lossy().into_owned(),
            ));
        }
        env
    }

    #[test]
    fn worker_fixture() {
        let Ok(operation) = std::env::var("LATTICEAI_TEST_WORKER_FIXTURE") else {
            return;
        };
        let variable = |key: &str| std::env::var(key).expect("fixture env");
        let keys: &[&str] = match operation.as_str() {
            "pinned" => &[
                "LATTICEAI_HOST",
                "LATTICEAI_PORT",
                "LATTICEAI_ENABLE_TELEGRAM",
            ],
            "gateway" => &["LATTICEAI_PORT", "LATTICEAI_CSRF_TRUSTED_ORIGINS"],
            "extra" => &["LATTICEAI_PORT", "LATTICEAI_EXTRA"],
            "host" => &["LATTICEAI_WORKER_HOST_PID"],
            "logs" => {
                println!("\nout");
                eprintln!("err");
                return;
            }
            #[cfg(windows)]
            "hosting" => {
                let output = variable("LATTICEAI_TEST_WORKER_OUTPUT");
                let runtime = tokio::runtime::Runtime::new().expect("runtime");
                let _guard = runtime.enter();
                let worker = spawn_worker(
                    &worker_fixture_command(),
                    4899,
                    None,
                    WorkerDirs::default(),
                    &StaticProbe::new(),
                    &fixture_env("block", Some(Path::new(&format!("{output}.worker")))),
                    None,
                )
                .expect("spawn");
                let id = worker.id().expect("worker id").to_string();
                std::fs::write(format!("{output}.new"), id).expect("id");
                std::fs::rename(format!("{output}.new"), &output).expect("id");
                loop {
                    std::thread::sleep(Duration::from_secs(1));
                }
            }
            "block" => {
                std::fs::write(variable("LATTICEAI_TEST_WORKER_OUTPUT"), b"ready").expect("ready");
                loop {
                    std::thread::sleep(Duration::from_secs(1));
                }
            }
            _ => panic!("unknown worker fixture operation: {operation}"),
        };
        let value = keys
            .iter()
            .map(|key| variable(key))
            .collect::<Vec<_>>()
            .join("|");
        std::fs::write(variable("LATTICEAI_TEST_WORKER_OUTPUT"), value).expect("output");
    }

    async fn worker_env_out(
        operation: &str,
        gateway: Option<u16>,
        extra: &[(&str, &str)],
    ) -> String {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("env.txt");
        let mut env = fixture_env(operation, Some(&path));
        env.extend(
            extra
                .iter()
                .map(|(key, value)| (key.to_string(), value.to_string())),
        );
        let mut child = spawn_worker(
            &worker_fixture_command(),
            4899,
            gateway,
            WorkerDirs::default(),
            &StaticProbe::new(),
            &env,
            None,
        )
        .expect("spawn");
        assert!(child.wait().await.expect("wait").success());
        std::fs::read_to_string(path).expect("read")
    }

    #[tokio::test]
    async fn spawned_worker_sees_the_pinned_environment() {
        assert_eq!(
            worker_env_out("pinned", None, &[]).await,
            "127.0.0.1|4899|false"
        );
    }

    #[tokio::test]
    async fn a_fronted_worker_process_receives_the_gateway_trusted_origins() {
        assert_eq!(
            worker_env_out("gateway", Some(4825), &[]).await,
            "4899|http://127.0.0.1:4825,http://localhost:4825"
        );
    }

    #[tokio::test]
    async fn stdout_and_stderr_land_in_the_sidecar_logs() {
        let dir = tempfile::tempdir().expect("tempdir");
        let mut child = spawn_worker(
            &worker_fixture_command(),
            4899,
            None,
            WorkerDirs {
                runtime: None,
                logs: Some(dir.path()),
            },
            &StaticProbe::new(),
            &fixture_env("logs", None),
            None,
        )
        .expect("spawn");
        assert!(child.wait().await.expect("wait").success());
        let (out_path, err_path) = log_paths(dir.path());
        assert!(std::fs::read_to_string(out_path)
            .expect("out")
            .lines()
            .any(|line| line == "out"));
        assert_eq!(
            std::fs::read_to_string(err_path).expect("err").trim(),
            "err"
        );
    }

    #[tokio::test]
    async fn extra_env_overrides_the_pinned_values() {
        assert_eq!(
            worker_env_out(
                "extra",
                None,
                &[("LATTICEAI_PORT", "4900"), ("LATTICEAI_EXTRA", "yes")]
            )
            .await,
            "4900|yes"
        );
    }

    #[cfg(windows)]
    #[test]
    fn a_worker_ends_when_its_host_is_killed() {
        let dir = tempfile::tempdir().expect("tempdir");
        let output = dir.path().join("worker.txt");
        let command = worker_fixture_command();
        let mut host = std::process::Command::new(&command.program)
            .args(&command.args)
            .envs(fixture_env("hosting", Some(&output)))
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("host");
        let eventually = |what: &dyn Fn() -> bool| {
            let start = std::time::Instant::now();
            while !what() && start.elapsed() < Duration::from_secs(20) {
                std::thread::sleep(Duration::from_millis(50));
            }
            what()
        };
        let ready = dir.path().join("worker.txt.worker");
        let started = eventually(&|| output.exists() && ready.exists());
        let worker = std::fs::read_to_string(&output)
            .ok()
            .and_then(|id| id.parse::<u32>().ok());
        let lived = worker.is_some_and(is_alive);
        host.kill().expect("kill");
        host.wait().expect("wait");
        assert!(started && lived, "the worker did not start");
        assert!(eventually(&|| !worker.is_some_and(is_alive)));
    }

    #[tokio::test]
    async fn a_worker_is_told_which_process_it_belongs_to() {
        assert_eq!(
            worker_env_out("host", None, &[]).await,
            std::process::id().to_string()
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn terminate_stops_a_normal_child_and_is_alive_flips() {
        let mut child = spawn_worker(
            &sh_command("while true; do sleep 0.05; done"),
            4899,
            None,
            WorkerDirs::default(),
            &StaticProbe::new(),
            &[],
            None,
        )
        .expect("spawn");
        let pid = child.id().expect("pid");
        assert!(is_alive(pid));
        assert_eq!(terminate(pid), SignalOutcome::Delivered);
        let status = tokio::time::timeout(Duration::from_secs(5), child.wait())
            .await
            .expect("child exits after SIGTERM")
            .expect("wait");
        assert!(!status.success(), "signalled child does not exit cleanly");
    }

    async fn wait_for_marker(marker: &std::path::Path) {
        for _ in 0..500 {
            if marker.exists() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("child never signalled readiness at {}", marker.display());
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn force_kill_stops_a_child_that_ignores_sigterm() {
        let dir = tempfile::tempdir().expect("tempdir");
        let marker = dir.path().join("ready");
        let script = format!(
            "trap '' TERM; : > {}; while true; do sleep 0.05; done",
            marker.display()
        );
        let mut child = spawn_worker(
            &sh_command(&script),
            4899,
            None,
            WorkerDirs::default(),
            &StaticProbe::new(),
            &[],
            None,
        )
        .expect("spawn");
        let pid = child.id().expect("pid");
        wait_for_marker(&marker).await;
        assert_eq!(terminate(pid), SignalOutcome::Delivered);
        tokio::time::sleep(Duration::from_millis(150)).await;
        assert!(child.try_wait().expect("try_wait").is_none());
        assert_eq!(force_kill(pid), SignalOutcome::Delivered);
        tokio::time::timeout(Duration::from_secs(5), child.wait())
            .await
            .expect("child exits after SIGKILL")
            .expect("wait");
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn child_handle_stops_a_worker_when_posix_signals_are_unavailable() {
        let dir = tempfile::tempdir().expect("tempdir");
        let marker = dir.path().join("ready");
        let mut child = spawn_worker(
            &worker_fixture_command(),
            4899,
            None,
            WorkerDirs::default(),
            &StaticProbe::new(),
            &fixture_env("block", Some(&marker)),
            None,
        )
        .expect("spawn");
        wait_for_marker(&marker).await;
        let pid = child.id().expect("child ID");
        assert!(is_alive(pid));
        assert_eq!(terminate(pid), SignalOutcome::Unsupported);
        assert!(child.try_wait().expect("running state").is_none());
        assert_eq!(force_kill(pid), SignalOutcome::Unsupported);
        tokio::time::timeout(Duration::from_secs(5), child.kill())
            .await
            .expect("child kill completes")
            .expect("kill");
        assert!(!child.wait().await.expect("exit status").success());
        assert!(!is_alive(pid));
    }

    #[test]
    fn signalling_a_dead_pid_reports_gone() {
        #[cfg(unix)]
        {
            assert_eq!(terminate(u32::MAX / 2), SignalOutcome::Gone);
            assert!(!is_alive(u32::MAX / 2));
        }
        #[cfg(windows)]
        {
            assert_eq!(terminate(u32::MAX / 2), SignalOutcome::Unsupported);
            assert_eq!(force_kill(u32::MAX / 2), SignalOutcome::Unsupported);
        }
    }

    #[tokio::test]
    async fn a_missing_program_is_a_spawn_error_not_a_panic() {
        let cmd = WorkerCommand {
            program: "/definitely/not/here".into(),
            args: vec![],
            cwd: None,
            python_root: None,
            origin: CommandOrigin::PythonModule,
        };
        let err = spawn_worker(
            &cmd,
            4825,
            None,
            WorkerDirs::default(),
            &StaticProbe::new(),
            &[],
            None,
        )
        .expect_err("must fail");
        assert_eq!(err.kind(), std::io::ErrorKind::NotFound);
    }
}

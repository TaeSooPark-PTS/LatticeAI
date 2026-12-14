mod common;

use std::process::Stdio;
use std::time::Duration;

use common::{client, json, FakeWorker};
use tokio::process::Command;

fn free_port() -> u16 {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
    listener.local_addr().expect("addr").port()
}

#[tokio::test]
async fn the_binary_fronts_an_existing_worker_and_shuts_down_cleanly() {
    let worker = FakeWorker::start().await;
    let gateway_port = free_port();

    let scratch = tempfile::tempdir().expect("scratch");
    let agent_root = scratch.path().join("agent_workspace");
    let data_dir = scratch.path().join("data");
    let discovery = scratch.path().join("home").join("host.json");
    let mut command = Command::new(env!("CARGO_BIN_EXE_lattice-host"));
    #[cfg(windows)]
    let _console = connect_test_console(&mut command);
    let mut child = command
        .args([
            "--no-spawn",
            "--port",
            &gateway_port.to_string(),
            "--worker-port",
            &worker.port().to_string(),
        ])
        .env("LATTICEAI_DATA_DIR", &data_dir)
        .env("LATTICEAI_AGENT_ROOT", &agent_root)
        .env("LATTICEAI_HOST_DISCOVERY", &discovery)
        .env_remove("LATTICEAI_LOCAL_TOKEN")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .expect("spawn lattice-host");

    let base = format!("http://127.0.0.1:{gateway_port}");
    let http = client();

    let mut ready = false;
    for _ in 0..200 {
        if http
            .get(format!("{base}/host/health"))
            .send()
            .await
            .map(|response| response.status().is_success())
            .unwrap_or(false)
        {
            ready = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(ready, "the gateway never answered on {base}/host/health");

    let published: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&discovery).expect("host.json"))
            .expect("discovery json");
    assert_eq!(published["schema"], "lattice.host.v1");
    assert_eq!(published["port"], gateway_port);
    assert_eq!(published["token_policy"], "required");
    let token = published["token"].as_str().expect("token").to_string();
    let anonymous = http
        .get(format!("{base}/models"))
        .send()
        .await
        .expect("anonymous request");
    assert_eq!(
        anonymous.status(),
        401,
        "the shipped binary gates the API behind the install token"
    );
    let mut headers = reqwest::header::HeaderMap::new();
    headers.insert(
        reqwest::header::AUTHORIZATION,
        format!("Bearer {token}").parse().expect("header"),
    );
    let http = reqwest::Client::builder()
        .no_proxy()
        .default_headers(headers)
        .build()
        .expect("client");

    let body = json(
        http.get(format!("{base}/host/health"))
            .send()
            .await
            .expect("health"),
    )
    .await;
    assert_eq!(body["status"], "ok");
    assert_eq!(body["worker_healthy"], true);
    assert_eq!(
        body["worker"]["supervised"], false,
        "--no-spawn was honoured"
    );
    assert_eq!(body["worker"]["port"], worker.port());

    let models_response = http
        .get(format!("{base}/models"))
        .send()
        .await
        .expect("native models request");
    assert_eq!(models_response.status(), 200);
    let models_json = json(models_response).await;
    assert!(models_json["engines"].is_array(), "{models_json}");
    assert!(models_json["recommended"].is_array(), "{models_json}");

    let refused = http
        .get(format!("{base}/not-a-route"))
        .send()
        .await
        .expect("unknown path");
    assert_eq!(refused.status(), 404);
    assert_eq!(
        json(refused).await,
        serde_json::json!({"detail": "Not Found"}),
        "an unknown product path answers what FastAPI answered"
    );
    assert_eq!(
        worker
            .requests()
            .iter()
            .filter(|request| request.path() == "/not-a-route")
            .count(),
        0,
        "an off-allowlist path must never reach the worker"
    );

    let contract = json(
        http.get(format!("{base}/rust/agent/contract"))
            .send()
            .await
            .expect("contract"),
    )
    .await;
    assert!(contract["modes"].is_object(), "{contract}");

    let jobs = json(
        http.get(format!("{base}/host/jobs"))
            .send()
            .await
            .expect("jobs"),
    )
    .await;
    assert_eq!(jobs["enabled"], false, "{jobs}");
    assert_eq!(jobs["worker_origin"], worker.origin());
    assert_eq!(
        worker
            .requests()
            .iter()
            .filter(|request| request.path() == "/api/index/drain")
            .count(),
        0,
        "no timer means no drain"
    );

    request_shutdown(child.id().expect("pid"));
    let status = tokio::time::timeout(Duration::from_secs(10), child.wait())
        .await
        .expect("the binary exits after the shutdown signal")
        .expect("wait");
    assert!(status.success(), "clean exit, got {status}");
    assert!(
        !discovery.exists(),
        "a clean shutdown retracts the discovery file it published"
    );

    worker.shutdown();
}

#[cfg(unix)]
fn request_shutdown(pid: u32) {
    assert_eq!(
        lattice_host::supervisor::process::terminate(pid),
        lattice_host::supervisor::SignalOutcome::Delivered
    );
}

#[cfg(windows)]
struct TestConsole(bool);

#[cfg(windows)]
impl Drop for TestConsole {
    fn drop(&mut self) {
        if self.0 {
            // SAFETY: This test allocated the console itself (flag set), so freeing it once on drop is balanced.
            unsafe { windows_sys::Win32::System::Console::FreeConsole() };
        }
    }
}

#[cfg(windows)]
fn connect_test_console(command: &mut Command) -> TestConsole {
    use windows_sys::Win32::System::Console::{AllocConsole, GetConsoleCP};
    use windows_sys::Win32::System::Threading::CREATE_NEW_PROCESS_GROUP;

    // SAFETY: `GetConsoleCP` takes no arguments and only reports whether a console is attached.
    let needs_console = unsafe { GetConsoleCP() } == 0;
    if needs_console {
        assert_ne!(
            // SAFETY: `AllocConsole` takes no arguments; the test owns the console it creates and frees it in TestConsole::drop.
            unsafe { AllocConsole() },
            0,
            "{}",
            std::io::Error::last_os_error()
        );
    }
    command.creation_flags(CREATE_NEW_PROCESS_GROUP);
    TestConsole(needs_console)
}

#[cfg(windows)]
fn request_shutdown(pid: u32) {
    use windows_sys::Win32::System::Console::{GenerateConsoleCtrlEvent, CTRL_BREAK_EVENT};

    assert_ne!(pid, 0);
    assert_ne!(
        // SAFETY: `pid` is the process group id of the child spawned with CREATE_NEW_PROCESS_GROUP, and the event constant is valid.
        unsafe { GenerateConsoleCtrlEvent(CTRL_BREAK_EVENT, pid) },
        0,
        "{}",
        std::io::Error::last_os_error()
    );
}

use std::sync::Arc;
use std::time::{Duration, Instant};

use lattice_host::gateway::{bind_loopback, serve_gateway, GatewayState};
use lattice_host::supervisor::{StaticProbe, Supervisor, SupervisorConfig, WorkerMode};

async fn gateway(supervisor: &Supervisor) -> (String, tokio::task::JoinHandle<()>) {
    let listener = bind_loopback("127.0.0.1:0".parse().unwrap()).await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let state = GatewayState::new(Arc::new(supervisor.clone())).unwrap();
    let task = tokio::spawn(async move {
        serve_gateway(listener, Arc::new(state), std::future::pending())
            .await
            .unwrap();
    });
    (origin, task)
}

#[tokio::test]
async fn disabled_is_ready_without_resolving_python_and_rejects_worker_activation() {
    let config = SupervisorConfig::new(4825).with_worker_mode(WorkerMode::Disabled);
    let supervisor = Supervisor::with_probe(config, Arc::new(StaticProbe::new())).unwrap();
    let ready = supervisor.start().await.unwrap();
    assert!(ready.ready);
    assert!(!ready.running && !ready.healthy);
    assert!(ready.pid.is_none());
    assert!(supervisor
        .ensure_worker()
        .await
        .unwrap_err()
        .to_string()
        .contains("disabled"));
    let (origin, server) = gateway(&supervisor).await;
    let client = supervisor.client();
    let health: serde_json::Value = client
        .get(format!("{origin}/host/health"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(health["ready"], true);
    assert_eq!(health["worker_mode"], "disabled");
    assert_eq!(health["worker_healthy"], false);
    let unavailable = client
        .post(format!("{origin}/mlx/generate"))
        .send()
        .await
        .unwrap();
    assert_eq!(
        unavailable.status(),
        lattice_egress::StatusCode::SERVICE_UNAVAILABLE
    );
    server.abort();
    assert!(!supervisor.stop().await.ready);
}

#[tokio::test]
async fn auto_defers_python_resolution_until_a_worker_request() {
    let socket = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = socket.local_addr().unwrap().port();
    drop(socket);
    let config = SupervisorConfig::new(port).with_worker_mode(WorkerMode::Auto);
    let probe = StaticProbe::new()
        .with_env("LATTICEAI_EMBEDDING_PROVIDER", "hash")
        .with_env("LATTICEAI_LLM_PROVIDER", "ollama");
    let supervisor = Supervisor::with_probe(config, Arc::new(probe)).unwrap();
    let start = Instant::now();
    let ready = supervisor.start().await.unwrap();
    assert!(start.elapsed() < Duration::from_secs(2));
    assert!(ready.ready && ready.pid.is_none() && ready.last_error.is_none());

    let (gateway_origin, server) = gateway(&supervisor).await;
    let gateway_health: serde_json::Value = supervisor
        .client()
        .get(format!("{gateway_origin}/host/health"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(gateway_health["ready"], true);
    assert_eq!(gateway_health["worker_mode"], "auto");
    assert_eq!(gateway_health["worker_healthy"], false);
    server.abort();

    let origin = supervisor.worker_origin();
    let client = supervisor.client();
    let health = client.get(format!("{origin}/health")).send().await.unwrap();
    assert!(health.status().is_success());
    assert!(supervisor.status().last_error.is_none());

    let request = client
        .post(format!("{origin}/worker/llm/stream"))
        .send()
        .await
        .unwrap();
    assert_eq!(
        request.status(),
        lattice_egress::StatusCode::SERVICE_UNAVAILABLE
    );
    let refused: serde_json::Value = request.json().await.unwrap();
    assert_eq!(refused["error"], "worker_unavailable");
    assert_eq!(refused["code"], "backend_offline");
    assert_eq!(refused["action"], "reconnect_backend");
    assert_eq!(refused["retryable"], true);
    assert!(supervisor
        .status()
        .last_error
        .unwrap()
        .contains("worker unavailable"));
    supervisor.stop().await;
}

/// A free port outside the range of outgoing connections, with none of the other tests near it,
/// because the worker takes the next one.
#[cfg(unix)]
fn lonely_port() -> u16 {
    const APART: u16 = 32;
    const BLOCKS: u16 = 350;
    static NEXT: std::sync::atomic::AtomicU16 = std::sync::atomic::AtomicU16::new(0);
    let first = u16::try_from(std::process::id() % u32::from(BLOCKS)).unwrap();
    loop {
        let step = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        assert!(step < BLOCKS, "no free port");
        let port = 20_000 + (first + step) % BLOCKS * APART;
        if std::net::TcpListener::bind(("127.0.0.1", port)).is_ok() {
            return port;
        }
    }
}

#[cfg(unix)]
fn lazy_supervisor(dir: &std::path::Path, idle: std::time::Duration) -> Supervisor {
    let exe = std::env::current_exe().unwrap();
    std::os::unix::fs::symlink(&exe, dir.join("worker-test")).unwrap();
    let mut config = SupervisorConfig::new(lonely_port());
    config.worker_idle = Some(idle);
    let probe = StaticProbe::new()
        .with_env("LATTICEAI_EMBEDDING_PROVIDER", "hash")
        .with_env("LATTICEAI_LLM_PROVIDER", "llamacpp")
        .with_env("LATTICEAI_DESKTOP_BACKEND_CWD", &dir.to_string_lossy())
        .with_env(
            "LATTICEAI_DESKTOP_BACKEND_CMD",
            "./worker-test --ignored --exact fake_worker_process",
        );
    Supervisor::with_probe(config, Arc::new(probe)).unwrap()
}

#[cfg(unix)]
async fn worker_gone(supervisor: &Supervisor) -> bool {
    for _ in 0..100 {
        if !supervisor.status().running {
            return true;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    false
}

#[cfg(unix)]
#[tokio::test]
async fn an_idle_worker_rests_and_the_next_request_starts_another() {
    let temp = tempfile::tempdir().unwrap();
    let supervisor = lazy_supervisor(temp.path(), std::time::Duration::from_millis(300));
    supervisor.start().await.unwrap();
    let client = supervisor.client();
    let stream = format!("{}/worker/llm/stream", supervisor.worker_origin());
    let slow = format!("{}/worker/llm/slow", supervisor.worker_origin());
    let ask = |url: String| {
        let client = client.clone();
        async move { client.post(url).body("turn").send().await.unwrap() }
    };

    let held = ask(slow).await;
    let first = supervisor.status().pid.unwrap();
    assert_eq!(held.text().await.unwrap(), "startend");
    assert_eq!(
        supervisor.status().pid,
        Some(first),
        "a worker stays while its answer is being read"
    );
    assert!(worker_gone(&supervisor).await);
    let resting = supervisor.status();
    assert!(resting.ready && resting.last_error.is_none(), "{resting:?}");
    let health: serde_json::Value = client
        .get(format!("{}/health", supervisor.worker_origin()))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(health["worker"], "idle");
    assert!(!supervisor.status().running);

    let again = ask(stream).await.text().await.unwrap();
    let second = supervisor.status().pid.unwrap();
    assert_ne!(first, second);
    assert_eq!(again, format!("data: {second} turn\n\n"));
    assert_eq!(supervisor.status().restarts, 0);
    supervisor.stop().await;
}

#[cfg(unix)]
#[tokio::test]
async fn a_worker_that_holds_a_model_stays() {
    let temp = tempfile::tempdir().unwrap();
    let supervisor = lazy_supervisor(temp.path(), std::time::Duration::from_millis(50));
    supervisor.start().await.unwrap();
    let client = supervisor.client();
    let post = |path: &'static str| {
        let request = client
            .post(format!("{}{path}", supervisor.worker_origin()))
            .body("m");
        async move { request.send().await.unwrap().text().await.unwrap() }
    };
    post("/mlx/load").await;
    let pid = supervisor.status().pid.unwrap();
    tokio::time::sleep(std::time::Duration::from_millis(600)).await;
    assert_eq!(supervisor.status().pid, Some(pid));
    post("/mlx/unload").await;
    assert!(worker_gone(&supervisor).await);
    supervisor.stop().await;
}

#[cfg(unix)]
#[tokio::test]
async fn concurrent_first_requests_share_one_lazy_worker_and_stream_its_response() {
    let temp = tempfile::tempdir().unwrap();
    let supervisor = lazy_supervisor(temp.path(), std::time::Duration::from_secs(30));
    assert!(supervisor.start().await.unwrap().pid.is_none());

    let client = supervisor.client();
    let url = format!("{}/worker/llm/stream", supervisor.worker_origin());
    let request = || async { client.post(&url).body("turn").send().await.unwrap() };
    let (first, second) = tokio::join!(request(), request());
    assert!(first.status().is_success() && second.status().is_success());
    let pid = supervisor.status().pid.unwrap();
    let expected = format!("data: {pid} turn\n\n");
    assert_eq!(first.text().await.unwrap(), expected);
    assert_eq!(second.text().await.unwrap(), expected);
    assert!(!supervisor.stop().await.running);
}

#[cfg(unix)]
#[tokio::test]
#[ignore = "started by the lazy supervisor integration test"]
async fn fake_worker_process() {
    use axum::{
        routing::{get, post},
        Router,
    };
    let Ok(port) = std::env::var("LATTICEAI_PORT") else {
        return;
    };
    let listener = tokio::net::TcpListener::bind(format!("127.0.0.1:{port}"))
        .await
        .unwrap();
    let loaded = Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
    let (listed, loading, unloading) = (loaded.clone(), loaded.clone(), loaded);
    let app =
        Router::new()
            .route(
                "/health",
                get(|| async move {
                    axum::Json(serde_json::json!({"loaded": *listed.lock().unwrap()}))
                }),
            )
            .route(
                "/mlx/load",
                post(|model: String| async move { loading.lock().unwrap().push(model) }),
            )
            .route(
                "/mlx/unload",
                post(|| async move { unloading.lock().unwrap().clear() }),
            )
            .route(
                "/worker/llm/slow",
                post(|| async {
                    axum::body::Body::from_stream(futures_util::stream::unfold(
                        0,
                        |step| async move {
                            if step == 1 {
                                tokio::time::sleep(std::time::Duration::from_millis(900)).await;
                            }
                            let part = ["start", "end"].get(step)?;
                            Some((Ok::<_, std::io::Error>(*part), step + 1))
                        },
                    ))
                }),
            )
            .route(
                "/worker/llm/stream",
                post(|body: String| async move {
                    (
                        [(axum::http::header::CONTENT_TYPE, "text/event-stream")],
                        format!("data: {} {body}\n\n", std::process::id()),
                    )
                }),
            );
    axum::serve(listener, app).await.unwrap();
}

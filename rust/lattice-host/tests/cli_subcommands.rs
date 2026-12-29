use std::net::SocketAddr;
use std::process::Stdio;
use std::sync::Arc;

use axum::extract::Query;
use axum::http::{HeaderMap, StatusCode};
use axum::response::IntoResponse;
use axum::routing::{get, post};
use axum::{Json, Router};
use lattice_host::gateway::{serve_gateway, GatewayState, StatusProvider};
use lattice_host::supervisor::WorkerStatus;
use serde_json::{json, Value};
use tokio::io::AsyncWriteExt;
use tokio::net::TcpListener;
use tokio::process::Command;

fn cli(port: u16) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_lattice-host"));
    command
        .env("LATTICEAI_HOST", "127.0.0.1")
        .env("LATTICEAI_HOST_PORT", port.to_string())
        .env_remove("LATTICEAI_API_TOKEN")
        .env(
            "LATTICEAI_HOST_DISCOVERY",
            std::env::temp_dir().join("lattice-cli-tests-no-discovery.json"),
        )
        .kill_on_drop(true);
    command
}

async fn mock(router: Router) -> SocketAddr {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    addr
}

#[tokio::test]
async fn doctor_reports_the_sqlite_journal_integrity_and_optional_worker() {
    let directory = tempfile::tempdir().unwrap();
    let db = directory.path().join(lattice_base::paths::DB_FILE_NAME);
    let connection = lattice_base::store::open_read_write(&db).unwrap();
    connection
        .execute_batch("CREATE TABLE sample (id INTEGER)")
        .unwrap();
    let addr = mock(Router::new().route(
        "/host/status",
        get(|| async {
            Json(json!({"worker": {"running": false, "healthy": false, "port": 4826}}))
        }),
    ))
    .await;

    let report = cli(addr.port())
        .env("LATTICEAI_DATA_DIR", directory.path())
        .args(["doctor", "--json"])
        .output()
        .await
        .unwrap();
    assert!(
        report.status.success(),
        "{}",
        String::from_utf8_lossy(&report.stderr)
    );
    let value: Value = serde_json::from_slice(&report.stdout).unwrap();
    assert_eq!(value["sqlite"]["integrity"], "ok");
    assert_eq!(value["sqlite"]["journal_mode"], "wal");
    assert_eq!(value["sqlite"]["hnsw_snapshots"]["count"], 0);
    assert_eq!(value["gateway"]["port_open"], true);
    assert_eq!(value["worker"]["running"], false);
}

async fn doctor(directory: &std::path::Path, args: &[&str]) -> (bool, Value, String) {
    let closed = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = closed.local_addr().unwrap().port();
    drop(closed);
    let output = cli(port)
        .env("LATTICEAI_DATA_DIR", directory)
        .args(["doctor", "--json"])
        .args(args)
        .output()
        .await
        .unwrap();
    (
        output.status.success(),
        serde_json::from_slice(&output.stdout).unwrap_or(Value::Null),
        String::from_utf8_lossy(&output.stderr).into_owned(),
    )
}

fn brain(directory: &std::path::Path) -> std::path::PathBuf {
    let db = directory.join(lattice_base::paths::DB_FILE_NAME);
    std::fs::copy(
        concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../fixtures/http/brain_store.sqlite"
        ),
        &db,
    )
    .unwrap();
    db
}

#[tokio::test]
async fn doctor_repairs_what_can_be_computed_again_only_when_told_to() {
    let directory = tempfile::tempdir().unwrap();
    let db = brain(directory.path());
    rusqlite::Connection::open(&db)
        .unwrap()
        .execute_batch("DELETE FROM node_fts_data WHERE id > 10")
        .unwrap();
    let ann = directory.path().join("ann");
    std::fs::create_dir(&ann).unwrap();
    std::fs::write(ann.join("broken.v2"), b"noise").unwrap();

    let (ok, report, _) = doctor(directory.path(), &["--repair"]).await;
    assert!(!ok);
    assert_eq!(report["applied"], false);
    assert_eq!(report["store"]["damage"]["word_indexes"][0], "node_fts");
    assert_eq!(report["vector_indexes"]["damaged"], 1);
    assert!(ann.join("broken.v2").exists());

    let (ok, report, err) = doctor(directory.path(), &["--repair", "--apply"]).await;
    assert!(ok, "{err}");
    assert_eq!(report["applied"], true);
    assert_eq!(report["status"], "ok");
    assert!(!ann.join("broken.v2").exists());
    assert!(std::path::Path::new(report["store"]["backup"].as_str().unwrap()).is_file());

    let (ok, report, err) = doctor(directory.path(), &["--repair"]).await;
    assert!(ok, "{err}");
    assert_eq!(report["next"], Value::Null);
}

#[tokio::test]
async fn doctor_puts_the_copy_from_before_an_upgrade_back() {
    let directory = tempfile::tempdir().unwrap();
    let db = brain(directory.path());
    let format = |db: &std::path::Path| -> i64 {
        rusqlite::Connection::open(db)
            .unwrap()
            .query_row("PRAGMA user_version", [], |row| row.get(0))
            .unwrap()
    };
    let old = format(&db);
    drop(
        lattice_graph_store::graph_write::GraphWriter::open(
            std::sync::Arc::new(lattice_base::store::Store::open(&db).unwrap()),
            directory.path().join("blobs"),
        )
        .unwrap(),
    );
    let new = format(&db);
    assert!(new > old);

    let (ok, listed, err) = doctor(directory.path(), &["--backups"]).await;
    assert!(ok, "{err}");
    let file = listed["backups"][0]["file"].as_str().unwrap();
    let (ok, report, err) = doctor(directory.path(), &["--restore-upgrade", file]).await;
    assert!(ok, "{err}");
    assert_eq!(report["restored"]["format"], old);
    assert_eq!(format(&db), old);
}

#[tokio::test]
async fn doctor_leaves_the_store_of_a_running_host_alone() {
    let directory = tempfile::tempdir().unwrap();
    brain(directory.path());
    let addr = mock(Router::new()).await;
    for args in [["--repair", "--apply"], ["--restore-upgrade", "latest"]] {
        let output = cli(addr.port())
            .env("LATTICEAI_DATA_DIR", directory.path())
            .arg("doctor")
            .args(args)
            .output()
            .await
            .unwrap();
        assert!(!output.status.success());
        assert!(String::from_utf8_lossy(&output.stderr).contains("running"));
    }
}

#[tokio::test]
async fn search_json_uses_the_selected_mode_and_workspace() {
    let addr = mock(Router::new().route("/api/search/keyword", get(
        |headers: HeaderMap, Query(params): Query<std::collections::BTreeMap<String, String>>| async move {
            assert_eq!(headers["x-workspace-id"], "engineering");
            assert_eq!(params["q"], "release notes");
            assert_eq!(params["workspace_id"], "engineering");
            assert_eq!(params["type"], "Document");
            Json(json!({"matches": [
                {"id": "match", "type": "Document", "metadata": {"workspace_id": "engineering"}},
                {"id": "other", "type": "Document", "metadata": {"workspace_id": "other"}},
                {"id": "wrong-type", "type": "Note", "metadata": {"workspace_id": "engineering"}}
            ]}))
        },
    ))).await;
    let response = cli(addr.port())
        .args([
            "search",
            "release",
            "notes",
            "--json",
            "--mode",
            "keyword",
            "--workspace",
            "engineering",
            "--type",
            "Document",
            "--limit",
            "1",
        ])
        .output()
        .await
        .unwrap();
    assert!(
        response.status.success(),
        "{}",
        String::from_utf8_lossy(&response.stderr)
    );
    let payload: Value = serde_json::from_slice(&response.stdout).unwrap();
    assert_eq!(payload["matches"].as_array().unwrap().len(), 1);
    assert_eq!(payload["matches"][0]["id"], "match");
}

#[tokio::test]
async fn mcp_stdio_forwards_rpc_messages_and_suppresses_notification_responses() {
    let addr = mock(Router::new().route(
        "/mcp",
        post(|Json(body): Json<Value>| async move {
            if body["method"] == "notifications/initialized" {
                return StatusCode::ACCEPTED.into_response();
            }
            Json(json!({"jsonrpc":"2.0","id":body["id"],"result":{"method":body["method"]}}))
                .into_response()
        }),
    ))
    .await;
    let mut child = cli(addr.port())
        .arg("mcp-stdio")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    stdin
        .write_all(
            concat!(
                r#"{"jsonrpc":"2.0","id":1,"method":"initialize"}"#,
                "\n",
                r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#,
                "\n",
                r#"{"jsonrpc":"2.0","id":2,"method":"tools/list"}"#,
                "\n",
            )
            .as_bytes(),
        )
        .await
        .unwrap();
    stdin.shutdown().await.unwrap();
    drop(stdin);
    let response = child.wait_with_output().await.unwrap();
    assert!(
        response.status.success(),
        "{}",
        String::from_utf8_lossy(&response.stderr)
    );
    assert!(response.stderr.is_empty());
    let lines: Vec<Value> = String::from_utf8(response.stdout)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(lines.len(), 2);
    assert_eq!(lines[0]["id"], 1);
    assert_eq!(lines[1]["result"]["method"], "tools/list");
}

struct Worker(SocketAddr);

impl StatusProvider for Worker {
    fn status(&self) -> WorkerStatus {
        WorkerStatus::idle(self.0.port(), false)
    }

    fn worker_origin(&self) -> String {
        format!("http://{}", self.0)
    }
}

#[tokio::test]
async fn metrics_correlate_proxied_requests_and_export_bounded_route_labels() {
    let worker = mock(Router::new().route(
        "/health",
        get(|headers: HeaderMap| async move {
            Json(json!({"correlation": headers["x-request-id"].to_str().unwrap()}))
        }),
    ))
    .await;
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let gateway = format!("http://{}", listener.local_addr().unwrap());
    let state = Arc::new(GatewayState::new(Arc::new(Worker(worker))).unwrap());
    tokio::spawn(serve_gateway(listener, state, std::future::pending()));
    let client = lattice_egress::http_client::HttpClientSpec::new(
        lattice_egress::http_client::HttpPurpose::LocalService,
    )
    .build()
    .expect("client");

    let id = "a9241cb2-9a77-4f58-9dde-01020af79070";
    let response = client
        .get(format!("{gateway}/health"))
        .header("x-request-id", id)
        .send()
        .await
        .unwrap();
    assert_eq!(response.headers()["x-request-id"], id);
    let payload: Value = serde_json::from_slice(&response.bytes().await.unwrap()).unwrap();
    assert_eq!(payload["correlation"], id);

    let response = client
        .get(format!("{gateway}/never-label-this-path"))
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::NOT_FOUND);
    let assigned = response.headers()["x-request-id"].to_str().unwrap();
    assert_eq!(assigned.len(), 36);
    assert_eq!(&assigned[14..15], "4");

    let response = client
        .get(format!("{gateway}/host/metrics"))
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert!(response.headers()["content-type"]
        .to_str()
        .unwrap()
        .starts_with("text/plain; version=0.0.4"));
    let output = response.text().await.unwrap();
    assert!(
        output.contains("lattice_http_requests_total{route=\"/health\",status_class=\"2xx\"} 1"),
        "{output}"
    );
    assert!(output.contains("lattice_http_request_duration_seconds_count{route=\"/health\"} 1"));
    assert!(output.contains("lattice_worker_running 0"));
    assert!(output.contains("lattice_hnsw_cache_total"));
    assert!(!output.contains("never-label-this-path"));
}

#[tokio::test]
async fn ingest_keeps_a_non_ascii_filename_and_explicit_privacy_on_the_wire() {
    let directory = tempfile::tempdir().unwrap();
    let file = directory.path().join("분기 요약.txt");
    std::fs::write(&file, "a private note").unwrap();
    let addr = mock(Router::new().route(
        "/upload/document",
        post(|headers: HeaderMap, bytes: axum::body::Bytes| async move {
            assert_eq!(headers["x-workspace-id"], "engineering");
            assert_eq!(headers["x-lattice-visibility"], "private");
            assert!(headers["content-type"]
                .to_str()
                .unwrap()
                .starts_with("multipart/form-data; boundary="));
            let body = std::str::from_utf8(&bytes).unwrap();
            assert!(body.contains("filename=\"분기 요약.txt\""));
            assert!(body.contains("a private note"));
            Json(json!({"status": "ok"}))
        }),
    ))
    .await;

    let response = cli(addr.port())
        .arg("ingest")
        .arg(file)
        .args(["--workspace", "engineering", "--private"])
        .output()
        .await
        .unwrap();
    assert!(
        response.status.success(),
        "{}",
        String::from_utf8_lossy(&response.stderr)
    );
}

#[tokio::test]
async fn local_only_chat_passes_the_network_boundary_and_collects_stream_frames() {
    let addr = mock(Router::new().route(
        "/chat",
        post(|Json(body): Json<Value>| async move {
            assert_eq!(body["network_mode"], "local_only");
            assert_eq!(body["stream"], true);
            (
                [("content-type", "text/event-stream")],
                concat!("data: ", r#"{"chunk":"안녕"}"#, "\n\ndata: [DONE]\n\n"),
            )
        }),
    ))
    .await;

    let response = cli(addr.port())
        .args(["chat", "hi", "--stream", "--local-only", "--json"])
        .output()
        .await
        .unwrap();
    assert!(
        response.status.success(),
        "{}",
        String::from_utf8_lossy(&response.stderr)
    );
    let payload: Value = serde_json::from_slice(&response.stdout).unwrap();
    assert_eq!(payload["chunk"], "안녕");
}

#[tokio::test]
async fn stop_asks_the_running_host_to_stop_everything() {
    let stops = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let heard = stops.clone();
    let addr = mock(Router::new().route(
        "/api/screen/stop",
        post(|headers: HeaderMap| async move {
            assert_eq!(headers["authorization"], "Bearer key");
            heard.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Json(json!({}))
        }),
    ))
    .await;
    let run = |args: &'static [&'static str]| {
        cli(addr.port())
            .env("LATTICEAI_API_TOKEN", "key")
            .args(args)
            .output()
    };
    let stopped = run(&["stop"]).await.unwrap();
    assert!(stopped.status.success());
    assert_eq!(stopped.stdout, b"stopped\n");
    assert_eq!(run(&["stop", "now"]).await.unwrap().status.code(), Some(2));
    assert_eq!(stops.load(std::sync::atomic::Ordering::SeqCst), 1);
}

#[tokio::test]
async fn backup_verify_accepts_the_created_zip_by_path_and_as_the_latest_backup() {
    use lattice_auth::{AuthConfig, AuthState, Clock};
    use lattice_base::store::{RuntimeConfig, Store};
    use lattice_graph_store::graph_write::GraphWriter;
    use lattice_platform::portability::{self, PortabilityState};

    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let config = RuntimeConfig::resolve(root.to_str(), None, None, None);
    let store = Arc::new(Store::open(&config.graph_db_path()).unwrap());
    let graph = GraphWriter::open(store, root.join("knowledge_graph_blobs")).unwrap();
    let mut auth = AuthConfig::from_map(&Default::default(), None);
    auth.data_dir = root.to_path_buf();
    auth.require_auth = false;
    let mut state = PortabilityState::new(AuthState::with_clock(auth, Clock::system()), config);
    state.graph = Some(graph);
    let addr = mock(portability::router(state)).await;
    let invoke = |args: &[&str]| {
        let mut cmd = cli(addr.port());
        cmd.env("LATTICEAI_DATA_DIR", root).args(args);
        async move { cmd.output().await.unwrap() }
    };
    let created = invoke(&["backup", "create"]).await;
    assert!(
        created.status.success(),
        "{}",
        String::from_utf8_lossy(&created.stderr)
    );
    let backup: Value = serde_json::from_slice(&created.stdout).unwrap();
    let path = backup["path"].as_str().unwrap();
    for args in [vec!["backup", "verify", path], vec!["backup", "verify"]] {
        let checked = invoke(&args).await;
        assert!(
            checked.status.success(),
            "{}",
            String::from_utf8_lossy(&checked.stderr)
        );
        let info: Value = serde_json::from_slice(&checked.stdout).unwrap();
        assert_eq!(info["verified"], true);
        assert_eq!(info["signature_verified"], false);
        assert_eq!(info["integrity_check"], "ok");
    }
    let mut bytes = std::fs::read(path).unwrap();
    bytes[80] ^= 1;
    std::fs::write(path, bytes).unwrap();
    assert!(!invoke(&["backup", "verify", path]).await.status.success());
}

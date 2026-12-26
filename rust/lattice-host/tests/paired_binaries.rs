mod common;

use std::collections::BTreeSet;
use std::path::PathBuf;
use std::process::Stdio;
use std::time::{Duration, Instant};

use common::FakeWorker;
use serde_json::{json, Value};
use tokio::process::{Child, Command};

const PATIENCE: Duration = Duration::from_secs(120);

/// The shipped program with its own data folder, ports and home.
struct Program {
    child: Child,
    worker: FakeWorker,
    folder: tempfile::TempDir,
    http: reqwest::Client,
    base: String,
}

fn free_port() -> u16 {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    listener.local_addr().unwrap().port()
}

impl Program {
    async fn start() -> Self {
        let folder = tempfile::tempdir().unwrap();
        let worker = FakeWorker::start().await;
        let (child, http, base) = launch(&folder.path().to_path_buf(), worker.port()).await;
        Self {
            child,
            worker,
            folder,
            http,
            base,
        }
    }

    async fn kill(&mut self) {
        self.child.kill().await.unwrap();
    }

    async fn start_again(&mut self) {
        let folder = self.folder.path().to_path_buf();
        (self.child, self.http, self.base) = launch(&folder, self.worker.port()).await;
    }

    async fn call(&self, method: &str, path: &str, body: Value) -> (u16, Value) {
        let method = reqwest::Method::from_bytes(method.as_bytes()).unwrap();
        let answer = self
            .http
            .request(method, format!("{}{path}", self.base))
            .json(&body)
            .send()
            .await
            .unwrap();
        let status = answer.status().as_u16();
        (status, answer.json().await.unwrap_or(Value::Null))
    }

    async fn ok(&self, method: &str, path: &str, body: Value) -> Value {
        let (status, answer) = self.call(method, path, body).await;
        assert_eq!(status, 200, "{method} {path}: {answer}");
        answer
    }

    async fn devices(&self) -> Value {
        self.ok("GET", "/api/devices", json!({})).await
    }

    async fn until(&self, what: &str, is: impl Fn(&Value) -> bool) -> Value {
        let started = Instant::now();
        loop {
            let seen = self.devices().await;
            if is(&seen) {
                return seen;
            }
            assert!(started.elapsed() < PATIENCE, "{what}: {seen:#}");
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
    }

    async fn turn_on(&self, name: &str) {
        let on = json!({"enabled": true, "name": name, "address": "127.0.0.1"});
        self.ok("PUT", "/api/devices/settings", on).await;
        self.listening().await;
    }

    async fn listening(&self) {
        self.until("listening", |seen| seen["reach"]["state"] == "on")
            .await;
    }

    async fn write(&self, title: &str, visibility: &str) {
        let note = json!({"type": "note", "title": title, "content": format!("text of {title}"),
            "visibility": visibility});
        self.ok("POST", "/knowledge-graph/ingest", note).await;
    }

    fn database(&self) -> PathBuf {
        self.folder
            .path()
            .join("data")
            .join("knowledge_graph.sqlite")
    }

    fn titles(&self) -> BTreeSet<String> {
        let store = lattice_base::store::Store::open(&self.database()).unwrap();
        store
            .with_read_conn(|conn| {
                let mut rows = conn.prepare("SELECT title FROM nodes WHERE type = 'Document'")?;
                let rows = rows.query_map([], |row| row.get(0))?;
                Ok(rows.collect::<Result<_, _>>()?)
            })
            .unwrap()
    }

    async fn has(&self, titles: &[&str]) {
        let wanted: BTreeSet<String> = titles.iter().map(|title| (*title).to_owned()).collect();
        let started = Instant::now();
        while self.titles() != wanted {
            let seen = self.titles();
            assert!(started.elapsed() < PATIENCE, "{wanted:?} is not {seen:?}");
            self.call("POST", "/api/devices/sync", json!({})).await;
            tokio::time::sleep(Duration::from_millis(300)).await;
        }
    }
}

async fn launch(folder: &PathBuf, worker: u16) -> (Child, reqwest::Client, String) {
    let port = free_port();
    let discovery = folder.join("host.json");
    let _ = std::fs::remove_file(&discovery);
    let child = Command::new(env!("CARGO_BIN_EXE_lattice-host"))
        .args(["--no-spawn", "--port", &port.to_string()])
        .args(["--worker-port", &worker.to_string()])
        .env("HOME", folder)
        .env("LATTICEAI_DATA_DIR", folder.join("data"))
        .env("LATTICEAI_AGENT_ROOT", folder.join("agent"))
        .env("LATTICEAI_HOST_DISCOVERY", &discovery)
        .env("LATTICEAI_DEVICE_KEY_STORE", "file")
        .env_remove("LATTICEAI_LOCAL_TOKEN")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let base = format!("http://127.0.0.1:{port}");
    let started = Instant::now();
    loop {
        let health = common::client().get(format!("{base}/host/health"));
        if health.send().await.is_ok_and(|it| it.status().is_success()) {
            break;
        }
        assert!(started.elapsed() < PATIENCE, "the program did not start");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let published = std::fs::read_to_string(&discovery).unwrap();
    let published: Value = serde_json::from_str(&published).unwrap();
    let bearer = format!("Bearer {}", published["token"].as_str().unwrap());
    let mut headers = reqwest::header::HeaderMap::new();
    headers.insert("authorization", bearer.parse().unwrap());
    let http = reqwest::Client::builder()
        .no_proxy()
        .default_headers(headers)
        .build()
        .unwrap();
    (child, http, base)
}

#[tokio::test(flavor = "multi_thread")]
async fn two_programs_pair_sync_survive_a_kill_and_part() {
    let (one, mut two) = (Program::start().await, Program::start().await);
    assert_eq!(one.devices().await["reach"]["state"], "off");
    one.turn_on("One").await;
    two.turn_on("Two").await;
    let shown = one.ok("POST", "/api/devices/pairing", json!({})).await;
    let code = json!({"code": shown["code"]});
    let compare = two.ok("POST", "/api/devices/pairing/join", code).await;
    let digits = json!({"digits": compare["digits"]});
    one.until("digits", |seen| {
        seen["pairing"]["digits"] == digits["digits"]
    })
    .await;
    for program in [&two, &one] {
        let path = "/api/devices/pairing/confirm";
        program.ok("POST", path, digits.clone()).await;
    }
    for program in [&two, &one] {
        program
            .until("paired", |seen| seen["devices"][0]["id"].is_string())
            .await;
    }

    one.write("Guide", "workspace").await;
    one.write("Diary", "private").await;
    let device = two.devices().await["device"]["id"].clone();
    let share = json!({"device": device, "name": "Home", "policy": {}});
    one.ok("POST", "/api/devices/shares", share).await;
    let seen = two
        .until("an offer", |seen| seen["offers"][0]["id"].is_string())
        .await;
    let offer = seen["offers"][0]["id"].as_str().unwrap();
    let accept = format!("/api/devices/shares/{offer}/accept");
    two.ok("POST", &accept, json!({})).await;
    two.write("List", "workspace").await;
    two.has(&["Guide", "List"]).await;
    one.has(&["Diary", "Guide", "List"]).await;

    for at in 0..20 {
        one.write(&format!("Page {at}"), "workspace").await;
    }
    one.call("POST", "/api/devices/sync", json!({})).await;
    two.kill().await;
    one.write("While away", "workspace").await;
    two.start_again().await;
    two.listening().await;
    two.write("After the kill", "workspace").await;
    let pages: Vec<String> = (0..20).map(|at| format!("Page {at}")).collect();
    let mut all: Vec<&str> = pages.iter().map(String::as_str).collect();
    all.extend(["Guide", "List", "While away", "After the kill"]);
    two.has(&all).await;
    all.push("Diary");
    one.has(&all).await;

    let device = device.as_str().unwrap();
    let path = format!("/api/devices/peers/{device}");
    one.ok("DELETE", &path, json!({})).await;
    one.write("Not for two", "workspace").await;
    two.call("POST", "/api/devices/sync", json!({})).await;
    two.until("a refusal", |seen| {
        seen["devices"][0]["last"]["ok"] == false
    })
    .await;
    assert!(!two.titles().contains("Not for two"));
}

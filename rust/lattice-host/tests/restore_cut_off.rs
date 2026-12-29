mod common;

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use common::client;
use serde_json::{json, Value};
use tokio::process::{Child, Command};

const GRAPH: &str = "knowledge_graph.sqlite";
const SIDE: [&str; 2] = ["durable_workflows.sqlite", "harness_memory.sqlite"];
const BLOBS: &str = "knowledge_graph_blobs";
const PLAN: &str = "restore_in_progress.json";
const PASSPHRASE: &str = "a passphrase for this test";

struct Host {
    child: Child,
    base: String,
    token: String,
}

impl Host {
    async fn start(root: &Path) -> Self {
        let port = {
            let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            listener.local_addr().unwrap().port()
        };
        let discovery = root.join("home").join("host.json");
        let _ = std::fs::remove_file(&discovery);
        let child = Command::new(env!("CARGO_BIN_EXE_lattice-host"))
            .args([
                "--no-spawn",
                "--port",
                &port.to_string(),
                "--worker-port",
                "9",
            ])
            .env("HOME", root)
            .env("LATTICEAI_DATA_DIR", root.join("data"))
            .env("LATTICEAI_AGENT_ROOT", root.join("agent"))
            .env("LATTICEAI_HOST_DISCOVERY", &discovery)
            .env_remove("LATTICEAI_LOCAL_TOKEN")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        let base = format!("http://127.0.0.1:{port}");
        for _ in 0..600 {
            let answered = client().get(format!("{base}/host/health")).send().await;
            if answered.is_ok_and(|reply| reply.status().is_success()) {
                let found = std::fs::read_to_string(&discovery).unwrap();
                let found: Value = serde_json::from_str(&found).unwrap();
                let token = found["token"].as_str().unwrap().to_owned();
                return Self { child, base, token };
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        panic!("the host did not start");
    }

    async fn post(&self, route: &str, body: Value) -> Value {
        let reply = client()
            .post(format!("{}{route}", self.base))
            .bearer_auth(&self.token)
            .json(&body)
            .send()
            .await
            .unwrap();
        let status = reply.status();
        let reply = reply.json::<Value>().await.unwrap();
        assert!(status.is_success(), "{route} {status} {reply}");
        reply
    }

    async fn kill(mut self) {
        self.child.kill().await.unwrap();
    }
}

fn mark(data: &Path, value: &str) {
    for name in [GRAPH, SIDE[0], SIDE[1]] {
        let conn = lattice_base::store::open_read_write(&data.join(name)).unwrap();
        conn.busy_timeout(Duration::from_secs(5)).unwrap();
        conn.execute_batch(&format!(
            "CREATE TABLE IF NOT EXISTS restore_mark(value TEXT);
             DELETE FROM restore_mark;
             INSERT INTO restore_mark VALUES ('{value}');"
        ))
        .unwrap();
    }
    let blobs = data.join(BLOBS);
    std::fs::create_dir_all(&blobs).unwrap();
    for index in 0..200 {
        std::fs::write(blobs.join(format!("mark-{index}")), value).unwrap();
    }
}

fn marks(data: &Path) -> Vec<String> {
    let mut found: Vec<String> = [GRAPH, SIDE[0], SIDE[1]]
        .iter()
        .map(|name| {
            let conn = lattice_base::store::open_read_only(&data.join(name)).unwrap();
            let healthy: String = conn
                .query_row("PRAGMA integrity_check", [], |row| row.get(0))
                .unwrap();
            assert_eq!(healthy, "ok", "{name}");
            conn.query_row("SELECT value FROM restore_mark", [], |row| row.get(0))
                .unwrap()
        })
        .collect();
    for index in 0..200 {
        found
            .push(std::fs::read_to_string(data.join(BLOBS).join(format!("mark-{index}"))).unwrap());
    }
    found.dedup();
    found
}

async fn prepared(root: &Path) -> (Host, PathBuf) {
    let data = root.join("data");
    let host = Host::start(root).await;
    mark(&data, "archived");
    let archive = host
        .post(
            "/api/knowledge-graph/archive",
            json!({"passphrase": PASSPHRASE}),
        )
        .await;
    mark(&data, "current");
    (host, PathBuf::from(archive["path"].as_str().unwrap()))
}

fn restore(host: &Host, archive: &Path) -> tokio::task::JoinHandle<bool> {
    let request = client()
        .post(format!("{}/api/knowledge-graph/archive/restore", host.base))
        .bearer_auth(&host.token)
        .json(&json!({
            "path": archive, "passphrase": PASSPHRASE, "mode": "replace", "confirm": true
        }));
    tokio::spawn(async move {
        match request.send().await {
            Ok(reply) => reply.status().is_success() && reply.bytes().await.is_ok(),
            Err(_) => false,
        }
    })
}

#[tokio::test(flavor = "multi_thread")]
async fn a_host_killed_during_a_restore_starts_with_one_generation_of_data() {
    let rounds: u64 = std::env::var("LATTICE_RESTORE_KILL_ROUNDS")
        .ok()
        .and_then(|rounds| rounds.parse().ok())
        .unwrap_or(8);
    let root = tempfile::tempdir().unwrap();
    let data = root.path().join("data");
    let (mut host, archive) = prepared(root.path()).await;
    let (mut undone, mut kept) = (0, 0);
    for round in 0..rounds {
        let answer = restore(&host, &archive);
        let plan = data.join(PLAN);
        while !plan.exists() && !answer.is_finished() {
            std::thread::sleep(Duration::from_micros(50));
        }
        std::thread::sleep(Duration::from_micros(round * 2_300 % 21_000));
        host.kill().await;
        let answered = answer.await.unwrap();
        let cut_off = plan.exists();
        host = Host::start(root.path()).await;
        assert!(!plan.exists());
        let found = marks(&data);
        let expected = if cut_off { "current" } else { "archived" };
        assert_eq!(found, [expected], "round {round}");
        assert!(!(cut_off && answered), "round {round} answered too early");
        if cut_off {
            undone += 1;
        } else {
            kept += 1;
        }
        mark(&data, "current");
    }
    println!("undone {undone}, kept {kept}");
    assert!(undone > 0);
    assert!(restore(&host, &archive).await.unwrap());
    assert_eq!(marks(&data), ["archived"]);
}

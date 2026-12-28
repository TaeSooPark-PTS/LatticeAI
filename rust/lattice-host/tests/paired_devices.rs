mod common;
#[path = "common/product_controls.rs"]
mod product_controls;

use std::collections::BTreeSet;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use common::{client, FixedProvider, TestGateway};
use lattice_base::inference::embedding_contract::EmbeddingIndexContract;
use lattice_egress::proxy::PairedSocket;
use lattice_egress::text_models::{FnEmbedder, ModelFuture, TextModels};
use lattice_graph_store::graph_write::GraphWriter;
use lattice_host::gateway::devices::{Devices, Parts, MOUNTED};
use lattice_host::gateway::onedoor::BLOB_DIR;
use lattice_host::gateway::posture::Posture;
use lattice_host::gateway::GatewayState;
use lattice_store_api::graph::{
    ChunkParentPiece, ChunkPiece, IngestContentRequest, IngestFileRequest,
};
use lattice_sync::identity::DeviceKey;
use lattice_sync::link::{Door, Message};
use lattice_sync::parse_id;
use product_controls::{product, request};
use serde_json::{json, Map, Value};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

const ADMIN: &str = "admin@lattice.test";
const MEMBER: &str = "member@lattice.test";
const CONTRACT: &str = include_str!("../../fixtures/openapi/devices.json");
const PATIENCE: Duration = Duration::from_secs(90);

/// A whole application with its own data folder and ports.
struct Host {
    gateway: TestGateway,
    graph: GraphWriter,
    tokens: Vec<String>,
    router: axum::Router,
    folder: tempfile::TempDir,
}

impl Host {
    async fn start() -> Self {
        Self::start_with(None).await
    }

    async fn start_with(models: Option<TextModels>) -> Self {
        let folder = tempfile::tempdir().unwrap();
        let (mut state, tokens) = product(folder.path(), &[ADMIN, MEMBER]);
        let mut users = state.auth.users().load();
        let mut admin = users.get(ADMIN).unwrap().clone();
        admin.insert("role".into(), json!("admin"));
        users.insert(ADMIN, admin);
        state.auth.users().save(&users).unwrap();
        if let Some(models) = models {
            state.text_models = models.clone();
            state.devices = Arc::new(Devices::new(Parts {
                data_dir: state.data_dir.clone(),
                blobs: state.data_dir.join(BLOB_DIR),
                graph: state.graph.clone(),
                governance: state.governance.clone(),
                models,
                designer: state.workflow_designer.clone(),
            }));
        }
        let graph = state.graph.clone();
        let router = lattice_host::gateway::product::product_router(&state);
        let gateway =
            GatewayState::new(Arc::new(FixedProvider::new("http://127.0.0.1:1".into(), 1)))
                .unwrap()
                .with_db_path(folder.path().join("knowledge_graph.sqlite"))
                .with_agent_root(folder.path().join("agent"))
                .with_agent_runs_dir(folder.path().join("runs"))
                .with_pinned_posture(Posture::Open)
                .with_product(Arc::new(state));
        Self {
            gateway: TestGateway::start_with_state(gateway).await,
            graph,
            tokens,
            router,
            folder,
        }
    }

    async fn raw(&self, who: usize, method: &str, path: &str, body: Vec<u8>) -> (u16, Vec<u8>) {
        let method = reqwest::Method::from_bytes(method.as_bytes()).unwrap();
        let answer = client()
            .request(method, self.gateway.url(path))
            .header("authorization", format!("Bearer {}", self.tokens[who]))
            .header("content-type", "application/json")
            .body(body)
            .send()
            .await
            .unwrap();
        let status = answer.status().as_u16();
        (status, answer.bytes().await.unwrap().to_vec())
    }

    async fn call(&self, method: &str, path: &str, body: Value) -> (u16, Value) {
        let path = format!("/api/devices{path}");
        let (status, bytes) = self.raw(0, method, &path, body.to_string().into()).await;
        (
            status,
            serde_json::from_slice(&bytes).unwrap_or(Value::Null),
        )
    }

    async fn ok(&self, method: &str, path: &str, body: Value) -> Value {
        let (status, answer) = self.call(method, path, body).await;
        assert_eq!(status, 200, "{method} {path}: {answer}");
        answer
    }

    async fn see(&self) -> Value {
        self.ok("GET", "", json!({})).await
    }

    async fn until(&self, what: &str, is: impl Fn(&Value) -> bool) -> Value {
        let started = Instant::now();
        loop {
            let seen = self.see().await;
            if is(&seen) {
                return seen;
            }
            assert!(started.elapsed() < PATIENCE, "{what}: {seen:#}");
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }

    async fn turn_on(&self, name: &str) {
        let on = json!({"enabled": true, "name": name, "address": "127.0.0.1"});
        self.ok("PUT", "/settings", on).await;
        self.until("listening", |seen| seen["reach"]["state"] == "on")
            .await;
    }

    async fn turn_off(&self) {
        self.ok("PUT", "/settings", json!({"enabled": false})).await;
        self.until("quiet", |seen| seen["reach"]["state"] == "off")
            .await;
    }

    fn write(&self, title: &str, text: &str, visibility: &str) -> String {
        let mut metadata = Map::new();
        metadata.insert("visibility".into(), json!(visibility));
        let request = IngestContentRequest {
            source_type: "note".into(),
            title: title.into(),
            text: text.into(),
            owner: Some(ADMIN.into()),
            chunks: vec![ChunkPiece {
                text: text.into(),
                fields: Map::new(),
                embedding: None,
            }],
            parents: vec![ChunkParentPiece {
                text: text.into(),
                fields: Map::new(),
            }],
            metadata,
            ..Default::default()
        };
        self.graph.ingest_content(&request).unwrap().node_id
    }

    fn rename(&self, node: &str, title: &str) {
        self.graph
            .write_txn(|txn| {
                let label = "UPDATE nodes_v2 SET label = ?2 WHERE id = ?1";
                for rename in ["UPDATE nodes SET title = ?2 WHERE id = ?1", label] {
                    txn.execute(rename, [node, title])?;
                }
                txn.execute(
                    "UPDATE nodes SET updated_at = strftime('%Y-%m-%dT%H:%M:%f', 'now', 'localtime') \
                     WHERE id = ?1",
                    [node],
                )?;
                Ok(())
            })
            .unwrap();
    }

    fn titles(&self) -> BTreeSet<String> {
        self.graph
            .store()
            .with_read_conn(|conn| {
                let mut rows =
                    conn.prepare("SELECT title FROM nodes WHERE type IN ('Document', 'File')")?;
                let rows = rows.query_map([], |row| row.get(0))?;
                Ok(rows.collect::<Result<_, _>>()?)
            })
            .unwrap()
    }

    async fn has(&self, titles: &[&str]) {
        let wanted: BTreeSet<String> = titles.iter().map(|title| (*title).to_owned()).collect();
        let started = Instant::now();
        while self.titles() != wanted {
            assert!(
                started.elapsed() < PATIENCE,
                "{wanted:?} is not {:?}: {:#}",
                self.titles(),
                self.see().await
            );
            self.call("POST", "/sync", json!({})).await;
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
    }
}

fn share_of(seen: &Value) -> String {
    seen["shares"][0]["id"].as_str().unwrap().to_owned()
}

async fn pair(one: &Host, two: &Host) {
    let shown = one.ok("POST", "/pairing", json!({})).await;
    let code = shown["code"].clone();
    let compare = two
        .ok("POST", "/pairing/join", json!({ "code": code }))
        .await;
    assert_eq!(compare["stage"], "compare");
    let seen = one
        .until("digits", |seen| seen["pairing"]["stage"] == "compare")
        .await;
    assert_eq!(seen["pairing"]["digits"], compare["digits"]);
    let digits = json!({"digits": compare["digits"]});
    two.ok("POST", "/pairing/confirm", digits.clone()).await;
    let early = two.see().await;
    assert_eq!(
        early["devices"],
        json!([]),
        "one person alone pairs nothing"
    );
    one.ok("POST", "/pairing/confirm", digits).await;
    for host in [one, two] {
        host.until("paired", |seen| seen["devices"][0]["id"].is_string())
            .await;
    }
}

/// Pairs two hosts and lets them share their personal workspace.
async fn shared(policy: Value) -> (Host, Host) {
    share_between(Host::start().await, Host::start().await, policy).await
}

async fn share_between(one: Host, two: Host, policy: Value) -> (Host, Host) {
    one.turn_on("One").await;
    two.turn_on("Two").await;
    pair(&one, &two).await;
    let device = two.see().await["device"]["id"].clone();
    let share = json!({"device": device, "name": "Home", "policy": policy});
    one.ok("POST", "/shares", share).await;
    let seen = two
        .until("offer", |seen| seen["offers"][0]["id"].is_string())
        .await;
    assert_eq!(seen["offers"][0]["from"], "One");
    assert_eq!(two.titles(), BTreeSet::new());
    let offer = seen["offers"][0]["id"].as_str().unwrap();
    two.ok("POST", &format!("/shares/{offer}/accept"), json!({}))
        .await;
    (one, two)
}

#[test]
fn the_contract_names_every_route() {
    let contract: Value = serde_json::from_str(CONTRACT).unwrap();
    let written: BTreeSet<(String, String)> = contract["paths"]
        .as_object()
        .unwrap()
        .iter()
        .flat_map(|(path, methods)| {
            let path = path.replace('{', ":").replace('}', "");
            let methods = methods.as_object().unwrap().keys();
            methods.map(move |method| (method.to_uppercase(), path.clone()))
        })
        .collect();
    let mounted: BTreeSet<_> = MOUNTED
        .iter()
        .map(|(method, path)| ((*method).to_owned(), (*path).to_owned()))
        .collect();
    assert_eq!(written, mounted);
}

fn device_files(folder: &Path) -> Vec<String> {
    let entries = std::fs::read_dir(folder).unwrap().flatten();
    entries
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .filter(|name| name.starts_with("device_sync"))
        .collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn nothing_listens_before_an_administrator_turns_it_on() {
    let host = Host::start().await;
    let seen = host.see().await;
    assert_eq!(seen["settings"]["enabled"], false);
    assert_eq!(seen["reach"]["state"], "off");
    assert_eq!(seen["device"], Value::Null);
    for (method, path) in [("POST", "/sync"), ("POST", "/pairing")] {
        assert_eq!(host.call(method, path, json!({})).await.0, 409, "{path}");
    }
    assert_eq!(device_files(host.folder.path()), Vec::<String>::new());
    for (method, path) in MOUNTED {
        let zeros = "0".repeat(64);
        let path = path
            .replace(":device_id", &zeros)
            .replace(":share_id", &zeros)
            .replace(":document_id", &zeros);
        let method = axum::http::Method::from_bytes(method.as_bytes()).unwrap();
        let member = &host.tokens[1];
        let (status, _, _) =
            request(&host.router, method.clone(), &path, member, None, json!({})).await;
        assert_eq!(status, 403, "{method} {path}");
    }
    host.turn_on("One").await;
    let address = host.see().await["reach"]["address"].clone();
    let address: std::net::SocketAddr = address.as_str().unwrap().parse().unwrap();
    assert!(std::net::UdpSocket::bind(address).is_err());
    host.turn_off().await;
    assert!(std::net::UdpSocket::bind(address).is_ok());
    host.gateway.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn two_hosts_sync_keep_both_versions_and_agree_again_after_a_cut() {
    let (one, two) = shared(json!({})).await;
    let guide = one.write("Guide", "how to make tea", "workspace");
    one.write("Diary", "only for me", "private");
    two.write("List", "milk and bread", "workspace");
    two.has(&["Guide", "List"]).await;
    one.has(&["Diary", "Guide", "List"]).await;

    two.turn_off().await;
    one.rename(&guide, "Guide of one");
    two.rename(&guide, "Guide of two");
    one.write("While away", "written here", "workspace");
    two.write("On the way", "written there", "workspace");
    one.call("POST", "/sync", json!({})).await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert!(!two.titles().contains("While away"));
    two.turn_on("Two").await;

    let conflict = |seen: &Value| seen["shares"][0]["conflicts"] == 1;
    for host in [&one, &two] {
        host.call("POST", "/sync", json!({})).await;
    }
    let seen = one.until("a conflict here", conflict).await;
    two.until("a conflict there", conflict).await;
    let share = share_of(&seen);
    let listed = one
        .ok("GET", &format!("/shares/{share}/conflicts"), json!({}))
        .await;
    let conflict = &listed["conflicts"][0];
    let branches = conflict["branches"].as_array().unwrap();
    let titles: BTreeSet<&str> = branches
        .iter()
        .filter_map(|branch| branch["title"].as_str())
        .collect();
    assert_eq!(titles, BTreeSet::from(["Guide of one", "Guide of two"]));
    // WHY: the ledger knows a conflict a moment before the pass that puts it into the queue.
    let first = waiting_review(&one).await;

    let kept = branches
        .iter()
        .find(|branch| branch["title"] == "Guide of one")
        .unwrap();
    let document = conflict["document"].as_str().unwrap();
    one.ok(
        "POST",
        &format!("/shares/{share}/conflicts/{document}"),
        json!({"branch": kept["branch"]}),
    )
    .await;
    let same = ["Guide of one", "List", "On the way", "While away"];
    two.has(&same).await;
    one.has(&[&same[..], &["Diary"]].concat()).await;
    for host in [&one, &two] {
        host.until("no conflict", |seen| seen["shares"][0]["conflicts"] == 0)
            .await;
    }

    two.turn_off().await;
    one.rename(&guide, "Second of one");
    two.rename(&guide, "Second of two");
    two.turn_on("Two").await;
    one.call("POST", "/sync", json!({})).await;
    one.until("a second conflict", |seen| {
        seen["shares"][0]["conflicts"] == 1
    })
    .await;
    let item = waiting_review(&one).await;
    assert_ne!(item, first, "the first conflict is over and left the queue");
    let approve = format!("/automation/reviews/{item}/approve");
    assert_eq!(one.raw(0, "POST", &approve, b"{}".to_vec()).await.0, 200);
    for host in [&one, &two] {
        host.call("POST", "/sync", json!({})).await;
        host.until("approved", |seen| seen["shares"][0]["conflicts"] == 0)
            .await;
    }
    let second = |host: &Host| {
        let titles = host.titles();
        titles.into_iter().find(|title| title.starts_with("Second"))
    };
    let started = Instant::now();
    while second(&one) != second(&two) {
        assert!(started.elapsed() < PATIENCE);
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    assert!(second(&one).is_some());
    one.gateway.stop().await;
    two.gateway.stop().await;
}

/// The conflict that waits in the review queue.
async fn waiting_review(host: &Host) -> String {
    let started = Instant::now();
    loop {
        let (_, queue) = host.raw(0, "GET", "/automation/reviews", Vec::new()).await;
        let queue: Value = serde_json::from_slice(&queue).unwrap();
        let items = queue["items"].as_array().unwrap();
        let waits =
            |item: &&Value| item["kind"] == "device_conflict" && item["status"] == "pending";
        if let Some(item) = items.iter().find(waits) {
            return item["id"].as_str().unwrap().to_owned();
        }
        assert!(started.elapsed() < PATIENCE, "{queue:#}");
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_stranger_and_a_revoked_device_get_nothing() {
    let (one, two) = shared(json!({})).await;
    one.write("Guide", "how to make tea", "workspace");
    two.has(&["Guide"]).await;
    let seen = one.see().await;
    let address: std::net::SocketAddr = seen["reach"]["address"].as_str().unwrap().parse().unwrap();
    let id = parse_id(seen["device"]["id"].as_str().unwrap()).unwrap();
    let share = share_of(&seen);

    let knocks = async |key: DeviceKey| {
        let socket = PairedSocket::open("127.0.0.1:0".parse().unwrap()).unwrap();
        let door = Door::open(socket, key, Arc::new(|_| true)).unwrap();
        let hello = Message::new("pull", json!({"space": share, "after": 0}));
        match door.dial(address, id).await {
            Ok(link) => link.call(&hello).await.map(|answer| answer.kind),
            Err(error) => Err(error),
        }
    };
    assert!(knocks(DeviceKey::from_secret(&[9; 32])).await.is_err());
    one.ok("POST", "/pairing", json!({})).await;
    assert!(knocks(DeviceKey::from_secret(&[9; 32])).await.is_err());
    one.ok("DELETE", "/pairing", json!({})).await;

    let key = std::fs::read_to_string(two.folder.path().join("device_sync.key")).unwrap();
    let key = || DeviceKey::from_secret(&parse_id(key.trim()).unwrap());
    assert_eq!(two.see().await["device"]["id"], seen["devices"][0]["id"]);
    let device = seen["devices"][0]["id"].as_str().unwrap();
    one.ok("DELETE", &format!("/peers/{device}"), json!({}))
        .await;
    one.write("After", "new knowledge", "workspace");
    two.call("POST", "/sync", json!({})).await;
    two.until("a refusal", |seen| {
        seen["devices"][0]["last"]["ok"] == false
    })
    .await;
    assert!(knocks(key()).await.is_err());
    let code = one.ok("POST", "/pairing", json!({})).await["code"].clone();
    let (status, _) = two
        .call("POST", "/pairing/join", json!({ "code": code }))
        .await;
    assert_ne!(status, 200, "a revoked device does not come back");
    assert!(knocks(key()).await.is_err());
    assert_eq!(two.titles(), BTreeSet::from(["Guide".to_owned()]));
    one.gateway.stop().await;
    two.gateway.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn an_exchange_file_carries_changes_without_a_network() {
    let (one, two) = shared(json!({})).await;
    one.write("Guide", "how to make tea", "workspace");
    two.has(&["Guide"]).await;
    one.turn_off().await;
    two.turn_off().await;
    one.write("Trip", "by train", "workspace");
    one.write("Diary", "a secret that stays", "private");
    let share = share_of(&one.see().await);
    let path = format!("/api/devices/shares/{share}/pack");
    let (status, pack) = one.raw(0, "GET", &path, Vec::new()).await;
    assert_eq!(status, 200);
    let text = String::from_utf8_lossy(&pack);
    assert!(!text.contains("Trip") && !text.contains("train"));
    for at in [0, pack.len() / 3, pack.len() / 2, pack.len() - 1] {
        let mut changed = pack.clone();
        changed[at] ^= 1;
        let (status, _) = two.raw(0, "POST", "/api/devices/pack", changed).await;
        assert_ne!(status, 200, "byte {at}");
    }
    assert_eq!(two.titles(), BTreeSet::from(["Guide".to_owned()]));
    let (status, _) = two.raw(0, "POST", "/api/devices/pack", pack.clone()).await;
    assert_eq!(status, 200);
    let both = BTreeSet::from(["Guide".to_owned(), "Trip".to_owned()]);
    assert_eq!(two.titles(), both);
    let (status, _) = two.raw(0, "POST", "/api/devices/pack", pack).await;
    assert_eq!(status, 409, "the same file counts once");
    one.gateway.stop().await;
    two.gateway.stop().await;
}

/// Everything that a host keeps, with its write-ahead logs.
fn holds(folder: &Path, text: &str) -> bool {
    let mut open = vec![folder.to_path_buf()];
    while let Some(folder) = open.pop() {
        for entry in std::fs::read_dir(folder).unwrap().flatten() {
            let path = entry.path();
            if path.is_dir() {
                open.push(path);
            } else if std::fs::read(&path)
                .unwrap_or_default()
                .windows(text.len())
                .any(|part| part == text.as_bytes())
            {
                return true;
            }
        }
    }
    false
}

fn attach(host: &Host, name: &str, content: &[u8], text: &str) -> String {
    let path = host.folder.path().join(name);
    std::fs::write(&path, content).unwrap();
    let mut extracted = Map::new();
    extracted.insert("content".into(), json!(text));
    let request = IngestFileRequest {
        path: path.clone(),
        original_filename: Some(name.into()),
        owner: Some(ADMIN.into()),
        extracted,
        ..Default::default()
    };
    let node = host.graph.ingest_file(&request).unwrap().node_id;
    std::fs::remove_file(path).unwrap();
    node
}

#[tokio::test(flavor = "multi_thread")]
async fn only_chosen_collections_and_recent_knowledge_leave_and_files_come_on_demand() {
    let one = Host::start().await;
    let collection = json!({"name": "Tea", "query": "tea"});
    let (status, made) = one
        .raw(0, "POST", "/api/collections", collection.to_string().into())
        .await;
    assert!(status < 300, "{}", String::from_utf8_lossy(&made));
    let made: Value = serde_json::from_slice(&made).unwrap();
    let id = made["id"]
        .as_str()
        .or_else(|| made["collection"]["id"].as_str())
        .unwrap()
        .to_owned();
    one.write("Tea guide", "tea needs hot water", "workspace");
    one.write("Salary", "zanzibar-4711", "workspace");
    let old = one.write("Old tea", "tea of last year", "workspace");
    one.graph
        .write_txn(|txn| {
            txn.execute(
                "UPDATE nodes SET updated_at = '2020-01-01T00:00:00' WHERE id = ?1 \
                 OR json_extract(metadata_json, '$.source_node') = ?1",
                [&old],
            )?;
            Ok(())
        })
        .unwrap();
    for at in 0..12 {
        let text = format!("tea number {at} is a good tea");
        one.write(&format!("Tea {at}"), &text, "workspace");
    }
    let file = attach(
        &one,
        "tea.bin",
        &[7; 3 * 1024 * 1024],
        "tea, tea and more tea",
    );
    let run = format!("/api/collections/{id}/run");
    let (_, found) = one.raw(0, "POST", &run, b"{}".to_vec()).await;
    let found: Value = serde_json::from_slice(&found).unwrap();
    let chosen: BTreeSet<String> = found["matches"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|item| item["type"] != "Source")
        .filter_map(|item| item["title"].as_str()?.split(" chunk ").next())
        .filter(|title| title.contains("ea") && *title != "Old tea")
        .map(str::to_owned)
        .collect();
    assert!(chosen.contains("tea.bin"), "{chosen:?}");
    let policy = json!({"collections": [id], "days": 30});
    let (one, two) = share_between(one, Host::start().await, policy).await;
    let names: Vec<&str> = chosen.iter().map(String::as_str).collect();
    two.has(&names).await;
    one.call("POST", "/sync", json!({})).await;
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert_eq!(two.titles(), chosen);
    assert!(holds(one.folder.path(), "zanzibar-4711"));
    assert!(!holds(two.folder.path(), "zanzibar-4711"));

    let share = share_of(&two.see().await);
    let files = format!("/shares/{share}/files");
    let absent = two.ok("GET", &files, json!({})).await;
    assert_eq!(absent["files"][0]["node"], file.as_str());
    two.ok("PUT", "/settings", json!({"files_mb": 2})).await;
    let wanted = json!({ "node": file });
    assert_ne!(two.call("POST", &files, wanted.clone()).await.0, 200);
    assert_eq!(two.see().await["files_used"], 0);
    two.ok("PUT", "/settings", json!({"files_mb": 4})).await;
    let fetched = two.ok("POST", &files, wanted.clone()).await;
    assert_eq!(fetched["size"], 3 * 1024 * 1024);
    let absent = two.ok("GET", &files, json!({})).await;
    assert_eq!(absent["files"], json!([]));
    let forbidden = json!({ "node": old });
    assert_ne!(two.call("POST", &files, forbidden).await.0, 200);
    one.gateway.stop().await;
    two.gateway.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_workflow_goes_on_at_the_other_device_and_no_step_runs_twice() {
    let (one, two) = shared(json!({})).await;
    let share = share_of(
        &two.until("share", |seen| seen["shares"][0].is_object())
            .await,
    );
    let definition = json!({"name": "Gated", "nodes": [
        {"id": "trigger", "type": "trigger", "config": {"trigger": "manual"}, "next": "first"},
        {"id": "first", "type": "output", "config": {"value": "made here"}, "next": "gate"},
        {"id": "gate", "type": "output", "config": {"requires_approval": true, "value": "made there"}},
    ]});
    let send = async |host: &Host, method: &str, path: &str, body: Value| {
        let (status, bytes) = host.raw(0, method, path, body.to_string().into()).await;
        let answer: Value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
        (status, answer)
    };
    let (status, made) = send(&one, "POST", "/workflows/api/definitions", definition).await;
    assert_eq!(status, 200, "{made}");
    let workflow = made["workflow"]["id"].as_str().unwrap();
    let path = format!("/workflows/api/definitions/{workflow}/run");
    let (status, run) = send(&one, "POST", &path, json!({"inputs": {}})).await;
    assert_eq!(status, 200, "{run}");
    let id = run["run"]["id"].as_str().unwrap().to_owned();
    let seen = one
        .until("a waiting run", |seen| seen["runs"][0]["id"] == id.as_str())
        .await;
    let device = seen["devices"][0]["id"].clone();
    let order = json!({"run": id, "device": device});
    let path = format!("/shares/{share}/runs");
    one.ok("POST", &path, order.clone()).await;
    assert_eq!(one.call("POST", &path, order).await.0, 409);
    two.until("the run", |seen| seen["runs"][0]["id"] == id.as_str())
        .await;
    one.until("nothing on its way", |seen| {
        seen["leaving"] == json!([]) && seen["runs"] == json!([])
    })
    .await;
    let approve = format!("/workflows/api/runs/{id}/steps/gate/approve");
    assert_ne!(send(&one, "POST", &approve, json!({})).await.0, 200);
    let (status, asked) = send(&two, "POST", &approve, json!({})).await;
    assert_eq!(status, 200, "{asked}");
    let token = json!({"approval_token": asked["approval_token"]});
    assert_eq!(send(&two, "POST", &approve, token).await.0, 200);
    let inspect = format!("/workflows/api/runs/{id}/inspect");
    let (_, view) = send(&two, "GET", &inspect, json!({})).await;
    let attempts: Vec<u64> = view["steps"]
        .as_array()
        .unwrap()
        .iter()
        .map(|step| step["attempts"].as_u64().unwrap())
        .collect();
    assert_eq!(attempts, [1, 1, 1], "{view}");
    one.gateway.stop().await;
    two.gateway.stop().await;
}

/// Models that take `each` for one text and count the texts they were given.
fn models(each: Duration) -> (TextModels, Arc<Mutex<Vec<String>>>) {
    let given = Arc::new(Mutex::new(Vec::new()));
    let seen = Arc::clone(&given);
    let run = Arc::new(move |texts: Vec<String>, _| -> ModelFuture<'static, _> {
        seen.lock().unwrap().extend(texts.iter().cloned());
        Box::pin(async move {
            tokio::time::sleep(each * u32::try_from(texts.len()).unwrap()).await;
            Ok(texts
                .iter()
                .map(|text| vec![text.len() as f64, 1.0])
                .collect())
        })
    });
    let embedder = FnEmbedder::new("test", "test-model", 2, run);
    (TextModels::fixed(Some(Arc::new(embedder)), None), given)
}

#[tokio::test(flavor = "multi_thread")]
async fn a_faster_device_embeds_shared_knowledge_and_never_what_stays() {
    let (slow, _) = models(Duration::from_millis(15));
    let (fast, given) = models(Duration::ZERO);
    let hosts = (
        Host::start_with(Some(slow)).await,
        Host::start_with(Some(fast)).await,
    );
    let (one, two) = share_between(hosts.0, hosts.1, json!({})).await;
    one.graph
        .write_txn(|txn| {
            let contract = EmbeddingIndexContract::from_semantic("test", "test-model", 2);
            txn.execute(
                "INSERT INTO graph_meta(key, value) VALUES ('embedding_index_contract', ?1) \
                 ON CONFLICT(key) DO UPDATE SET value = excluded.value",
                [serde_json::to_string(&contract).unwrap()],
            )?;
            Ok(())
        })
        .unwrap();
    let index = async |host: &Host| {
        let body = json!({"limit": 64}).to_string().into();
        host.raw(0, "POST", "/api/index/drain", body).await
    };
    one.write("Guide", "shared-text-1", "workspace");
    let (status, answer) = index(&one).await;
    assert_eq!(status, 200, "{}", String::from_utf8_lossy(&answer));
    assert!(given.lock().unwrap().is_empty(), "off until both agree");

    two.ok("PUT", "/settings", json!({"work_for_others": true}))
        .await;
    one.ok("PUT", "/settings", json!({"ask_others": true}))
        .await;
    one.until("a measurement", |seen| {
        let there = seen["work"]["there_micros"].as_object().unwrap();
        there.values().any(Value::is_number)
    })
    .await;
    one.write("Plan", "shared-text-2", "workspace");
    index(&one).await;
    let seen = one.see().await;
    assert_eq!(seen["work"]["done_elsewhere"], 1, "{seen:#}");
    let holds_text = |text: &str| {
        let given = given.lock().unwrap();
        given.iter().any(|given| given.contains(text))
    };
    assert!(holds_text("shared-text-2"));
    one.write("Diary", "secret-text-3", "private");
    index(&one).await;
    assert_eq!(one.see().await["work"]["done_elsewhere"], 1);
    assert!(!holds_text("secret-text-3"));
    one.gateway.stop().await;
    two.gateway.stop().await;
}

/// An address of this machine that counts as another one. No packet is sent to find it.
fn far_address() -> std::net::IpAddr {
    if cfg!(windows) {
        // WHY: only Unix takes the unspecified address for this machine.
        let socket = std::net::UdpSocket::bind("0.0.0.0:0").expect("socket");
        socket.connect("192.0.2.1:9").expect("a network");
        return socket.local_addr().expect("address").ip();
    }
    std::net::Ipv4Addr::UNSPECIFIED.into()
}

/// A relay for one pair of devices that keeps a copy of all it carries.
async fn relay() -> (u16, Arc<Mutex<Vec<u8>>>) {
    let listener = tokio::net::TcpListener::bind("0.0.0.0:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let kept = Arc::clone(&seen);
    tokio::spawn(async move {
        let mut waiting: Option<([u8; 192], TcpStream)> = None;
        while let Ok((mut stream, _)) = listener.accept().await {
            let mut hello = [0; 192];
            if stream.read_exact(&mut hello).await.is_err() {
                continue;
            }
            kept.lock().unwrap().extend(hello);
            let Some((_, other)) = waiting
                .take()
                .filter(|(first, _)| first[32..64] == hello[64..96])
            else {
                waiting = Some((hello, stream));
                continue;
            };
            let ((mut a, mut b), (mut c, mut d)) = (stream.into_split(), other.into_split());
            let copies = [Arc::clone(&kept), Arc::clone(&kept)];
            let [one, two] = copies;
            tokio::spawn(async move { carry(&mut a, &mut d, one).await });
            tokio::spawn(async move { carry(&mut c, &mut b, two).await });
        }
    });
    (port, seen)
}

async fn carry(
    from: &mut (impl AsyncReadExt + Unpin),
    to: &mut (impl AsyncWriteExt + Unpin),
    kept: Arc<Mutex<Vec<u8>>>,
) {
    let mut part = vec![0; 16_384];
    while from.read_exact(&mut part).await.is_ok() {
        kept.lock().unwrap().extend(&part);
        if to.write_all(&part).await.is_err() {
            break;
        }
    }
    let _ = to.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn devices_that_cannot_reach_each_other_meet_at_a_relay_that_learns_nothing() {
    let (one, two) = shared(json!({})).await;
    let (port, seen) = relay().await;
    let ids = [one.see().await, two.see().await].map(|seen| {
        let id = seen["device"]["id"].as_str().unwrap();
        id.to_owned()
    });
    let url = json!({"url": format!("https://{}:{port}", far_address())});
    let path = format!("/peers/{}/relay", ids[1]);
    let made = one.ok("PUT", &path, url).await;
    assert_eq!(made["config"]["peers"].as_array().unwrap().len(), 2);
    let path = format!("/peers/{}/relay", ids[0]);
    let invite = json!({"invite": made["invite"]});
    two.ok("PUT", &path, invite).await;
    assert!(!one.see().await.to_string().contains("token"));

    for host in [&one, &two] {
        host.turn_off().await;
    }
    for host in [&one, &two] {
        let free = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
        let port = free.local_addr().unwrap().port();
        drop(free);
        host.ok("PUT", "/settings", json!({"port": port})).await;
    }
    one.write("Relayed guide", "plain-words-of-one", "workspace");
    two.write("Relayed list", "plain-words-of-two", "workspace");
    one.turn_on("One").await;
    two.turn_on("Two").await;
    for host in [&one, &two] {
        host.has(&["Relayed guide", "Relayed list"]).await;
    }
    let relayed = one
        .until("a relayed round", |seen| {
            seen["devices"][0]["last"]["relayed"] == true
        })
        .await;
    assert_eq!(relayed["devices"][0]["last"]["ok"], true);
    let seen = seen.lock().unwrap().clone();
    assert!(seen.len() > 16_384);
    for plain in ["plain-words", "Relayed", "Home", "Document", "node:"] {
        let found = seen
            .windows(plain.len())
            .any(|part| part == plain.as_bytes());
        assert!(!found, "{plain}");
    }
    one.gateway.stop().await;
    two.gateway.stop().await;
}

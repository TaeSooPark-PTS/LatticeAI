mod common;
#[path = "common/product_controls.rs"]
mod product_controls;

use std::collections::BTreeSet;
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use common::{client, FixedProvider, TestGateway};
use lattice_egress::proxy::PairedSocket;
use lattice_graph_store::graph_write::GraphWriter;
use lattice_host::gateway::devices::MOUNTED;
use lattice_host::gateway::posture::Posture;
use lattice_host::gateway::GatewayState;
use lattice_store_api::graph::{ChunkParentPiece, ChunkPiece, IngestContentRequest};
use lattice_sync::identity::DeviceKey;
use lattice_sync::link::{Door, Message};
use lattice_sync::parse_id;
use product_controls::{product, request};
use serde_json::{json, Map, Value};

const ADMIN: &str = "admin@lattice.test";
const MEMBER: &str = "member@lattice.test";
const CONTRACT: &str = include_str!("../../fixtures/openapi/devices.json");
const PATIENCE: Duration = Duration::from_secs(40);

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
        let folder = tempfile::tempdir().unwrap();
        let (state, tokens) = product(folder.path(), &[ADMIN, MEMBER]);
        let mut users = state.auth.users().load();
        let mut admin = users.get(ADMIN).unwrap().clone();
        admin.insert("role".into(), json!("admin"));
        users.insert(ADMIN, admin);
        state.auth.users().save(&users);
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
                txn.execute(
                    "UPDATE nodes SET title = ?2, updated_at = ?2 || '' WHERE id = ?1",
                    [node, title],
                )?;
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
    let (one, two) = (Host::start().await, Host::start().await);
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
    let (status, queue) = one.raw(0, "GET", "/automation/reviews", Vec::new()).await;
    assert_eq!(status, 200);
    assert!(String::from_utf8_lossy(&queue).contains("device_conflict"));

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
    one.gateway.stop().await;
    two.gateway.stop().await;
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

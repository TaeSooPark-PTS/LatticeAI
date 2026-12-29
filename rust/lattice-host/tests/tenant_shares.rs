//! The tenants of an organization take turns at the models, seen through the whole gateway.

#[path = "common/mod.rs"]
mod common;
#[path = "common/product_controls.rs"]
mod product_controls;
#[path = "common/turns.rs"]
mod turns;

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::http::Method;
use axum::routing::post;
use axum::{Json, Router};
use lattice_auth::org::{OrgKey, OrgPolicy, SignedPolicy};
use lattice_backends::runtime::providers::Endpoint;
use lattice_backends::runtime::registry::LoadedModel;
use lattice_base::resource::tenants;
use lattice_base::runtime::org_limits;
use lattice_base::store::Store;
use lattice_graph_store::graph_write::GraphWriter;
use lattice_host::gateway::posture::Posture;
use lattice_host::gateway::{build_router, GatewayState};
use lattice_plugin_api::signature::Ed25519Signer;
use lattice_store_api::graph::{ChunkPiece, IngestContentRequest};
use product_controls::{product_with_worker, request};
use serde_json::{json, Map, Value};
use tokio::sync::Semaphore;

const ADMIN: &str = "admin@corp.example";
const RED: &str = "red@corp.example";
/// One person may only ask so many questions a minute, so a flood takes a team.
const RED_TEAM: [&str; 3] = [RED, "red.two@corp.example", "red.three@corp.example"];
const BLUE: &str = "blue@corp.example";
const GREEN: &str = "green@corp.example";

/// The shares belong to the whole process, so these tests take turns.
static TURN: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// Who the model wrote for, in the order it started.
#[derive(Default)]
struct Model {
    started: Vec<String>,
    running: BTreeMap<String, usize>,
    most: BTreeMap<String, usize>,
    most_together: usize,
}

impl Model {
    fn start(&mut self, person: &str) {
        self.started.push(person.to_owned());
        let running = self.running.entry(person.to_owned()).or_default();
        *running += 1;
        let most = self.most.entry(person.to_owned()).or_default();
        *most = (*most).max(*running);
        let together = self.running.values().sum();
        self.most_together = self.most_together.max(together);
    }

    fn end(&mut self, person: &str) {
        *self.running.get_mut(person).expect("running") -= 1;
    }
}

/// The person a question names, because a model server is never told who asks.
fn asker_in(body: &Value) -> String {
    let turns = body["messages"].as_array().expect("messages");
    let question = turns.last().expect("question")["content"].to_string();
    let people = [RED, RED_TEAM[1], RED_TEAM[2], BLUE, GREEN];
    let named = people.into_iter().find(|person| question.contains(person));
    named.unwrap_or("somebody").to_owned()
}

async fn model(pace: Arc<Semaphore>) -> (String, Arc<Mutex<Model>>) {
    let seen = Arc::new(Mutex::new(Model::default()));
    let model = Arc::clone(&seen);
    let router = Router::new().route(
        "/v1/chat/completions",
        post(move |Json(body): Json<Value>| {
            let (model, pace) = (Arc::clone(&model), Arc::clone(&pace));
            async move {
                let person = asker_in(&body);
                model.lock().expect("model").start(&person);
                pace.acquire().await.expect("open").forget();
                model.lock().expect("model").end(&person);
                let frame = json!({"choices": [{"delta": {"content": format!("for {person}")}}]});
                (
                    [("content-type", "text/event-stream")],
                    format!("data: {frame}\n\ndata: [DONE]\n\n"),
                )
            }
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("port");
    let origin = format!("http://{}", listener.local_addr().expect("address"));
    tokio::spawn(async move { axum::serve(listener, router).await });
    (origin, seen)
}

fn seed(folder: &Path, text: &str) {
    let store = Store::open(&folder.join("knowledge_graph.sqlite")).expect("store");
    let graph = GraphWriter::open(Arc::new(store), folder.join("blobs")).expect("graph");
    let note = IngestContentRequest {
        source_type: "note".into(),
        title: "알파 프로젝트 계획".into(),
        text: text.into(),
        chunks: vec![ChunkPiece {
            text: text.into(),
            fields: Map::new(),
            embedding: None,
        }],
        ..Default::default()
    };
    graph.ingest_content(&note).expect("note");
}

struct Company {
    router: Router,
    tokens: BTreeMap<&'static str, String>,
    auth: Arc<lattice_auth::AuthState>,
    seen: Arc<Mutex<Model>>,
    /// How many more answers the model may finish.
    pace: Arc<Semaphore>,
    _turn: tokio::sync::MutexGuard<'static, ()>,
}

impl Drop for Company {
    fn drop(&mut self) {
        tenants::enforce(BTreeMap::new());
    }
}

async fn company(folder: &Path, shares: Value) -> Company {
    let turn = TURN.lock().await;
    org_limits::enforce(org_limits::OrgLimits::default());
    let pace = Arc::new(Semaphore::new(0));
    let (origin, seen) = model(Arc::clone(&pace)).await;
    let people = [ADMIN, RED, RED_TEAM[1], RED_TEAM[2], BLUE, GREEN];
    let (product, tokens) = product_with_worker(folder, &people, &origin);
    product.native_runtime.models.registry().insert(
        "demo",
        LoadedModel::Remote {
            provider: "llamacpp".into(),
            model: "demo".into(),
            endpoint: Endpoint {
                provider: "llamacpp".into(),
                base_url: format!("{origin}/v1"),
                api_key: None,
                local_server: true,
            },
        },
    );
    let auth = Arc::clone(&product.auth);
    let mut users = auth.users().load();
    let reds = RED_TEAM.map(|person| (person, "red"));
    for (person, tenant) in reds.into_iter().chain([(BLUE, "blue")]) {
        let mut user = users.get(person).expect("user").clone();
        user.insert("tenant_id".into(), json!(tenant));
        users.insert(person, user);
    }
    let mut admin = users.get(ADMIN).expect("admin").clone();
    admin.insert("role".into(), json!("admin"));
    users.insert(ADMIN, admin);
    auth.users().save(&users).unwrap();
    let provider = common::FixedProvider::new(origin, 1);
    let state = GatewayState::new(Arc::new(provider))
        .expect("gateway")
        .with_db_path(folder.join("knowledge_graph.sqlite"))
        .with_agent_root(folder.join("agent"))
        .with_agent_runs_dir(folder.join("agent_runs"))
        .with_pinned_posture(Posture::Open)
        .with_product(Arc::new(product));
    let company = Company {
        router: Router::new().fallback_service(build_router(Arc::new(state))),
        tokens: people.into_iter().zip(tokens).collect(),
        auth,
        seen,
        pace,
        _turn: turn,
    };
    let signer = Ed25519Signer::from_seed(&[7; 32]);
    let policy: OrgPolicy = serde_json::from_value(json!({
        "format": 1, "organization_id": "corp", "sequence": 1, "issued_at": 1_790_000_000,
        "tenants": shares,
    }))
    .expect("policy");
    let signed = SignedPolicy::sign(&policy, &signer).expect("signed");
    let body = json!({
        "payload": signed.payload,
        "signature": signed.signature,
        "key": OrgKey::from(("corp", &signer as _)),
    });
    let (status, _) = company
        .send(ADMIN, Method::POST, "/admin/org-policy", body)
        .await;
    assert_eq!(status, 200);
    company
}

impl Company {
    async fn send(&self, who: &str, method: Method, path: &str, body: Value) -> (u16, Value) {
        let token = &self.tokens[who];
        let (status, _, body) = request(&self.router, method, path, token, None, body).await;
        (status.as_u16(), body)
    }

    async fn ask(&self, who: &str, number: usize) -> String {
        let body = json!({
            "message": format!("say hello number {number} to {who}"),
            "stream": false,
            "model": "demo",
            "conversation_id": format!("{who}-{number}"),
        });
        let (status, body) = self.send(who, Method::POST, "/chat", body).await;
        assert_eq!(status, 200, "{body}");
        body["response"].as_str().unwrap_or_default().to_owned()
    }

    fn started(&self) -> usize {
        self.seen.lock().expect("model").started.len()
    }

    /// Until so many answers are being written and so many people stand in line.
    async fn until(&self, running: u64, waiting: usize) {
        let settled = async {
            loop {
                let usage = tenants::generations().usage();
                let runs: u64 = usage.iter().map(|tenant| tenant.held.requests).sum();
                let waits: usize = usage.iter().map(|tenant| tenant.waiting).sum();
                if (runs, waits) == (running, waiting) {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(2)).await;
            }
        };
        let settled = tokio::time::timeout(Duration::from_secs(60), settled).await;
        settled.expect("the line settles");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_tenant_that_floods_the_models_keeps_nobody_waiting() {
    let _turn = turns::take().await;
    const FLOOD: usize = 30;
    let folder = tempfile::tempdir().expect("folder");
    let company = company(folder.path(), json!({"red": {}, "blue": {}})).await;
    let at_once = tenants::generations().capacity().requests;
    let flood = (0..FLOOD).map(|number| company.ask(RED_TEAM[number % 3], number));
    let flood = futures_util::future::join_all(flood);
    let others = async {
        let mut line = FLOOD - at_once as usize;
        company.until(at_once, line).await;
        for number in 0..5 {
            let before = company.started();
            let both =
                async { tokio::join!(company.ask(BLUE, number), company.ask(GREEN, number)) };
            let release = async {
                line += 2;
                company.until(at_once, line).await;
                for _ in 0..at_once + 3 {
                    company.pace.add_permits(1);
                    line -= 1;
                    company.until(at_once, line).await;
                }
            };
            let (answers, ()) = tokio::join!(both, release);
            assert_eq!(answers.0, format!("for {BLUE}"));
            assert_eq!(answers.1, format!("for {GREEN}"));
            let seen = company.seen.lock().expect("model");
            for person in [BLUE, GREEN] {
                let place = seen.started[before..].iter().position(|who| who == person);
                let place = place.expect("started");
                assert!(place < 3, "{place} answers of the flood came first");
            }
        }
        company.pace.add_permits(FLOOD);
    };
    let (answers, ()) = tokio::join!(flood, others);
    assert!(answers.iter().all(|answer| answer.starts_with("for red")));
    assert_eq!(company.started(), FLOOD + 10);
    let together = company.seen.lock().expect("model").most_together;
    assert_eq!(together as u64, at_once);
    company.until(0, 0).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_tenant_never_holds_more_than_the_policy_gives_it() {
    let _turn = turns::take().await;
    let folder = tempfile::tempdir().expect("folder");
    let shares = json!({"red": {"requests": 1}, "blue": {"requests": 2, "memory_mb": 1}});
    let company = company(folder.path(), shares).await;
    let flood = futures_util::future::join_all((0..12).map(|number| company.ask(RED, number)));
    let view = async {
        company.until(1, 11).await;
        let view = company
            .send(ADMIN, Method::GET, "/admin/org-policy", Value::Null)
            .await;
        company.pace.add_permits(12);
        view
    };
    let (_, (status, view)) = tokio::join!(flood, view);
    assert_eq!(company.seen.lock().expect("model").most[RED], 1);
    assert_eq!(status, 200);
    let red = view["tenants_now"]["in_use"]
        .as_array()
        .expect("tenants")
        .iter()
        .find(|tenant| tenant["tenant"] == "red")
        .expect("red");
    assert_eq!(red["held"]["requests"], 1, "{view}");
    assert_eq!(red["waiting"], 11, "{view}");

    if tenants::generations().capacity().gpu > 0 && !lattice_sys::memory().unified {
        return;
    }
    let before = company.started();
    let question = json!({
        "message": "say hello", "stream": false, "model": "demo", "conversation_id": "blue",
    });
    let (_, answer) = company.send(BLUE, Method::POST, "/chat", question).await;
    let refused = answer["trace"]["response_preview"].to_string();
    assert!(refused.contains("bytes of memory"), "got: {refused:?}");
    assert_eq!(company.started(), before, "the model was not asked");
}

#[tokio::test(flavor = "multi_thread")]
async fn an_answer_stays_with_the_tenant_it_was_written_for() {
    let _turn = turns::take().await;
    let folder = tempfile::tempdir().expect("folder");
    seed(folder.path(), "알파 프로젝트 예산은 1,200만 원이다.");
    let company = company(folder.path(), json!({"red": {}, "blue": {}})).await;
    company.pace.add_permits(3);
    let question = |chat: usize| {
        json!({
            "message": "내 문서에서 알파 프로젝트 예산이 얼마야?",
            "stream": false,
            "model": "demo",
            "conversation_id": format!("records-{chat}"),
        })
    };
    let ask = |who: &'static str, chat: usize| {
        let company = &company;
        async move {
            let (_, body) = company
                .send(who, Method::POST, "/chat", question(chat))
                .await;
            body["answer_cache"]["reused"] == true
        }
    };
    assert!(!ask(RED, 1).await);
    assert_eq!(company.started(), 1);
    assert!(!ask(BLUE, 2).await, "another tenant asks the model itself");
    assert_eq!(company.started(), 2, "each on a cache key of its own");
    let mut users = company.auth.users().load();
    let mut moved = users.get(RED).expect("red").clone();
    moved.insert("tenant_id".into(), json!("blue"));
    users.insert(RED, moved);
    company.auth.users().save(&users).unwrap();
    assert_eq!(tenants::tenant_of(RED), "blue");
    assert!(!ask(RED, 3).await, "a person who moved starts afresh");
    assert_eq!(company.started(), 3);
}

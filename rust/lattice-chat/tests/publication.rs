use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::body::Body;
use axum::routing::{get, post};
use axum::Router;
use lattice_auth::{AuthConfig, AuthState, Clock, WorkspaceResolver};
use lattice_base::pyjson::OrderedMap;
use lattice_chat::{router, ChatConfig, ChatState, ChatWorker, PublicationGate, PublicationMode};
use lattice_graph_store::graph_write::GraphWriter;
use lattice_store_api::graph::{ChunkPiece, IngestContentRequest};
use serde_json::{json, Map, Value};
use tokio::sync::mpsc::{channel, Receiver, Sender};

const EMAIL: &str = "owner@fixture.local";

struct Membership(AtomicBool);

impl WorkspaceResolver for Membership {
    fn resolve_read_scope(
        &self,
        requested: Option<&str>,
        user: Option<&str>,
    ) -> Result<Option<String>, String> {
        self.resolve_write_scope(requested, user)
    }

    fn resolve_write_scope(
        &self,
        requested: Option<&str>,
        _user: Option<&str>,
    ) -> Result<Option<String>, String> {
        if self.0.load(Ordering::SeqCst) {
            Ok(Some(requested.unwrap_or("personal").to_string()))
        } else {
            Err("not a member".into())
        }
    }
}

struct Rig {
    origin: String,
    token: String,
    model: Sender<String>,
    called: Arc<AtomicBool>,
    gate: Arc<PublicationGate>,
    member: Arc<Membership>,
    graph: GraphWriter,
    data: tempfile::TempDir,
}

async fn listen(app: Router) -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    origin
}

fn model_body(slot: Arc<Mutex<Option<Receiver<String>>>>) -> Body {
    let receiver = slot.lock().unwrap().take().expect("one model call");
    Body::from_stream(futures_util::stream::unfold(
        receiver,
        |mut receiver| async move {
            let text = receiver.recv().await?;
            let frame = format!("data: {}\n\n", json!({ "text": text }));
            Some((Ok::<_, std::io::Error>(frame), receiver))
        },
    ))
}

impl Rig {
    async fn start(floor: PublicationMode) -> Self {
        let data = tempfile::tempdir().unwrap();
        let mut users = OrderedMap::new();
        users.insert(
            EMAIL,
            json!({
                "password": "x", "name": "owner", "role": "admin", "disabled": false,
                "id": lattice_auth::stable_user_id(EMAIL), "email": EMAIL,
            }),
        );
        std::fs::write(
            data.path().join("users.json"),
            lattice_base::pyjson::dumps_indent2(&users).unwrap(),
        )
        .unwrap();
        let env = HashMap::from([
            ("LATTICEAI_REQUIRE_AUTH".to_string(), "1".to_string()),
            (
                "LATTICEAI_DATA_DIR".to_string(),
                data.path().to_string_lossy().into_owned(),
            ),
        ]);
        let mut config = AuthConfig::from_map(&env, None);
        config.data_dir = data.path().to_path_buf();
        let auth = AuthState::with_clock(config, Clock::frozen(1_786_000_000.0));
        let token = auth.sessions().create("user:owner", Some(EMAIL));
        let (model, receiver) = channel(64);
        let slot = Arc::new(Mutex::new(Some(receiver)));
        let called = Arc::new(AtomicBool::new(false));
        let signal = Arc::clone(&called);
        let worker = listen(
            Router::new()
                .route(
                    "/worker/llm/stream",
                    post(move || {
                        let slot = Arc::clone(&slot);
                        signal.store(true, Ordering::SeqCst);
                        async move { model_body(slot) }
                    }),
                )
                .route(
                    "/models",
                    get(|| async { axum::Json(json!({"loaded": ["demo"], "current": "demo"})) }),
                ),
        )
        .await;
        let graph_db = data.path().join("knowledge_graph.sqlite");
        let store = Arc::new(lattice_base::store::Store::open(&graph_db).unwrap());
        let graph = GraphWriter::open(Arc::clone(&store), data.path().join("blobs")).unwrap();
        let gate = Arc::new(PublicationGate::default());
        let member = Arc::new(Membership(AtomicBool::new(true)));
        let state = ChatState::new(
            auth,
            ChatConfig {
                data_dir: data.path().to_path_buf(),
                graph_db: Some(graph_db),
                agent_root: data.path().join("agent"),
                ..ChatConfig::default()
            },
        )
        .with_worker(ChatWorker::new(&worker).unwrap())
        .with_graph(GraphWriter::open(store, data.path().join("blobs")).unwrap())
        .with_workspace(Arc::clone(&member) as Arc<dyn WorkspaceResolver>)
        .with_publication(Arc::clone(&gate))
        .with_publication_floor(floor);
        Self {
            origin: listen(router(state)).await,
            token,
            model,
            called,
            gate,
            member,
            graph,
            data,
        }
    }

    fn seed(&self, title: &str, text: &str) -> String {
        self.graph
            .ingest_content(&IngestContentRequest {
                source_type: "note".into(),
                title: title.into(),
                text: text.into(),
                chunks: vec![ChunkPiece {
                    text: text.into(),
                    fields: Map::new(),
                    embedding: None,
                }],
                ..Default::default()
            })
            .unwrap()
            .node_id
    }

    async fn ask(&self, message: &str, stream: bool) -> lattice_egress::Response {
        self.post(json!({
            "message": message, "stream": stream, "model": "demo", "conversation_id": "c-1",
        }))
        .await
    }

    async fn post(&self, body: Value) -> lattice_egress::Response {
        lattice_egress::http_client::HttpClientSpec::new(
            lattice_egress::http_client::HttpPurpose::LocalService,
        )
        .bypass_proxy()
        .timeout(Duration::from_secs(20))
        .build()
        .unwrap()
        .post(format!("{}/chat", self.origin))
        .header("cookie", format!("session_token={}", self.token))
        .header("content-type", "application/json")
        .body(body.to_string())
        .send()
        .await
        .unwrap()
    }

    fn say(&self, text: &str) {
        self.model.try_send(text.into()).unwrap();
    }

    fn history(&self) -> String {
        let conn =
            rusqlite::Connection::open(self.data.path().join("knowledge_graph.sqlite")).unwrap();
        let mut statement = conn
            .prepare("SELECT COALESCE(summary, '') || attrs FROM nodes_v2")
            .unwrap();
        let rows: Vec<String> = statement
            .query_map([], |row| row.get(0))
            .unwrap()
            .map(Result::unwrap)
            .collect();
        rows.join("\n")
    }
}

async fn read_until(response: &mut lattice_egress::Response, seen: &mut String, wanted: &str) {
    while !seen.contains(wanted) {
        let chunk = tokio::time::timeout(Duration::from_secs(10), response.chunk())
            .await
            .unwrap_or_else(|_| panic!("no {wanted:?} in {seen}"))
            .unwrap()
            .unwrap_or_else(|| panic!("ended without {wanted:?}: {seen}"));
        seen.push_str(&String::from_utf8_lossy(&chunk));
    }
}

fn text_of(body: &str) -> String {
    body.lines()
        .filter_map(|line| line.strip_prefix("data: "))
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .filter_map(|frame| frame["chunk"].as_str().map(str::to_string))
        .collect()
}

#[tokio::test]
async fn sentences_are_published_whole_while_the_model_is_still_writing() {
    let rig = Rig::start(PublicationMode::default()).await;
    let mut response = rig.ask("hello there", true).await;
    let mut seen = String::new();
    for piece in ["Fir", "st sentence", ". Sec"] {
        rig.say(piece);
    }
    read_until(&mut response, &mut seen, "First sentence.").await;
    assert!(!seen.contains("Sec"), "{seen}");
    rig.say("ond half");
    drop(rig.model);
    read_until(&mut response, &mut seen, "[DONE]").await;
    assert_eq!(text_of(&seen), "First sentence. Second half");
    assert!(seen.contains("\"trace\""), "{seen}");
}

async fn revoked_mid_answer(revoke: impl FnOnce(&Rig, &str)) {
    let rig = Rig::start(PublicationMode::default()).await;
    let node = rig.seed("Phoenix rollback", "Phoenix rollback restarts the host");
    let mut response = rig.ask("Phoenix rollback", true).await;
    let mut seen = String::new();
    rig.say("Public part. Pending sec");
    read_until(&mut response, &mut seen, "Public part.").await;
    revoke(&rig, &node);
    rig.say("ret-tail. More secret-tail. ");
    read_until(&mut response, &mut seen, "[DONE]").await;
    assert!(!seen.contains("Pending"), "{seen}");
    assert!(!seen.contains("ret-tail"), "{seen}");
    assert!(!seen.contains("restarts the host"), "{seen}");
    assert_eq!(seen.matches("\"revoked\":true").count(), 1, "{seen}");
    let history = rig.history();
    assert!(history.contains("Public part."), "{history}");
    assert!(!history.contains("ret-tail"), "{history}");
}

#[tokio::test]
async fn revoking_the_workspace_scope_stops_the_answer() {
    revoked_mid_answer(|rig, _| {
        assert!(
            rig.gate
                .revoke(&PublicationGate::workspace_scope(None))
                .drained
        );
    })
    .await;
}

#[tokio::test]
async fn losing_workspace_membership_stops_the_answer() {
    revoked_mid_answer(|rig, _| rig.member.0.store(false, Ordering::SeqCst)).await;
}

fn write_node(rig: &Rig, sql: &str, node: &str) {
    let mut conn =
        rusqlite::Connection::open(rig.data.path().join("knowledge_graph.sqlite")).unwrap();
    conn.busy_timeout(Duration::from_secs(5)).unwrap();
    lattice_graph_store::register_graph_writer_functions(&mut conn).unwrap();
    assert_eq!(conn.execute(sql, [node]).unwrap(), 1);
}

#[tokio::test]
async fn moving_a_source_to_another_workspace_stops_the_answer() {
    revoked_mid_answer(|rig, node| {
        write_node(
            rig,
            "UPDATE nodes_v2 SET workspace_id = 'other' WHERE id = ?1",
            node,
        );
    })
    .await;
}

#[tokio::test]
async fn making_a_source_private_to_someone_else_stops_the_answer() {
    revoked_mid_answer(|rig, node| {
        write_node(
            rig,
            "UPDATE nodes_v2 SET visibility = 'private', owner_id = 'someone@else' WHERE id = ?1",
            node,
        );
    })
    .await;
}

#[tokio::test]
async fn an_unrelated_write_does_not_stop_the_answer() {
    let rig = Rig::start(PublicationMode::default()).await;
    rig.seed("Phoenix rollback", "Phoenix rollback restarts the host");
    let mut response = rig.ask("Phoenix rollback", true).await;
    let mut seen = String::new();
    rig.say("One. T");
    read_until(&mut response, &mut seen, "One.").await;
    rig.seed("Garden", "Tomatoes need water");
    rig.say("wo.");
    drop(rig.model);
    read_until(&mut response, &mut seen, "[DONE]").await;
    assert_eq!(text_of(&seen), "One. Two.");
}

#[tokio::test]
async fn clearing_the_conversation_stops_its_answer() {
    let rig = Rig::start(PublicationMode::default()).await;
    let mut response = rig.ask("hello there", true).await;
    let mut seen = String::new();
    rig.say("One. T");
    read_until(&mut response, &mut seen, "One.").await;
    let cleared = rig
        .post(json!({"message": "/clear", "conversation_id": "c-1"}))
        .await;
    assert_eq!(cleared.status(), 200);
    rig.say("wo. ");
    read_until(&mut response, &mut seen, "[DONE]").await;
    assert!(
        !seen.contains("Two") && seen.contains("scope_revoked"),
        "{seen}"
    );
}

#[tokio::test]
async fn a_whole_answer_is_refused_when_access_ends_before_it_is_returned() {
    let mut rig = Rig::start(PublicationMode::default()).await;
    rig.seed("Phoenix rollback", "Phoenix rollback restarts the host");
    let (replacement, _) = channel(1);
    let model = std::mem::replace(&mut rig.model, replacement);
    let revoke = async {
        while !rig.called.load(Ordering::SeqCst) {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        model.try_send("secret answer".into()).unwrap();
        rig.gate.revoke(&PublicationGate::user_scope(Some(EMAIL)));
        drop(model);
    };
    let (response, ()) = tokio::join!(rig.ask("Phoenix rollback", false), revoke);
    assert_eq!(response.status(), 403);
    let body = response.text().await.unwrap();
    assert!(body.contains("scope_revoked"), "{body}");
    assert!(!body.contains("secret answer"), "{body}");
    assert!(!rig.history().contains("secret answer"));
}

#[tokio::test]
async fn a_records_answer_never_states_a_number_the_records_do_not_contain() {
    let rig = Rig::start(PublicationMode::default()).await;
    rig.seed(
        "Phoenix budget",
        "The Phoenix budget is 1200 dollars for the launch",
    );
    let mut response = rig
        .ask(
            "What do my notes say about the Phoenix budget launch?",
            true,
        )
        .await;
    rig.say("The Phoenix budget is 1200 dollars. The Phoenix budget is 9900 dollars. Done.");
    drop(rig.model);
    let mut seen = String::new();
    read_until(&mut response, &mut seen, "[DONE]").await;
    assert!(seen.contains("1200 dollars."), "{seen}");
    assert!(!seen.contains("9900"), "{seen}");
    assert!(seen.contains("\"withheld_claims\":1"), "{seen}");
}

#[tokio::test]
async fn a_wrong_calculation_is_never_shown_or_stored_without_its_correction() {
    let mut rig = Rig::start(PublicationMode::default()).await;
    let mut response = rig.ask("add these for me", true).await;
    rig.say("It is 60 km/h * 2 h = 1");
    rig.say("30 km. And 5 km + 3 kg = 8 km. Fine: 2 + 2 = 4.");
    let (replacement, _) = channel(1);
    drop(std::mem::replace(&mut rig.model, replacement));
    let mut seen = String::new();
    read_until(&mut response, &mut seen, "[DONE]").await;
    let text = text_of(&seen);
    assert!(text.contains("= 130 km [checked: 120 km]."), "{text}");
    assert!(text.contains("= 8 km [units do not match: "), "{text}");
    assert!(text.ends_with(" Fine: 2 + 2 = 4."), "{text}");
    let counts = seen.split("\"calculations\":").nth(1).expect("counts");
    for field in ["\"verified\":1", "\"wrong\":1", "\"unit_mismatch\":1"] {
        assert!(counts.contains(field), "{seen}");
    }
    assert!(rig.history().contains("[checked: 120 km]"));
}

#[tokio::test]
async fn a_whole_answer_carries_the_corrections_too() {
    let mut rig = Rig::start(PublicationMode::default()).await;
    let (replacement, _) = channel(1);
    let model = std::mem::replace(&mut rig.model, replacement);
    model.try_send("12 + 30 = 43".into()).unwrap();
    drop(model);
    let body: Value = rig
        .ask("add these for me", false)
        .await
        .json()
        .await
        .unwrap();
    assert_eq!(body["response"], "12 + 30 = 43 [checked: 42]");
    assert_eq!(body["calculations"]["wrong"], 1);
}

#[tokio::test]
async fn an_operator_floor_can_hold_back_the_text_entirely() {
    let rig = Rig::start(PublicationMode::NoPublication).await;
    let mut response = rig.ask("hello there", true).await;
    rig.say("Never shown. ");
    drop(rig.model);
    let mut seen = String::new();
    read_until(&mut response, &mut seen, "[DONE]").await;
    assert!(!seen.contains("Never shown"), "{seen}");
}

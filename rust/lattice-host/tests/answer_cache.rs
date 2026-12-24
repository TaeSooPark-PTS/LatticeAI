//! A question about the records is answered from an earlier answer only while nothing it rests on
//! has changed, and only for the same reader.

use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};

use axum::extract::Json;
use axum::routing::{get, post};
use axum::Router;
use lattice_auth::{AuthConfig, AuthState, Clock};
use lattice_base::pyjson::OrderedMap;
use lattice_chat::{router, ChatConfig, ChatState, ChatWorker};
use lattice_graph_store::graph_write::GraphWriter;
use lattice_retrieval::answer_cache::AnswerCache;
use lattice_store_api::graph::{ChunkPiece, IngestContentRequest};
use serde_json::{json, Map, Value};

const ANN: &str = "ann@fixture.local";
const BOB: &str = "bob@fixture.local";

async fn listen(app: Router) -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let app = app.into_make_service_with_connect_info::<SocketAddr>();
        let _ = axum::serve(listener, app).await;
    });
    format!("http://{addr}")
}

/// What the model says next, and whether it gets to the end.
#[derive(Clone, Copy)]
struct Reply {
    text: &'static str,
    ends: bool,
}

struct Rig {
    origin: String,
    tokens: HashMap<&'static str, String>,
    asked: Arc<Mutex<usize>>,
    reply: Arc<Mutex<Reply>>,
    graph: GraphWriter,
    _data: tempfile::TempDir,
}

impl Rig {
    async fn start() -> Self {
        let data = tempfile::tempdir().unwrap();
        let mut users = OrderedMap::new();
        for email in [ANN, BOB] {
            users.insert(
                email,
                json!({"password": "x", "name": email, "role": "user", "disabled": false,
                       "id": lattice_auth::stable_user_id(email), "email": email}),
            );
        }
        let users = lattice_base::pyjson::dumps_indent2(&users).unwrap();
        std::fs::write(data.path().join("users.json"), users).unwrap();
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
        let tokens = [ANN, BOB]
            .map(|email| (email, auth.sessions().create(email, Some(email))))
            .into();

        let asked = Arc::new(Mutex::new(0));
        let reply = Arc::new(Mutex::new(Reply {
            text: "알파 프로젝트 예산은 1,200만 원입니다.",
            ends: true,
        }));
        let (count, says) = (Arc::clone(&asked), Arc::clone(&reply));
        let worker = Router::new()
            .route(
                "/worker/llm/stream",
                post(move |Json(_): Json<Value>| {
                    *count.lock().unwrap() += 1;
                    let reply = *says.lock().unwrap();
                    let end = if reply.ends { "data: [DONE]\n\n" } else { "" };
                    let body = format!("data: {}\n\n{end}", json!({"text": reply.text}));
                    async move { ([("content-type", "text/event-stream")], body) }
                }),
            )
            .route(
                "/models",
                get(|| async { Json(json!({"loaded": ["demo"], "current": "demo"})) }),
            );

        let graph_db = data.path().join("knowledge_graph.sqlite");
        let store = Arc::new(lattice_base::store::Store::open(&graph_db).unwrap());
        let blobs = data.path().join("blobs");
        let graph = GraphWriter::open(Arc::clone(&store), blobs).unwrap();
        let answers = AnswerCache::open(store, &data.path().join("cag.sqlite")).unwrap();
        let state = ChatState::new(
            auth,
            ChatConfig {
                data_dir: data.path().to_path_buf(),
                graph_db: Some(graph_db),
                agent_root: data.path().join("agent"),
                ..ChatConfig::default()
            },
        )
        .with_worker(ChatWorker::new(listen(worker).await).unwrap())
        .with_graph(graph.clone())
        .with_answers(Arc::new(answers));
        Self {
            origin: listen(router(state)).await,
            tokens,
            asked,
            reply,
            graph,
            _data: data,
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

    fn asked(&self) -> usize {
        *self.asked.lock().unwrap()
    }

    async fn send(&self, method: &str, path: &str, who: &str, body: Value) -> String {
        let spec = lattice_egress::http_client::HttpClientSpec::new(
            lattice_egress::http_client::HttpPurpose::LocalService,
        );
        let response = spec
            .bypass_proxy()
            .build()
            .unwrap()
            .request(method.parse().unwrap(), format!("{}{path}", self.origin))
            .header("cookie", format!("session_token={}", self.tokens[who]))
            .header("content-type", "application/json")
            .body(body.to_string())
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), 200);
        response.text().await.unwrap()
    }

    /// Asks in a new conversation. Returns the answer and whether it was given before.
    async fn ask(&self, who: &str, question: &str) -> (String, bool) {
        let body = json!({"message": question, "stream": false, "model": "demo",
            "conversation_id": format!("c{}", uniq())});
        let reply: Value =
            serde_json::from_str(&self.send("POST", "/chat", who, body).await).unwrap();
        (
            reply["response"].as_str().unwrap_or_default().to_string(),
            reply["answer_cache"]["reused"] == true,
        )
    }

    async fn stream(&self, who: &str, question: &str) -> (String, bool) {
        let body = json!({"message": question, "stream": true, "model": "demo",
            "conversation_id": format!("c{}", uniq())});
        let reply = self.send("POST", "/chat", who, body).await;
        let frames: Vec<Value> = reply
            .lines()
            .filter_map(|line| serde_json::from_str(line.strip_prefix("data: ")?).ok())
            .collect();
        (
            frames
                .iter()
                .filter_map(|frame| frame["chunk"].as_str())
                .collect(),
            frames
                .iter()
                .any(|frame| frame["answer_cache"]["reused"] == true),
        )
    }
}

fn uniq() -> usize {
    static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}

const QUESTION: &str = "내 문서에서 알파 프로젝트 예산이 얼마야?";

#[tokio::test]
async fn the_same_question_is_answered_once_and_shown_both_ways() {
    let rig = Rig::start().await;
    rig.seed("알파 프로젝트 계획", "알파 프로젝트 예산은 1,200만 원이다.");
    let (first, reused) = rig.ask(ANN, QUESTION).await;
    assert!(first.contains("1,200만 원"), "{first}");
    assert!(!reused);
    let (second, reused) = rig.ask(ANN, QUESTION).await;
    assert!(reused);
    assert_eq!(second, first);
    let (streamed, reused) = rig
        .stream(ANN, "내 문서에서 알파 프로젝트 예산이 얼마예요")
        .await;
    assert!(reused);
    assert_eq!(streamed, first);
    assert_eq!(rig.asked(), 1);
    let (_, reused) = rig
        .ask(ANN, "내 문서에서 알파 프로젝트 기간이 얼마야?")
        .await;
    assert!(!reused);
}

#[tokio::test]
async fn another_person_never_gets_the_answer() {
    let rig = Rig::start().await;
    rig.seed("알파 프로젝트 계획", "알파 프로젝트 예산은 1,200만 원이다.");
    rig.ask(ANN, QUESTION).await;
    let (_, reused) = rig.ask(BOB, QUESTION).await;
    assert!(!reused);
}

#[tokio::test]
async fn a_changed_or_deleted_document_ends_the_answer() {
    let rig = Rig::start().await;
    let plan = rig.seed("알파 프로젝트 계획", "알파 프로젝트 예산은 1,200만 원이다.");
    let extra = rig.seed("점심 메뉴", "월요일은 비빔밥이다.");
    rig.ask(ANN, QUESTION).await;
    assert!(rig.ask(ANN, QUESTION).await.1);
    assert!(rig.graph.delete_node(&extra).unwrap());
    assert!(!rig.ask(ANN, QUESTION).await.1);
    assert!(rig.ask(ANN, QUESTION).await.1);
    rig.graph.set_node_sensitivity(&plan, true, None).unwrap();
    assert!(!rig.ask(ANN, QUESTION).await.1);
    assert!(rig.graph.delete_node(&plan).unwrap());
    let (after, reused) = rig.ask(ANN, QUESTION).await;
    assert!(!reused);
    assert!(!after.contains("1,200"), "{after}");
}

#[tokio::test]
async fn a_cut_answer_and_a_cleared_history_leave_nothing_to_reuse() {
    let rig = Rig::start().await;
    rig.seed("알파 프로젝트 계획", "알파 프로젝트 예산은 1,200만 원이다.");
    let whole = *rig.reply.lock().unwrap();
    *rig.reply.lock().unwrap() = Reply {
        text: "알파 프로젝트 예산은",
        ends: false,
    };
    rig.ask(ANN, QUESTION).await;
    rig.stream(ANN, QUESTION).await;
    *rig.reply.lock().unwrap() = whole;
    assert!(!rig.stream(ANN, QUESTION).await.1);
    assert!(rig.stream(ANN, QUESTION).await.1);
    rig.send("DELETE", "/history", ANN, json!({})).await;
    assert!(!rig.ask(ANN, QUESTION).await.1);
}

#[tokio::test]
async fn an_answer_that_speaks_of_today_is_not_kept() {
    let rig = Rig::start().await;
    rig.seed("알파 프로젝트 계획", "알파 프로젝트 예산은 1,200만 원이다.");
    rig.reply.lock().unwrap().text = "오늘 기준 예산은 1,200만 원입니다.";
    rig.ask(ANN, QUESTION).await;
    assert!(!rig.ask(ANN, QUESTION).await.1);
}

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
    profile: Arc<Mutex<lattice_chat::state::ModelContext>>,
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
        let profile = Arc::new(Mutex::new(lattice_chat::state::ModelContext::default()));
        let limits = Arc::clone(&profile);
        let state = ChatState::new(
            auth,
            ChatConfig {
                data_dir: data.path().to_path_buf(),
                graph_db: Some(graph_db),
                agent_root: data.path().join("agent"),
                ..ChatConfig::default()
            },
        )
        .with_model_context(Arc::new(move |_| limits.lock().unwrap().clone()))
        .with_worker(ChatWorker::new(listen(worker).await).unwrap())
        .with_graph(graph.clone())
        .with_answers(Arc::new(answers));
        Self {
            origin: listen(router(state)).await,
            tokens,
            asked,
            profile,
            reply,
            graph,
            _data: data,
        }
    }

    /// More to be found about the same words than one prompt has room for.
    fn seed_related(&self) {
        for (title, text) in [
            (
                "알파 예산 승인",
                "알파 프로젝트 예산 승인은 박 팀장이 맡는다.",
            ),
            ("알파 예산 회의", "프로젝트 예산 회의는 회의실에서 연다."),
            ("알파 일정", "알파 프로젝트 일정은 여섯 달이다."),
            ("베타 예산", "베타 예산은 아직 없다."),
            ("프로젝트 목록", "프로젝트는 알파와 베타 둘이다."),
        ] {
            self.seed(title, text);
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
        let incomplete =
            path == "/chat" && body["stream"] == false && !self.reply.lock().unwrap().ends;
        assert_eq!(response.status(), if incomplete { 502 } else { 200 });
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

const ANSWERS: [&str; 6] = [
    "예산은 1,200만 원입니다.",
    "일정은 여섯 달입니다.",
    "박 팀장이 맡습니다.",
    "회의실에서 엽니다.",
    "아직 정해지지 않았습니다.",
    "알파와 베타 둘입니다.",
];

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
    rig.seed_related();
    let extra = rig.seed("점심 메뉴", "월요일은 비빔밥이다.");
    rig.ask(ANN, QUESTION).await;
    assert!(rig.ask(ANN, QUESTION).await.1);
    assert!(rig.graph.delete_node(&extra).unwrap());
    assert!(rig.ask(ANN, QUESTION).await.1);
    let part = |table: &str, column: &str| {
        let sql = format!("DELETE FROM {table} WHERE {column} = ?1");
        rig.graph
            .write_txn(|txn| Ok(txn.execute(&sql, [&plan])?))
            .unwrap()
    };
    assert!(part("chunks", "source_node") > 0);
    assert!(!rig.ask(ANN, QUESTION).await.1);
    assert!(rig.ask(ANN, QUESTION).await.1);
    rig.graph.set_node_sensitivity(&plan, true, None).unwrap();
    assert!(!rig.ask(ANN, QUESTION).await.1);
    assert!(rig.graph.delete_node(&plan).unwrap());
    assert!(!rig.ask(ANN, QUESTION).await.1);
}

#[tokio::test]
async fn a_question_in_other_words_gets_the_answer_but_another_question_never_does() {
    let rig = Rig::start().await;
    let plan = rig.seed("알파 프로젝트 계획", "알파 프로젝트 예산은 1,200만 원이다.");
    let (first, _) = rig.ask(ANN, QUESTION).await;
    let same = "내 문서에서 알파 프로젝트 예산이 얼마인가요?";
    assert_eq!(rig.ask(ANN, same).await, (first, true));
    let asked = rig.asked();
    let others = [
        "내 문서에서 베타 프로젝트 예산이 얼마야?",
        "내 문서에서 알파 프로젝트 예산이 얼마 안 돼?",
        "내 문서에서 알파 프로젝트 2차 예산이 얼마야?",
        "알파 프로젝트 이름 추천해줘",
        "알파 프로젝트 이름 추천해줘",
    ];
    for other in others {
        assert!(!rig.ask(ANN, other).await.1, "{other}");
    }
    assert!(!rig.ask(BOB, same).await.1);
    assert_eq!(rig.asked(), asked + others.len() + 1);
    assert!(rig.graph.delete_node(&plan).unwrap());
    assert!(!rig.ask(ANN, same).await.1);
}

#[tokio::test]
async fn a_picture_is_always_looked_at_anew() {
    let rig = Rig::start().await;
    let body = json!({"message": "이게 뭐야?", "stream": false, "model": "demo",
        "conversation_id": "c-picture", "image_data": "data:image/png;base64,AAAA"});
    for _ in 0..2 {
        let reply = rig.send("POST", "/chat", ANN, body.clone()).await;
        assert!(!reply.contains("\"reused\""), "{reply}");
    }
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
    let (partial, reused) = rig.ask(ANN, QUESTION).await;
    assert_eq!(partial, "알파 프로젝트 예산은");
    assert!(!reused);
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

#[tokio::test]
async fn questions_about_records_asked_again_and_again_are_answered_from_before() {
    let rig = Rig::start().await;
    rig.seed("알파 프로젝트 계획", "알파 프로젝트 예산은 1,200만 원이다.");
    rig.seed_related();
    let questions = [
        "알파 프로젝트 예산이 얼마야?",
        "알파 프로젝트 일정이 어떻게 돼?",
        "예산 승인은 누가 맡아?",
        "예산 회의는 어디서 열어?",
        "베타 예산은 정해졌어?",
        "프로젝트는 몇 개야?",
    ];
    let (mut again, mut reused) = (0, 0);
    for round in 0..5 {
        for (at, question) in questions.iter().enumerate() {
            let question = &format!("내 문서에서 {question}");
            rig.reply.lock().unwrap().text = ANSWERS[at];
            let (answer, before) = rig.ask(ANN, question).await;
            assert!(answer.contains(ANSWERS[at]), "{answer}");
            again += usize::from(round > 0);
            reused += usize::from(before);
        }
    }
    println!("reused {reused} of {again}");
    assert!(reused * 3 >= again, "{reused} of {again}");
}

#[tokio::test]
async fn hybrid_answer_reuse_is_bound_to_runtime_window_and_revision() {
    let rig = Rig::start().await;
    rig.seed("알파 프로젝트 계획", "알파 프로젝트 예산은 1,200만 원이다.");
    for (window, digest) in [(4096, "rev-a"), (16384, "rev-a"), (16384, "rev-b")] {
        *rig.profile.lock().unwrap() = lattice_chat::state::ModelContext {
            window: Some(window),
            digest: Some(digest.into()),
        };
        assert!(!rig.ask(ANN, QUESTION).await.1, "{window}/{digest}");
        assert!(rig.stream(ANN, QUESTION).await.1);
    }
    assert_eq!(rig.asked(), 3);
}

#[tokio::test]
async fn hybrid_conflicting_graph_evidence_cannot_reuse_an_answer() {
    let rig = Rig::start().await;
    let a = rig.seed(
        "알파 프로젝트 예산 초안",
        "알파 프로젝트 예산은 1,200만 원이다.",
    );
    let b = rig.seed(
        "알파 프로젝트 예산 공지",
        "알파 프로젝트 예산은 1,500만 원이다.",
    );
    rig.graph.store().with_write_txn(|tx|{
        tx.execute("INSERT INTO edges(id,from_node,to_node,type,weight,metadata_json,created_at) VALUES('conflict',?1,?2,'CONTRADICTS',1.0,'{}','2026-01-01')",rusqlite::params![a,b])?;
        Ok(())
    }).unwrap();
    for _ in 0..2 {
        let body = json!({"message":QUESTION,"stream":false,"model":"demo","conversation_id":format!("c{}",uniq())});
        let reply: Value =
            serde_json::from_str(&rig.send("POST", "/chat", ANN, body).await).unwrap();
        let assembly = &reply["trace"]["context_assembly"];
        assert_eq!(assembly["hybrid"]["conflicts"], 1, "{assembly}");
        assert_ne!(reply["answer_cache"]["reused"], true);
    }
    assert_eq!(rig.asked(), 2);
}

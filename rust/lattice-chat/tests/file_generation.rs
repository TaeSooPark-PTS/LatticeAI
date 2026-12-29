use std::collections::HashMap;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::extract::{Json, Path as AxumPath};
use axum::http::StatusCode;
use axum::response::Response as AxumResponse;
use axum::routing::{get, post};
use axum::Router;
use base64::Engine;
use lattice_auth::{AuthConfig, AuthState, Clock, WorkspaceResolver};
use lattice_base::pyjson::OrderedMap;
use lattice_chat::{router, ChatConfig, ChatState, ChatWorker};
use serde_json::{json, Value};

#[derive(Clone)]
struct Script {
    replies: Arc<Mutex<Vec<String>>>,
    seen: Arc<Mutex<Vec<Value>>>,
    renders: Arc<Mutex<Vec<Value>>>,
    document: Arc<Mutex<Option<Vec<u8>>>>,
    delay: Duration,
    failures: Vec<usize>,
}

impl Script {
    fn new(replies: &[&str]) -> Self {
        Self {
            replies: Arc::new(Mutex::new(
                replies.iter().rev().map(|text| text.to_string()).collect(),
            )),
            seen: Arc::new(Mutex::new(Vec::new())),
            renders: Arc::new(Mutex::new(Vec::new())),
            document: Arc::new(Mutex::new(Some(
                b"PK\x03\x04 a real enough document".to_vec(),
            ))),
            delay: Duration::from_millis(0),
            failures: Vec::new(),
        }
    }

    fn failing(mut self, calls: &[usize]) -> Self {
        self.failures = calls.to_vec();
        self
    }

    fn slow(mut self, delay: Duration) -> Self {
        self.delay = delay;
        self
    }

    fn without_a_document_builder(self) -> Self {
        *self.document.lock().unwrap() = None;
        self
    }

    fn next(&self) -> String {
        self.replies.lock().unwrap().pop().unwrap_or_default()
    }

    fn prompts(&self) -> Vec<Value> {
        self.seen.lock().unwrap().clone()
    }

    fn asked(&self) -> usize {
        self.seen.lock().unwrap().len()
    }

    fn rendered(&self) -> Vec<Value> {
        self.renders.lock().unwrap().clone()
    }
}

fn encode(bytes: &[u8]) -> String {
    base64::engine::general_purpose::STANDARD.encode(bytes)
}

async fn spawn_worker(script: Script) -> String {
    let models = json!({"loaded": ["demo"], "current": "demo"});
    let app = Router::new()
        .route(
            "/models",
            get(move || {
                let models = models.clone();
                async move { axum::Json(models) }
            }),
        )
        .route(
            "/worker/extract",
            post(|Json(_body): Json<Value>| async move {
                axum::Json(json!({"concepts": [], "triples": [], "semantic": []}))
            }),
        )
        .route(
            "/worker/render/{kind}",
            post({
                let script = script.clone();
                move |AxumPath(kind): AxumPath<String>, Json(body): Json<Value>| {
                    let script = script.clone();
                    async move {
                        let mut record = body.clone();
                        if let Some(object) = record.as_object_mut() {
                            object.insert("kind".into(), json!(kind));
                        }
                        script.renders.lock().unwrap().push(record);
                        let built = script.document.lock().unwrap().clone();
                        match built {
                            Some(bytes) => (
                                StatusCode::OK,
                                axum::Json(json!({
                                    "content_b64": encode(&bytes),
                                    "bytes": bytes.len(),
                                })),
                            ),
                            None => (
                                StatusCode::SERVICE_UNAVAILABLE,
                                axum::Json(json!({
                                    "detail": format!("this worker cannot render '{kind}'"),
                                })),
                            ),
                        }
                    }
                }
            }),
        )
        .route(
            "/worker/llm/stream",
            post({
                let script = script.clone();
                move |Json(body): Json<Value>| {
                    let script = script.clone();
                    async move {
                        script.seen.lock().unwrap().push(body);
                        if !script.delay.is_zero() {
                            tokio::time::sleep(script.delay).await;
                        }
                        let reply = script.next();
                        let mut frames = String::new();
                        if !reply.is_empty() {
                            frames.push_str(&format!("data: {}\n\n", json!({"text": reply})));
                        }
                        if script.failures.contains(&script.asked()) {
                            frames.push_str("data: {\"error\":\"generation failed\"}\n\n");
                        } else {
                            frames.push_str("data: [DONE]\n\n");
                        }
                        AxumResponse::builder()
                            .status(StatusCode::OK)
                            .header("content-type", "text/event-stream")
                            .body(axum::body::Body::from(frames))
                            .unwrap()
                    }
                }
            }),
        );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind worker");
    let addr = listener.local_addr().expect("addr");
    tokio::spawn(async move {
        let _ = axum::serve(listener, app.into_make_service()).await;
    });
    format!("http://{addr}")
}

struct Install {
    origin: String,
    token: String,
    script: Script,
    agent_root: PathBuf,
    _data: tempfile::TempDir,
    _agent: tempfile::TempDir,
}

struct Personal;

impl WorkspaceResolver for Personal {
    fn resolve_read_scope(
        &self,
        requested: Option<&str>,
        _user: Option<&str>,
    ) -> Result<Option<String>, String> {
        Ok(requested
            .map(str::to_string)
            .or_else(|| Some("personal".into())))
    }

    fn resolve_write_scope(
        &self,
        requested: Option<&str>,
        user: Option<&str>,
    ) -> Result<Option<String>, String> {
        self.resolve_read_scope(requested, user)
    }
}

fn seed_users(dir: &Path) {
    let email = "owner@fixture.local";
    let mut owner = OrderedMap::new();
    owner.insert("password", json!("x"));
    owner.insert("name", json!("owner"));
    owner.insert("nickname", json!("owner"));
    owner.insert("role", json!("admin"));
    owner.insert("disabled", json!(false));
    owner.insert("id", json!(lattice_auth::stable_user_id(email)));
    owner.insert("email", json!(email));
    let mut users = OrderedMap::new();
    users.insert(email, serde_json::to_value(owner).unwrap());
    std::fs::write(
        dir.join("users.json"),
        lattice_base::pyjson::dumps_indent2(&users).expect("users"),
    )
    .expect("write users");
}

impl Install {
    async fn start(script: Script) -> Self {
        let data = tempfile::tempdir().expect("data");
        let agent = tempfile::tempdir().expect("agent");
        seed_users(data.path());

        let mut env = HashMap::new();
        env.insert("LATTICEAI_REQUIRE_AUTH".into(), "1".into());
        env.insert(
            "LATTICEAI_DATA_DIR".into(),
            data.path().to_string_lossy().into_owned(),
        );
        let mut config = AuthConfig::from_map(&env, None);
        config.data_dir = data.path().to_path_buf();
        let auth = AuthState::with_clock(config, Clock::frozen(1_786_000_000.0));
        let token = auth
            .sessions()
            .create("user:owner", Some("owner@fixture.local"));

        let worker_origin = spawn_worker(script.clone()).await;
        let graph_db = data.path().join("knowledge_graph.sqlite");
        let store = Arc::new(lattice_base::store::Store::open(&graph_db).expect("store"));
        let graph = lattice_graph_store::graph_write::GraphWriter::open(
            store,
            data.path().join("knowledge_graph_blobs"),
        )
        .expect("graph writer");
        let state = ChatState::new(
            auth,
            ChatConfig {
                data_dir: data.path().to_path_buf(),
                graph_db: Some(graph_db),
                agent_root: agent.path().to_path_buf(),
                ..ChatConfig::default()
            },
        )
        .with_worker(ChatWorker::new(&worker_origin).expect("worker"))
        .with_text_models(lattice_egress::text_models::TextModels::none())
        .with_graph(graph)
        .with_workspace(Arc::new(Personal));
        let app = router(state);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind");
        let addr: SocketAddr = listener.local_addr().expect("addr");
        tokio::spawn(async move {
            let _ = axum::serve(
                listener,
                app.into_make_service_with_connect_info::<SocketAddr>(),
            )
            .await;
        });
        Self {
            origin: format!("http://{addr}"),
            token,
            script,
            agent_root: agent.path().to_path_buf(),
            _data: data,
            _agent: agent,
        }
    }

    fn client(&self) -> lattice_egress::Client {
        lattice_egress::http_client::HttpClientSpec::new(
            lattice_egress::http_client::HttpPurpose::LocalService,
        )
        .bypass_proxy()
        .timeout(Duration::from_secs(30))
        .build()
        .expect("client")
    }

    async fn chat(&self, body: Value) -> (u16, Value) {
        let response = self.send(body).await;
        let status = response.status().as_u16();
        let text = response.text().await.expect("text");
        (
            status,
            serde_json::from_str(&text).unwrap_or(Value::String(text)),
        )
    }

    async fn send(&self, body: Value) -> lattice_egress::Response {
        self.client()
            .post(format!("{}/chat", self.origin))
            .header("cookie", format!("session_token={}", self.token))
            .header("content-type", "application/json")
            .header("X-Lattice-Language", "ko")
            .body(serde_json::to_string(&body).expect("body"))
            .send()
            .await
            .expect("chat")
    }

    fn last_answer(&self) -> String {
        let db =
            rusqlite::Connection::open(self._data.path().join("knowledge_graph.sqlite")).unwrap();
        db.query_row(
            "SELECT content FROM conversation_messages WHERE role = 'assistant' ORDER BY id DESC LIMIT 1",
            [], |row| row.get(0)
        ).unwrap()
    }

    fn read(&self, relative: &str) -> String {
        std::fs::read_to_string(self.agent_root.join(relative)).expect("the file that was written")
    }

    fn exists(&self, relative: &str) -> bool {
        self.agent_root.join(relative).exists()
    }
}

const CLEAN_PAGE: &str = "<!doctype html>\n<html lang=\"ko\">\n<head><meta charset=\"utf-8\"><title>할 일</title></head>\n<body><h1>할 일</h1></body>\n</html>";
const TRUNCATED_PAGE: &str = "<!doctype html>\n<html lang=\"ko\">\n<head><meta charset=\"utf-8\"><title>할 일</title></head>\n<body><h1>할 일";
const REFUSAL: &str = "죄송하지만 파일을 만들 수 없습니다. 대신 방법을 알려드릴게요.";

fn ask(message: &str) -> Value {
    json!({"message": message, "conversation_id": "conv-1", "stream": false})
}

#[tokio::test]
async fn a_plain_html_request_writes_the_page_the_model_wrote() {
    let install = Install::start(Script::new(&[CLEAN_PAGE])).await;
    let (status, body) = install.chat(ask("HTML 파일 만들어줘")).await;

    assert_eq!(status, 200, "{body}");
    assert_eq!(body["created_files"][0]["path"], "generated_page.html");
    assert_eq!(
        install.read("generated_page.html"),
        CLEAN_PAGE,
        "content that validates is written byte for byte"
    );
    let artifact = &body["artifacts"][0];
    assert_eq!(artifact["valid"], true);
    assert_eq!(artifact["repaired"], false);
    assert_eq!(artifact["previewable"], true);
    assert_eq!(artifact["bytes"], CLEAN_PAGE.len());
    assert_eq!(body["generation"]["repaired"], false);
    assert_eq!(body["generation"]["attempts"][0]["outcome"], "clean");
    assert_eq!(body["action_route"], "chat_file_generation");
    assert_eq!(body["final_state"], "DONE");
    assert_eq!(body["brain_ingest"]["status"], "ok");
    assert!(
        body["response"]
            .as_str()
            .unwrap_or_default()
            .contains("generated_page.html 파일을 만들었습니다"),
        "{body}"
    );

    assert_eq!(install.script.asked(), 1, "a clean reply is not retried");
    let prompt = &install.script.prompts()[0];
    assert_eq!(prompt["mode"], "document");
    assert_eq!(prompt["model_id"], "demo");
    let system = prompt["context"].as_str().unwrap_or_default();
    assert!(system.contains(lattice_chat::filegen::prompts::SYSTEM));
    assert!(system.contains(lattice_chat::filegen::prompts::HTML));
    assert!(prompt["message"]
        .as_str()
        .unwrap_or_default()
        .contains("HTML 파일 만들어줘"));
    assert!(
        prompt["max_tokens"].as_i64().unwrap_or_default()
            >= lattice_chat::filegen::author::MIN_TOKENS,
        "a document needs more room than a chat turn's 2048"
    );
}

#[tokio::test]
async fn a_2b_reply_wrapped_in_prose_and_fences_is_unwrapped_not_repaired() {
    let messy = format!(
        "네! 요청하신 페이지입니다:\n\n```html\n{CLEAN_PAGE}\n```\n\n더 필요하면 말씀해 주세요."
    );
    let install = Install::start(Script::new(&[&messy])).await;
    let (status, body) = install.chat(ask("HTML 파일 만들어줘")).await;

    assert_eq!(status, 200, "{body}");
    assert_eq!(
        install.read("generated_page.html"),
        CLEAN_PAGE,
        "the model's own document, with the chat framing removed"
    );
    assert_eq!(body["artifacts"][0]["valid"], true);
    assert_eq!(
        body["artifacts"][0]["repaired"], false,
        "unwrapping is not repairing: nothing was invented, so the badge stays off"
    );
    assert_eq!(body["generation"]["repaired"], false);
    assert_eq!(body["generation"]["attempts"][0]["outcome"], "sanitized");
    assert_eq!(
        install.script.asked(),
        1,
        "a rescued document is the model's work; asking again would waste a minute"
    );
}

#[tokio::test]
async fn a_truncated_page_is_repaired_and_the_badge_says_so() {
    let install = Install::start(Script::new(&[TRUNCATED_PAGE, TRUNCATED_PAGE])).await;
    let (status, body) = install.chat(ask("HTML 파일 만들어줘")).await;

    assert_eq!(status, 200, "{body}");
    let written = install.read("generated_page.html");
    assert!(written.contains("</html>"), "repair finished the document");
    assert!(written.contains("할 일"), "the model's own text survived");
    assert_eq!(body["artifacts"][0]["repaired"], true);
    assert_eq!(
        body["artifacts"][0]["valid"], true,
        "a repaired document is structurally valid — that is what repair is for"
    );
    assert_eq!(body["generation"]["repaired"], true);
    let attempts = body["generation"]["attempts"].as_array().expect("attempts");
    assert_eq!(attempts.len(), 2, "one retry, and only one");
    assert_eq!(attempts[0]["outcome"], "repaired");
    assert_eq!(attempts[0]["path"], "generated_page.html");

    assert_eq!(install.script.asked(), 2);
    let retry = install.script.prompts()[1]["context"]
        .as_str()
        .unwrap_or_default()
        .to_string();
    assert!(retry.contains("truncated"), "{retry}");
    assert!(retry.contains("Your previous answer could not be used"));
}

#[tokio::test]
async fn a_refusal_is_retried_once_and_then_refused_honestly() {
    let install = Install::start(Script::new(&[REFUSAL, REFUSAL])).await;
    let (status, body) = install.chat(ask("HTML 파일 만들어줘")).await;

    assert_eq!(status, 400, "{body}");
    assert_eq!(body["detail"], "파일 내용을 만들지 못했습니다.");
    assert!(
        !install.exists("generated_page.html"),
        "a refusal must never become a scaffold on disk — `repair_file_content` \
         would happily have written one"
    );
    let attempts = body["attempts"].as_array().expect("the honest trail");
    assert_eq!(attempts.len(), 2);
    assert_eq!(attempts[0]["outcome"], "unusable");
    assert_eq!(install.script.asked(), 2, "asked twice, then stopped");
}

#[tokio::test]
async fn the_retry_is_what_gets_written_when_the_first_answer_was_not_a_file() {
    let install = Install::start(Script::new(&[REFUSAL, CLEAN_PAGE])).await;
    let (status, body) = install.chat(ask("HTML 파일 만들어줘")).await;

    assert_eq!(status, 200, "{body}");
    assert_eq!(install.read("generated_page.html"), CLEAN_PAGE);
    assert_eq!(body["generation"]["repaired"], false);
    let attempts = body["generation"]["attempts"].as_array().expect("attempts");
    assert_eq!(attempts[0]["outcome"], "unusable");
    assert_eq!(attempts[1]["outcome"], "clean");
}

#[tokio::test]
async fn a_multi_file_project_writes_three_and_names_what_it_deferred() {
    let package = "{\n  \"name\": \"todo-app\",\n  \"private\": true\n}";
    let entry = "import { createRoot } from \"react-dom/client\";\nimport App from \"./App.jsx\";\ncreateRoot(document.getElementById(\"root\")).render(<App />);";
    let install = Install::start(Script::new(&[package, CLEAN_PAGE, entry])).await;
    let (status, body) = install.chat(ask("React 로 todo 웹페이지 만들어줘")).await;

    assert_eq!(status, 200, "{body}");
    let created: Vec<&str> = body["created_files"]
        .as_array()
        .expect("files")
        .iter()
        .filter_map(|file| file["path"].as_str())
        .collect();
    assert_eq!(created, ["package.json", "index.html", "src/main.jsx"]);
    assert_eq!(install.read("package.json"), package);
    assert_eq!(install.read("src/main.jsx"), entry);
    assert_eq!(
        install.script.asked(),
        3,
        "three files, three asks — never in parallel, never a fourth"
    );
    let answer = body["response"].as_str().unwrap_or_default();
    assert!(
        answer.contains("src/App.jsx"),
        "the deferred files are named: {answer}"
    );
    assert!(answer.contains("src/App.css"), "{answer}");
    assert!(answer.contains("이어서 요청해 주세요"), "{answer}");
    assert_eq!(body["final_state"], "DONE", "nothing failed, only deferred");
    assert_eq!(body["brain_ingest"].as_array().map(Vec::len), Some(3));
    assert_eq!(body["brain_ingest"][1]["path"], "index.html");
}

#[tokio::test]
async fn a_project_file_the_model_refuses_is_reported_not_hidden() {
    let install = Install::start(Script::new(&[
        CLEAN_PAGE,
        "body { color: rebeccapurple; }",
        REFUSAL,
        REFUSAL,
    ]))
    .await;
    let (status, body) = install
        .chat(ask("html css js 로 간단한 웹페이지 만들어줘"))
        .await;

    assert_eq!(status, 200, "{body}");
    assert!(install.exists("index.html") && install.exists("style.css"));
    assert!(!install.exists("app.js"), "nothing was invented for it");
    assert_eq!(
        body["final_state"], "NEEDS_REVIEW",
        "a missing file the user asked for must not render as a clean success"
    );
    assert!(body["response"]
        .as_str()
        .unwrap_or_default()
        .contains("app.js"));
}

#[tokio::test]
async fn the_inline_path_writes_the_users_bytes_and_reports_their_verdict() {
    let install = Install::start(Script::new(&[])).await;
    let (status, body) = install
        .chat(ask("fixture-note.md 파일 만들어줘. 내용: Hello Lattice"))
        .await;

    assert_eq!(status, 200, "{body}");
    assert_eq!(install.read("fixture-note.md"), "Hello Lattice");
    assert_eq!(body["artifacts"][0]["valid"], true);
    assert_eq!(body["artifacts"][0]["repaired"], false);
    assert_eq!(body["action_route"], "direct_write_file");
    assert!(
        body.get("generation").is_none(),
        "nothing was generated, so the reply claims no generation"
    );
    assert_eq!(install.script.asked(), 0, "the model was never consulted");

    let (status, body) = install
        .chat(ask("page.html 파일 만들어줘. 내용: 나중에 채울게요"))
        .await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(install.read("page.html"), "나중에 채울게요");
    assert_eq!(
        body["artifacts"][0]["valid"], false,
        "the artifact reports the verdict instead of asserting `true`"
    );
    assert_eq!(body["artifacts"][0]["repaired"], false);
}

#[tokio::test]
async fn a_docx_is_a_real_render_and_never_prose_under_a_docx_name() {
    let install = Install::start(Script::new(&[])).await;
    let (status, body) = install
        .chat(ask(
            "fixture-report.docx 파일 만들어줘. 내용: 리트리벌 가중치 정리",
        ))
        .await;

    assert_eq!(status, 200, "{body}");
    let bytes = std::fs::read(install.agent_root.join("fixture-report.docx")).expect("document");
    assert_eq!(
        bytes,
        lattice_render::render_docx("", "리트리벌 가중치 정리", &[]).expect("native document")
    );
    assert!(install.script.rendered().is_empty());
    assert_eq!(body["created_files"][0]["action"], "create_docx");
    assert_eq!(body["artifacts"][0]["previewable"], false);
    assert_eq!(body["artifacts"][0]["valid"], true);
    assert_eq!(body["artifacts"][0]["bytes"], bytes.len());
    assert_eq!(body["brain_ingest"]["status"], "ok");
}

#[tokio::test]
async fn a_generated_pdf_is_typeset_from_the_model_authored_text() {
    let install = Install::start(Script::new(&["첫 문단.\n\n둘째 문단."])).await;
    let (status, body) = install.chat(ask("report.pdf 파일 만들어줘")).await;

    assert_eq!(status, 200, "{body}");
    let bytes = std::fs::read(install.agent_root.join("report.pdf")).expect("PDF");
    assert_eq!(
        bytes,
        lattice_render::render_pdf("", "첫 문단.\n\n둘째 문단.").expect("native PDF")
    );
    assert!(install.script.rendered().is_empty());
    assert_eq!(body["created_files"][0]["action"], "create_pdf");
    assert_eq!(install.script.asked(), 1);
    let system = install.script.prompts()[0]["context"]
        .as_str()
        .unwrap_or_default()
        .to_string();
    assert!(
        system.contains(lattice_chat::filegen::prompts::DOCUMENT),
        "{system}"
    );
}

#[tokio::test]
async fn document_rendering_does_not_require_a_worker_builder() {
    let install = Install::start(Script::new(&[]).without_a_document_builder()).await;
    let (status, body) = install
        .chat(ask("report.docx 파일 만들어줘. 내용: 분기 요약"))
        .await;

    assert_eq!(status, 200, "{body}");
    assert!(install.exists("report.docx"));
    assert!(install.script.rendered().is_empty());
}

#[tokio::test]
async fn native_office_generation_uses_model_authored_cells_and_slides() {
    let install = Install::start(Script::new(&[
        r#"[["Month","Sales"],["January",100],["February",200]]"#,
        r#"[{"title":"Results","bullets":["Growth"]}]"#,
    ]))
    .await;
    let (status, body) = install.chat(ask("sales.xlsx 파일 만들어줘")).await;

    assert_eq!(status, 200, "{body}");
    assert_eq!(body["created_files"][0]["action"], "create_xlsx");
    let workbook = std::fs::read(install.agent_root.join("sales.xlsx")).expect("workbook");
    assert!(workbook.starts_with(b"PK\x03\x04"));

    let response = install
        .send(json!({"message": "deck.pptx 파일 만들어줘", "stream": true}))
        .await;
    assert_eq!(response.status(), StatusCode::OK);
    assert!(response.headers()["content-type"]
        .to_str()
        .unwrap()
        .starts_with("text/event-stream"));
    assert!(response
        .text()
        .await
        .expect("slides stream")
        .contains("[DONE]"));
    let deck = std::fs::read(install.agent_root.join("deck.pptx")).expect("deck");
    assert!(deck.starts_with(b"PK\x03\x04"));
    assert!(install.script.rendered().is_empty());
}

#[tokio::test]
async fn a_streaming_generation_announces_the_file_before_the_model_answers() {
    let install =
        Install::start(Script::new(&[CLEAN_PAGE]).slow(Duration::from_millis(1_500))).await;
    let mut response = install
        .send(json!({"message": "HTML 파일 만들어줘", "stream": true}))
        .await;
    assert_eq!(response.status(), StatusCode::OK);
    assert!(response
        .headers()
        .get("content-type")
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default()
        .starts_with("text/event-stream"));
    assert_eq!(response.headers()["x-model"], "demo");

    let first = tokio::time::timeout(Duration::from_millis(1_000), response.chunk())
        .await
        .expect("the progress frame must not wait for the model")
        .expect("chunk")
        .expect("some bytes");
    let first = String::from_utf8(first.to_vec()).expect("utf8");
    assert_eq!(
        first,
        "data: {\"type\":\"file_generation\",\"path\":\"generated_page.html\",\"status\":\"generating\",\"chunk\":\"\"}\n\n"
    );

    let rest = response.text().await.expect("body");
    assert!(rest.contains("\"status\":\"written\""), "{rest}");
    assert!(rest.contains("\"action_route\":\"chat_file_generation\""));
    assert!(rest.contains("\"repaired\":false"));
    assert!(rest.trim_end().ends_with("data: [DONE]"), "{rest}");
    assert_eq!(install.read("generated_page.html"), CLEAN_PAGE);

    let stream = format!("{first}{rest}");
    let frames: Vec<&str> = stream
        .split("\n\n")
        .filter_map(|frame| frame.trim().strip_prefix("data: "))
        .filter(|payload| *payload != "[DONE]")
        .collect();
    assert_eq!(
        frames.len(),
        4,
        "progress ×2, then the payload's two: {stream}"
    );
    for payload in frames {
        let parsed: Value = serde_json::from_str(payload).expect("every frame is JSON");
        assert!(
            parsed.get("chunk").and_then(Value::as_str).is_some(),
            "frame without a chunk key: {payload}"
        );
    }
}

#[tokio::test]
async fn a_streaming_refusal_is_still_a_stream_that_ends_with_the_sentinel() {
    let install = Install::start(Script::new(&[REFUSAL, REFUSAL])).await;
    let response = install
        .send(json!({"message": "HTML 파일 만들어줘", "stream": true}))
        .await;
    assert_eq!(
        response.status(),
        StatusCode::OK,
        "the stream was already committed when the model refused"
    );
    let body = response.text().await.expect("body");
    assert!(body.contains("\"status\":\"generating\""));
    assert!(body.contains("\"status\":\"failed\""));
    assert!(body.contains("\"error\":\"file_generation_failed\""));
    assert!(body.trim_end().ends_with("data: [DONE]"), "{body}");
    assert!(!install.exists("generated_page.html"));
}

#[tokio::test]
async fn the_never_overwrite_rule_still_holds_for_a_generated_file() {
    let install = Install::start(Script::new(&[CLEAN_PAGE, CLEAN_PAGE])).await;
    let (status, _) = install.chat(ask("HTML 파일 만들어줘")).await;
    assert_eq!(status, 200);
    let (status, body) = install.chat(ask("HTML 파일 만들어줘")).await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["created_files"][0]["path"], "generated_page_2.html");
    assert!(body["response"]
        .as_str()
        .unwrap_or_default()
        .contains("새 이름으로 저장했습니다"));
    assert!(install.exists("generated_page.html") && install.exists("generated_page_2.html"));
}

const REPORT: &str = "분기 보고서 작성해줘";

#[tokio::test]
async fn round_two_document_failure_returns_partial_response_and_records_the_error() {
    for text in ["", "PARTIAL REPORT"] {
        let install = Install::start(Script::new(&[text]).failing(&[1])).await;
        let (status, answer) = install.chat(ask(REPORT)).await;
        assert_eq!(status, 502, "{answer}");
        assert_eq!(answer["response"], text);
        assert_eq!(answer["error"], "generation failed");
        assert_eq!(answer["detail"], answer["error"]);
        assert!(answer["trace_id"].is_string());
        assert_eq!(install.script.prompts()[0]["mode"], "document");
        let logged = install.last_answer();
        assert!(
            logged.contains(text) && logged.ends_with("[stream_error] generation failed"),
            "{logged}"
        );
    }
}

async fn check_last_draft(stream: bool) {
    let script = Script::new(&["GOODDRAFT", "BROKENDRAFT", "REVISED"]).failing(&[2]);
    let install = Install::start(script).await;
    assert_eq!(install.chat(ask(REPORT)).await.0, 200);
    let mut request = ask(REPORT);
    request["stream"] = json!(stream);
    let (status, response) = install.chat(request).await;
    let logged = install.last_answer();
    assert!(
        logged.contains("BROKENDRAFT") && logged.ends_with("[stream_error] generation failed"),
        "{logged}"
    );
    assert_eq!(install.chat(ask(REPORT)).await.0, 200);
    let prompts = install.script.prompts();
    let context = prompts[2]["context"].as_str().unwrap();
    assert!(
        !context.contains("BROKENDRAFT") && !context.contains("[stream_error]"),
        "{context}"
    );
    assert!(context.contains("GOODDRAFT"), "{context}");
    assert_eq!(status, if stream { 200 } else { 502 });
    assert!(response.to_string().contains("generation failed"));
}

#[tokio::test]
async fn round_two_stream_failure_preserves_the_previous_document() {
    check_last_draft(true).await;
}

#[tokio::test]
async fn round_two_json_failure_preserves_the_previous_document() {
    check_last_draft(false).await;
}

#[tokio::test]
async fn round_two_interrupted_markdown_is_never_saved() {
    let script = Script::new(&["# Half a note", "Another fragment"]).failing(&[1, 2]);
    let install = Install::start(script).await;
    let (status, answer) = install.chat(ask("note.md 파일 만들어줘")).await;
    assert_eq!(status, 400, "{answer}");
    assert!(!install.exists("note.md"));
    assert_eq!(install.script.asked(), 2);
    assert_eq!(answer["attempts"][0]["outcome"], "unusable");
    assert_eq!(answer["attempts"][1]["outcome"], "unusable");
}

#[tokio::test]
async fn round_two_retry_writes_only_the_completed_markdown() {
    let script = Script::new(&["# Half a note", "# Complete note"]).failing(&[1]);
    let install = Install::start(script).await;
    let (status, answer) = install.chat(ask("note.md 파일 만들어줘")).await;
    assert_eq!(status, 200, "{answer}");
    assert_eq!(install.read("note.md"), "# Complete note");
    assert_eq!(install.script.asked(), 2);
    assert_eq!(answer["generation"]["attempts"][0]["outcome"], "unusable");
}

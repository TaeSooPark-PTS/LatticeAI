use std::collections::HashMap;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::extract::{Json, Path as AxumPath};
use axum::http::StatusCode;
use axum::response::Response;
use axum::routing::{get, post};
use axum::Router;
use base64::Engine;
use lattice_auth::{AuthConfig, AuthState, Clock, WorkspaceResolver};
use lattice_base::pyjson::OrderedMap;
use lattice_chat::intents::scoped_file_id;
use lattice_chat::{router, ChatConfig, ChatState, ChatWorker};
use lattice_egress::text_models::{FnEmbedder, FnReranker, TextModels};
use rusqlite::Connection;
use serde_json::{json, Value};

fn fixture() -> Value {
    let path: PathBuf = [
        env!("CARGO_MANIFEST_DIR"),
        "..",
        "fixtures",
        "http",
        "chat.json",
    ]
    .iter()
    .collect();
    serde_json::from_str(&std::fs::read_to_string(&path).expect("fixture")).expect("json")
}

fn cases() -> Vec<Value> {
    fixture()["cases"].as_array().cloned().unwrap_or_default()
}

fn matches_token(expected: &Value, got: &Value) -> bool {
    match expected {
        Value::String(token) if token == "@any" => true,
        Value::String(token) if token == "@ts" => got.as_str().is_some(),
        Value::String(token) if token == "@uuid" => got.as_str().is_some(),
        Value::String(token) if token.starts_with('@') => true,
        Value::Object(exp) => {
            let Some(got_obj) = got.as_object() else {
                return false;
            };
            exp.iter().all(|(key, value)| {
                got_obj
                    .get(key)
                    .is_some_and(|got| matches_token(value, got))
            })
        }
        Value::Array(exp) => {
            let Some(got_arr) = got.as_array() else {
                return false;
            };
            exp.len() == got_arr.len()
                && exp
                    .iter()
                    .zip(got_arr.iter())
                    .all(|(expected, got)| matches_token(expected, got))
        }
        other => other == got,
    }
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

fn seed_schema(dir: &Path) {
    let conn = Connection::open(dir.join("knowledge_graph.sqlite")).expect("sqlite");
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS conversation_messages (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            message_hash TEXT NOT NULL UNIQUE,
            conversation_id TEXT, role TEXT NOT NULL, content TEXT NOT NULL,
            user_email TEXT, user_nickname TEXT, source TEXT,
            timestamp TEXT NOT NULL, metadata_json TEXT NOT NULL DEFAULT '{}',
            workspace_id TEXT, organization_id TEXT
         );",
    )
    .expect("schema");
}

#[derive(Clone, Default)]
struct SeamLog {
    paths: Arc<Mutex<Vec<String>>>,
}

impl SeamLog {
    fn hit(&self, path: &str) {
        self.paths.lock().unwrap().push(path.to_string());
    }

    fn count(&self, path: &str) -> usize {
        self.paths
            .lock()
            .unwrap()
            .iter()
            .filter(|seen| *seen == path)
            .count()
    }
}

fn native_document_id(document: &[u8]) -> String {
    use lattice_base::runtime::sha256_bytes;
    use lattice_graph_store::graph_write::pyaux::scoped_hash_id;
    scoped_hash_id("file", &sha256_bytes(document), Some("personal"))
}

fn rendered_document(request: &Value) -> String {
    format!(
        "DOCX::{}",
        request.get("body").and_then(Value::as_str).unwrap_or("")
    )
}

fn fixture_models(seams: SeamLog) -> TextModels {
    let model = lattice_base::embeddings::LocalEmbeddingModel::from_env();
    let embed_log = seams.clone();
    let embedder = FnEmbedder::new(
        "hash",
        model.model_id().to_string(),
        model.dim(),
        Arc::new(move |texts: Vec<String>, _purpose| {
            embed_log.hit("native:embed");
            let model = model.clone();
            Box::pin(async move { Ok(texts.iter().map(|text| model.embed(text)).collect()) })
        }),
    );
    let reranker = FnReranker::new(
        "cross-encoder:fixture",
        Arc::new(move |_query, documents: Vec<String>| {
            seams.hit("native:rerank");
            Box::pin(async move {
                Ok(documents
                    .iter()
                    .map(|doc| if doc.contains("Rollback") { 0.9 } else { 0.1 })
                    .collect())
            })
        }),
    );
    TextModels::fixed(Some(Arc::new(embedder)), Some(Arc::new(reranker)))
        .with_configured_embedding(false)
}

async fn spawn_fake_worker(
    loaded: Vec<String>,
    current: Option<String>,
    seams: SeamLog,
    stream_frames: Vec<String>,
) -> String {
    let models = json!({"loaded": loaded, "current": current});
    let app = Router::new()
        .route(
            "/models",
            get(move || {
                let models = models.clone();
                async move { axum::Json(models) }
            }),
        )
        .route(
            "/worker/chat/record-turn",
            post({
                let seams = seams.clone();
                move |Json(_body): Json<Value>| {
                    let seams = seams.clone();
                    async move {
                        seams.hit("/worker/chat/record-turn");
                        axum::Json(json!({"stored": true, "item": null, "ingested": null}))
                    }
                }
            }),
        )
        .route(
            "/worker/sysinfo",
            axum::routing::get(|| async {
                axum::Json(json!({"capabilities": {"llm_extraction_ready": true}}))
            }),
        )
        .route(
            "/worker/extract",
            post({
                let seams = seams.clone();
                move |Json(_body): Json<Value>| {
                    let seams = seams.clone();
                    async move {
                        seams.hit("/worker/extract");
                        axum::Json(json!({
                            "concepts": [{"text": "Lattice", "node_type": "Concept"}],
                            "triples": [],
                            "semantic": [],
                        }))
                    }
                }
            }),
        )
        .route(
            "/knowledge-graph/ingest",
            post({
                let seams = seams.clone();
                move |Json(body): Json<Value>| {
                    let seams = seams.clone();
                    async move {
                        seams.hit("/knowledge-graph/ingest");
                        let text = body.get("text").and_then(Value::as_str).unwrap_or("");
                        let workspace = body.get("workspace_id").and_then(Value::as_str);
                        axum::Json(json!({
                            "status": "ok",
                            "node_id": scoped_file_id(text, workspace),
                            "chunk_count": 0,
                            "duplicate": false,
                        }))
                    }
                }
            }),
        )
        .route(
            "/worker/graph/mutate",
            post(|Json(body): Json<Value>| async move {
                axum::Json(json!({"op": body.get("op"), "result": {"status": "ok"}}))
            }),
        )
        .route(
            "/worker/render/{kind}",
            post({
                let seams = seams.clone();
                move |AxumPath(kind): AxumPath<String>, Json(body): Json<Value>| {
                    let seams = seams.clone();
                    async move {
                        seams.hit(&format!("/worker/render/{kind}"));
                        let document = rendered_document(&body);
                        axum::Json(json!({
                            "content_b64": base64::engine::general_purpose::STANDARD
                                .encode(document.as_bytes()),
                            "bytes": document.len(),
                        }))
                    }
                }
            }),
        )
        .route(
            "/worker/llm/stream",
            post({
                let stream_frames = stream_frames.clone();
                let seams = seams.clone();
                move |_body: axum::body::Bytes| {
                    let stream_frames = stream_frames.clone();
                    let seams = seams.clone();
                    async move {
                        seams.hit("/worker/llm/stream");
                        let mut body = String::new();
                        for frame in &stream_frames {
                            body.push_str(frame);
                        }
                        if !body.contains("[DONE]") {
                            body.push_str("data: [DONE]\n\n");
                        }
                        Response::builder()
                            .status(StatusCode::OK)
                            .header("content-type", "text/event-stream")
                            .body(axum::body::Body::from(body))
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
    auth: Arc<AuthState>,
    seams: SeamLog,
    graph_db: PathBuf,
    agent_root: PathBuf,
    _data: tempfile::TempDir,
    _agent: tempfile::TempDir,
    _handle: tokio::task::JoinHandle<()>,
    _worker: String,
}

impl Install {
    async fn start(loaded: Vec<String>, current: Option<String>, frames: Vec<String>) -> Self {
        let data = tempfile::tempdir().expect("data");
        let agent = tempfile::tempdir().expect("agent");
        seed_users(data.path());
        seed_schema(data.path());

        let mut env = HashMap::new();
        env.insert("LATTICEAI_REQUIRE_AUTH".into(), "1".into());
        env.insert("LATTICEAI_HOST".into(), "127.0.0.1".into());
        env.insert("LATTICEAI_PORT".into(), "4825".into());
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

        let seams = SeamLog::default();
        let worker_origin = spawn_fake_worker(loaded, current, seams.clone(), frames).await;
        let worker = ChatWorker::new(&worker_origin).expect("worker");
        let graph_db = data.path().join("knowledge_graph.sqlite");
        let chat_config = ChatConfig {
            data_dir: data.path().to_path_buf(),
            graph_db: Some(graph_db.clone()),
            agent_root: agent.path().to_path_buf(),
            ..ChatConfig::default()
        };
        let store = Arc::new(lattice_base::store::Store::open(&graph_db).expect("store"));
        let graph = lattice_graph_store::graph_write::GraphWriter::open(
            store,
            data.path().join("knowledge_graph_blobs"),
        )
        .expect("graph writer");
        let state = ChatState::new(Arc::clone(&auth), chat_config)
            .with_worker(worker)
            .with_text_models(fixture_models(seams.clone()))
            .with_graph(graph)
            .with_workspace(Arc::new(Personal));
        let app = router(state);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind");
        let addr: SocketAddr = listener.local_addr().expect("addr");
        let handle = tokio::spawn(async move {
            let _ = axum::serve(
                listener,
                app.into_make_service_with_connect_info::<SocketAddr>(),
            )
            .await;
        });
        Self {
            origin: format!("http://{addr}"),
            token,
            auth,
            seams,
            graph_db,
            agent_root: agent.path().to_path_buf(),
            _data: data,
            _agent: agent,
            _handle: handle,
            _worker: worker_origin,
        }
    }

    fn assert_docx_deviation(&self, got: &Value) {
        let document =
            std::fs::read(self.agent_root.join("fixture-report.docx")).expect("document");
        let expected =
            lattice_render::render_docx("", "리트리벌 가중치 정리", &[]).expect("native document");
        assert_eq!(document, expected);
        assert_eq!(got["status"], "ok");
        assert_eq!(got["response"], "fixture-report.docx 파일을 만들었습니다.");
        assert_eq!(got["created_files"][0]["path"], "fixture-report.docx");
        assert_eq!(
            got["created_files"][0]["action"], "create_docx",
            "the step is a document render now, not a text write"
        );
        assert_eq!(got["created_files"][0]["bytes"], document.len());
        assert_eq!(got["artifacts"][0]["previewable"], false);
        assert_eq!(got["artifacts"][0]["valid"], true);
        assert_eq!(got["artifacts"][0]["repaired"], false);
        assert_eq!(self.seams.count("/worker/render/docx"), 0);
        assert_eq!(
            got["brain_ingest"]["node_id"],
            json!(native_document_id(&document))
        );
        assert_ne!(
            got["brain_ingest"]["node_id"], "file:9f033e8b2619a947d73cfadd",
            "that id is the hash of the prose the capture wrote"
        );
    }

    async fn replay(&self, case: &Value) {
        let name = case["name"].as_str().unwrap_or("?");
        if name == "chat_get_redirect" || case["family"].as_str() == Some("chat_agent_http") {
            return;
        }
        if name == "rate_limited_429" {
            while self
                .auth
                .enforce_rate_limit("owner@fixture.local", "chat")
                .is_ok()
            {}
        }
        let method = case["method"].as_str().expect("method");
        let path = case["path"].as_str().expect("path");
        let mut url = format!("{}{}", self.origin, path);
        if let Some(query) = case["query"].as_object() {
            if !query.is_empty() {
                let parts: Vec<String> = query
                    .iter()
                    .map(|(key, value)| {
                        let raw = match value {
                            Value::String(text) => text.clone(),
                            other => other.to_string().trim_matches('"').to_string(),
                        };
                        format!("{key}={raw}")
                    })
                    .collect();
                url.push('?');
                url.push_str(&parts.join("&"));
            }
        }
        let client = lattice_egress::http_client::HttpClientSpec::new(
            lattice_egress::http_client::HttpPurpose::LocalService,
        )
        .bypass_proxy()
        .refuse_redirects()
        .timeout(Duration::from_secs(20))
        .build()
        .expect("client");
        let mut builder = client.request(
            lattice_egress::Method::from_bytes(method.as_bytes()).expect("method"),
            &url,
        );
        if let Some(headers) = case["request_headers"].as_object() {
            for (header, value) in headers {
                let text = value
                    .as_str()
                    .unwrap_or_default()
                    .replace("@session", &self.token);
                builder = builder.header(header.as_str(), text);
            }
        }
        if let Some(body) = case.get("request_body") {
            if !body.is_null() {
                builder = builder
                    .header("content-type", "application/json")
                    .body(serde_json::to_string(body).expect("body"));
            }
        }
        let response = builder.send().await.expect(name);
        let status = response.status().as_u16();
        let content_type = response
            .headers()
            .get("content-type")
            .and_then(|value| value.to_str().ok())
            .unwrap_or("")
            .to_string();
        let body = response.text().await.expect("text");
        assert_eq!(
            status,
            case["status"].as_u64().unwrap() as u16,
            "{name} status"
        );
        if let Some(expected_ct) = case["response_headers"]
            .as_object()
            .and_then(|headers| headers.get("content-type"))
            .and_then(Value::as_str)
        {
            assert!(
                content_type.starts_with(expected_ct) || content_type.contains("application/json"),
                "{name} content-type {content_type} vs {expected_ct}"
            );
        }
        if let Some(expected) = case.get("response_body") {
            if expected.is_null() {
                return;
            }
            let got: Value = serde_json::from_str(&body).unwrap_or(Value::String(body.clone()));
            if name == "file_intent_docx_artifact" {
                self.assert_docx_deviation(&got);
                return;
            }
            if name == "rate_limited_429" {
                let detail = got.get("detail").and_then(Value::as_str).unwrap_or("");
                assert!(
                    detail.starts_with("Rate limit exceeded for chat"),
                    "{name} detail: {detail}"
                );
                return;
            }
            assert!(
                matches_token(expected, &got),
                "{name} body mismatch\nexpected: {}\ngot:      {}",
                serde_json::to_string_pretty(expected).unwrap_or_default(),
                serde_json::to_string_pretty(&got).unwrap_or_default()
            );
        }
    }
}

#[tokio::test]
async fn replay_chat_and_history_fixtures() {
    let install = Install::start(Vec::new(), None, Vec::new()).await;
    for case in cases() {
        install.replay(&case).await;
    }

    assert_eq!(
        install.seams.count("/knowledge-graph/ingest"),
        0,
        "generated-file ingest is native — a request here means chat is posting \
         into a route the worker stopped serving in v11.6.0"
    );
    let conn = Connection::open(&install.graph_db).expect("db");
    let mut statement = conn
        .prepare("SELECT id, title FROM nodes WHERE type = 'Document' ORDER BY id")
        .expect("select");
    let documents: Vec<(String, String)> = statement
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
        .expect("rows")
        .filter_map(Result::ok)
        .collect();
    let ids: Vec<&str> = documents.iter().map(|(id, _)| id.as_str()).collect();
    let document = std::fs::read(install.agent_root.join("fixture-report.docx")).expect("document");
    assert!(
        ids.contains(&"file:fce1110ff985bba9cad1f594")
            && ids.contains(&native_document_id(&document).as_str()),
        "both fixture-generated files are Document nodes in the Brain — the \
         second one under the hash of the *document* now, because that is what \
         is on disk (see `assert_docx_deviation`): {documents:?}"
    );
    let titles: Vec<&str> = documents.iter().map(|(_, title)| title.as_str()).collect();
    assert!(titles.contains(&"fixture-note.md"), "{documents:?}");
    let summary: String = conn
        .query_row(
            "SELECT summary FROM nodes WHERE id = 'file:fce1110ff985bba9cad1f594'",
            [],
            |row| row.get(0),
        )
        .expect("summary");
    assert_eq!(summary, "Hello Lattice");
    let provenance: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM ingestion_provenance WHERE source_type = 'file'",
            [],
            |row| row.get(0),
        )
        .expect("provenance");
    assert_eq!(
        provenance, 2,
        "every generated file records where it came from"
    );
}

#[tokio::test]
async fn with_model_stream_passthrough_records_then_dones() {
    let frames = vec![
        "data: {\"text\":\"Hel\"}\n\n".to_string(),
        "data: {\"text\":\"lo\"}\n\n".to_string(),
        "data: [DONE]\n\n".to_string(),
    ];
    let data = tempfile::tempdir().expect("data");
    let agent = tempfile::tempdir().expect("agent");
    seed_users(data.path());
    seed_schema(data.path());
    let mut env = HashMap::new();
    env.insert("LATTICEAI_REQUIRE_AUTH".into(), "1".into());
    env.insert("LATTICEAI_HOST".into(), "127.0.0.1".into());
    env.insert("LATTICEAI_PORT".into(), "4825".into());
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
    let seams = SeamLog::default();
    let worker_origin = spawn_fake_worker(
        vec!["demo".into()],
        Some("demo".into()),
        seams.clone(),
        frames,
    )
    .await;
    let worker = ChatWorker::new(&worker_origin).expect("worker");
    let chat_config = ChatConfig {
        data_dir: data.path().to_path_buf(),
        graph_db: Some(data.path().join("knowledge_graph.sqlite")),
        agent_root: agent.path().to_path_buf(),
        ..ChatConfig::default()
    };
    let store = Arc::new(
        lattice_base::store::Store::open(&data.path().join("knowledge_graph.sqlite"))
            .expect("store"),
    );
    let graph = lattice_graph_store::graph_write::GraphWriter::open(
        store,
        data.path().join("knowledge_graph_blobs"),
    )
    .expect("graph writer");
    let state = ChatState::new(auth, chat_config)
        .with_worker(worker)
        .with_text_models(fixture_models(seams.clone()))
        .with_graph(graph)
        .with_workspace(Arc::new(Personal));
    let app = router(state);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind");
    let addr = listener.local_addr().expect("addr");
    tokio::spawn(async move {
        let _ = axum::serve(
            listener,
            app.into_make_service_with_connect_info::<SocketAddr>(),
        )
        .await;
    });
    let client = lattice_egress::http_client::HttpClientSpec::new(
        lattice_egress::http_client::HttpPurpose::LocalService,
    )
    .bypass_proxy()
    .timeout(Duration::from_secs(20))
    .build()
    .expect("client");
    let response = client
        .post(format!("http://{addr}/chat"))
        .header("cookie", format!("session_token={token}"))
        .header("content-type", "application/json")
        .body(r#"{"message":"hi","stream":true,"model":"demo"}"#)
        .send()
        .await
        .expect("chat");
    assert_eq!(response.status(), StatusCode::OK);
    assert!(response
        .headers()
        .get("content-type")
        .and_then(|value| value.to_str().ok())
        .unwrap_or("")
        .starts_with("text/event-stream"));
    let body = response.text().await.expect("body");
    assert!(
        body.contains("\"chunk\":\"Hello\""),
        "a workspace turn publishes whole claims: {body}"
    );
    assert!(
        body.trim_end().ends_with("data: [DONE]"),
        "stream must end with the sentinel: {body}"
    );
    assert_eq!(
        seams.count("/worker/chat/record-turn"),
        0,
        "the history chain is native — chat must not call the record-turn seam"
    );
    assert_eq!(
        seams.count("/worker/llm/stream"),
        1,
        "tokens still come from the worker"
    );
    assert!(
        seams.count("native:embed") >= 1,
        "the turn embeds through the native embedding model"
    );
    assert_eq!(
        seams.count("/worker/extract"),
        2,
        "extract is called once per ingested turn (user + assistant)"
    );

    struct StoredRow {
        role: String,
        content: String,
        user_email: String,
        user_nickname: String,
        source: String,
        workspace_id: String,
        metadata_json: String,
        hash_length: i64,
    }
    let conn = Connection::open(data.path().join("knowledge_graph.sqlite")).expect("db");
    let mut statement = conn
        .prepare(
            "SELECT role, content, user_email, user_nickname, source, workspace_id,
                    metadata_json, length(message_hash)
             FROM conversation_messages ORDER BY id",
        )
        .expect("select");
    let rows: Vec<StoredRow> = statement
        .query_map([], |row| {
            Ok(StoredRow {
                role: row.get(0)?,
                content: row.get(1)?,
                user_email: row.get(2)?,
                user_nickname: row.get(3)?,
                source: row.get(4)?,
                workspace_id: row.get(5)?,
                metadata_json: row.get(6)?,
                hash_length: row.get(7)?,
            })
        })
        .expect("rows")
        .filter_map(Result::ok)
        .collect();
    assert_eq!(
        rows.iter().map(|row| row.role.as_str()).collect::<Vec<_>>(),
        ["user", "assistant"],
        "user then assistant, after the tokens"
    );
    assert_eq!(rows[0].content, "hi");
    assert_eq!(rows[1].content, "Hello");
    assert_eq!(rows[0].user_email, "owner@fixture.local");
    assert_eq!(rows[0].user_nickname, "owner");
    assert_eq!(rows[0].source, "web");
    assert_eq!(rows[0].workspace_id, "personal");
    assert_eq!(rows[0].metadata_json, "{}");
    assert_eq!(
        rows[0].hash_length, 64,
        "message_hash is a full sha256 hex digest"
    );

    let messages: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM nodes WHERE type IN ('Message', 'AIResponse')",
            [],
            |row| row.get(0),
        )
        .expect("nodes");
    assert_eq!(messages, 2, "one node per turn");
    let vectors: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM vector_embeddings WHERE item_type='node'",
            [],
            |row| row.get(0),
        )
        .expect("vectors");
    assert!(vectors >= 2, "the turn's vectors were written natively");
    let provenance: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM ingestion_provenance WHERE source_type='chat_message'",
            [],
            |row| row.get(0),
        )
        .expect("provenance");
    assert_eq!(provenance, 2, "every ingest records where it came from");

    let audit: Value = serde_json::from_str(
        &std::fs::read_to_string(data.path().join("audit_log.json")).expect("audit log"),
    )
    .expect("audit json");
    let chat_rows: Vec<&Value> = audit
        .as_array()
        .expect("array")
        .iter()
        .filter(|row| row["event_type"] == "chat_message")
        .collect();
    assert_eq!(chat_rows.len(), 2);
    assert_eq!(chat_rows[0]["role"], "user");
    assert_eq!(chat_rows[0]["content_chars"], 2);
    assert_eq!(chat_rows[0]["sensitivity"], "none");
    assert!(
        chat_rows[0]["event_id"]
            .as_str()
            .unwrap_or_default()
            .starts_with("audit-"),
        "the event id is R2's, not a second format"
    );
}

#[tokio::test]
async fn a_model_turn_reranks_its_knowledge_through_the_native_reranker() {
    let install = Install::start(
        vec!["demo".into()],
        Some("demo".into()),
        vec!["data: {\"text\":\"ok\"}\n\n".to_string()],
    )
    .await;
    let mut conn = Connection::open(&install.graph_db).expect("db");
    lattice_graph_store::register_graph_writer_functions(&mut conn).expect("writer functions");
    for (id, title, summary) in [
        (
            "phx-1",
            "Phoenix launch plan",
            "Phoenix launch checklist and owners",
        ),
        (
            "phx-2",
            "Phoenix Rollback",
            "Phoenix launch rollback procedure",
        ),
    ] {
        conn.execute(
            "INSERT INTO nodes(id, type, title, summary, metadata_json, raw_json, created_at, updated_at) \
             VALUES (?1, 'Document', ?2, ?3, '{}', '{}', '2026-08-01T00:00:00', '2026-08-01T00:00:00')",
            rusqlite::params![id, title, summary],
        )
        .expect("node");
        conn.execute(
            "INSERT INTO nodes_v2(id, type, legacy_type, label, summary, attrs, workspace_id, created_at, updated_at) \
             VALUES (?1, 'Document', 'Document', ?2, ?3, '{}', 'personal', '2026-08-01T00:00:00', '2026-08-01T00:00:00')",
            rusqlite::params![id, title, summary],
        )
        .expect("node v2");
    }
    drop(conn);
    let client = lattice_egress::http_client::HttpClientSpec::new(
        lattice_egress::http_client::HttpPurpose::LocalService,
    )
    .bypass_proxy()
    .timeout(Duration::from_secs(20))
    .build()
    .expect("client");
    let response = client
        .post(format!("{}/chat", install.origin))
        .header("cookie", format!("session_token={}", install.token))
        .header("content-type", "application/json")
        .body(r#"{"message":"phoenix launch","stream":true,"model":"demo"}"#)
        .send()
        .await
        .expect("chat");
    assert_eq!(response.status(), StatusCode::OK);
    let _ = response.text().await.expect("body");
    assert_eq!(
        install.seams.count("native:rerank"),
        1,
        "the knowledge candidates are rescored once by the native cross-encoder"
    );
}

#[test]
fn crate_exports_the_router_factory() {
    assert!(!lattice_chat::VERSION.is_empty());
    assert!(lattice_chat::MOUNTED
        .iter()
        .any(|(m, p)| *m == "POST" && *p == "/chat"));
}

#[tokio::test]
async fn failed_completions_include_partial_text_and_trace_in_a_bad_gateway_response() {
    for text in ["", "partial"] {
        let frames = vec![
            format!("data: {}\n\n", json!({"text":text})),
            "data: {\"error\":\"generation failed\"}\n\n".into(),
            "data: [DONE]\n\n".into(),
        ];
        let app = Install::start(vec!["demo".into()], Some("demo".into()), frames).await;
        let response = lattice_egress::http_client::HttpClientSpec::new(
            lattice_egress::http_client::HttpPurpose::LocalService,
        )
        .bypass_proxy()
        .build()
        .unwrap()
        .post(format!("{}/chat", app.origin))
        .bearer_auth(&app.token)
        .header("content-type", "application/json")
        .body(json!({"message":"Hello","model":"demo","stream":false}).to_string())
        .send()
        .await
        .unwrap();
        let code = response.status().as_u16();
        let reply: Value = serde_json::from_str(&response.text().await.unwrap()).unwrap();
        assert_eq!(code, 502, "{reply}");
        assert_eq!(reply["response"], text);
        assert_eq!(reply["error"], "generation failed");
        assert_eq!(reply["detail"], reply["error"]);
        assert!(reply["trace_id"].is_string());
    }
}

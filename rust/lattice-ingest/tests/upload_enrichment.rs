mod documents;

use std::collections::HashMap;
use std::net::SocketAddr;
use std::path::Path;
use std::sync::{Arc, Mutex};

use axum::extract::Json;
use axum::response::IntoResponse;
use axum::routing::post;
use axum::Router;
use lattice_auth::{AuthConfig, AuthState, Clock};
use lattice_base::pyjson::OrderedMap;
use lattice_base::store::{RuntimeConfig, Store};
use lattice_egress::text_models::{FnEmbedder, TextModelError, TextModels};
use lattice_egress::worker::WorkerSeamClient;
use lattice_graph_store::graph_write::GraphWriter;
use lattice_ingest::local_files_api::{self, LocalFilesState};
use serde_json::{json, Value};

fn seed_users(dir: &Path) {
    let email = "owner@lattice.test";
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

#[derive(Clone, Default)]
struct SeamLog {
    inner: Arc<Mutex<Vec<(String, Value)>>>,
}

impl SeamLog {
    fn push(&self, path: &str, body: Value) {
        self.inner
            .lock()
            .expect("log")
            .push((path.to_string(), body));
    }

    fn paths(&self) -> Vec<String> {
        self.inner
            .lock()
            .expect("log")
            .iter()
            .map(|(path, _)| path.clone())
            .collect()
    }

    fn bodies(&self, path: &str) -> Vec<Value> {
        self.inner
            .lock()
            .expect("log")
            .iter()
            .filter(|(seen, _)| seen == path)
            .map(|(_, body)| body.clone())
            .collect()
    }
}

struct WorkerSpec {
    parse_ok: bool,
    parsed_text: String,
    embed_ok: bool,
}

impl Default for WorkerSpec {
    fn default() -> Self {
        Self {
            parse_ok: true,
            parsed_text: "Extracted PDF body about Lattice.".into(),
            embed_ok: true,
        }
    }
}

fn embed_models(embed_ok: bool, log: SeamLog) -> TextModels {
    let model = lattice_base::embeddings::LocalEmbeddingModel::from_env();
    let embedder = FnEmbedder::new(
        "hash",
        model.model_id().to_string(),
        model.dim(),
        Arc::new(move |texts: Vec<String>, _purpose| {
            log.push("native:embed", json!({"texts": texts}));
            let model = model.clone();
            Box::pin(async move {
                if !embed_ok {
                    return Err(TextModelError::failed("embedder down", true));
                }
                Ok(texts.iter().map(|text| model.embed(text)).collect())
            })
        }),
    );
    TextModels::fixed(Some(Arc::new(embedder)), None).with_configured_embedding(false)
}

async fn spawn_worker(spec: WorkerSpec, log: SeamLog) -> (String, TextModels) {
    let models = embed_models(spec.embed_ok, log.clone());
    let parse_ok = spec.parse_ok;
    let parsed_text = spec.parsed_text;
    let parse_log = log.clone();
    let extract_log = log.clone();
    let app = Router::new()
        .route(
            "/worker/parse",
            post(move |Json(body): Json<Value>| {
                let parse_log = parse_log.clone();
                let parsed_text = parsed_text.clone();
                async move {
                    parse_log.push("/worker/parse", body);
                    if parse_ok {
                        axum::Json(json!({
                            "filename": "report.pdf",
                            "ext": ".pdf",
                            "pages": 1,
                            "chars": parsed_text.chars().count(),
                            "preview": parsed_text,
                            "content": parsed_text,
                        }))
                        .into_response()
                    } else {
                        (
                            axum::http::StatusCode::BAD_REQUEST,
                            axum::Json(json!({"detail": "parse failed"})),
                        )
                            .into_response()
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
            post(move |Json(body): Json<Value>| {
                let extract_log = extract_log.clone();
                async move {
                    extract_log.push("/worker/extract", body);
                    axum::Json(json!({
                        "concepts": [{"text": "Lattice", "node_type": "Concept"}],
                        "triples": [],
                        "semantic": [],
                    }))
                }
            }),
        );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind");
    let addr = listener.local_addr().expect("addr");
    tokio::spawn(async move {
        let _ = axum::serve(listener, app.into_make_service()).await;
    });
    (format!("http://{addr}"), models)
}

async fn boot(
    data: &Path,
    worker: &str,
    models: TextModels,
) -> (String, String, std::path::PathBuf) {
    seed_users(data);
    let mut env = HashMap::new();
    env.insert("LATTICEAI_REQUIRE_AUTH".into(), "1".into());
    env.insert("LATTICEAI_HOST".into(), "127.0.0.1".into());
    env.insert("LATTICEAI_PORT".into(), "4825".into());
    env.insert("LATTICEAI_RATE_LIMIT".into(), "0".into());
    env.insert(
        "LATTICEAI_DATA_DIR".into(),
        data.to_string_lossy().into_owned(),
    );
    let mut config = AuthConfig::from_map(&env, None);
    config.data_dir = data.to_path_buf();
    let auth = AuthState::with_clock(config, Clock::frozen(1_786_000_000.0));
    let token = auth
        .sessions()
        .create("user:owner", Some("owner@lattice.test"));
    let db = data.join("knowledge_graph.sqlite");
    let store = Arc::new(Store::open(&db).expect("store"));
    let graph =
        GraphWriter::open(Arc::clone(&store), data.join("knowledge_graph_blobs")).expect("graph");
    let runtime =
        RuntimeConfig::resolve(Some(data.to_str().unwrap()), None, Some(worker), Some(data));
    let seam = WorkerSeamClient::new(worker).expect("seam");
    let state = LocalFilesState::new(auth, Some(store), runtime)
        .with_graph(graph)
        .with_seam(seam)
        .with_text_models(models);
    let app = local_files_api::router(Arc::new(state));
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
    (format!("http://{addr}"), token, db)
}

async fn post_bytes(
    origin: &str,
    token: &str,
    body: Vec<u8>,
    filename: &str,
    content_type: &str,
) -> (u16, Value) {
    let client = lattice_egress::http_client::HttpClientSpec::new(
        lattice_egress::http_client::HttpPurpose::LocalService,
    )
    .bypass_proxy()
    .build()
    .expect("client");
    let response = client
        .post(format!("{origin}/upload/document"))
        .header("cookie", format!("session_token={token}"))
        .header("content-type", content_type)
        .header("x-filename", filename)
        .body(body)
        .send()
        .await
        .expect("upload");
    let status = response.status().as_u16();
    let text = response.text().await.expect("text");
    let value = serde_json::from_str(&text).unwrap_or(json!({"raw": text}));
    (status, value)
}

#[tokio::test]
async fn a_utf8_markdown_upload_skips_the_parse_seam() {
    let data = tempfile::tempdir().expect("data");
    let log = SeamLog::default();
    let (worker, models) = spawn_worker(WorkerSpec::default(), log.clone()).await;
    let (origin, token, db) = boot(data.path(), &worker, models).await;
    let body = b"# Lattice handbook\n\nFixture upload.\n".to_vec();
    let (status, payload) = post_bytes(&origin, &token, body, "handbook.md", "text/markdown").await;
    assert_eq!(status, 200, "{payload}");
    assert_eq!(payload["type"], "Document");
    assert!(payload["chunk_count"].as_u64().unwrap_or(0) >= 1);
    assert!(!log.paths().iter().any(|path| path == "/worker/parse"));
    assert!(log.paths().iter().any(|path| path == "/worker/extract"));
    assert!(log.paths().iter().any(|path| path == "native:embed"));
    let conn = rusqlite::Connection::open(&db).expect("db");
    let chunks: i64 = conn
        .query_row("SELECT COUNT(*) FROM chunks", [], |row| row.get(0))
        .expect("chunks");
    assert!(chunks >= 1);
    let supplied: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM vector_embeddings WHERE item_type='chunk'",
            [],
            |row| row.get(0),
        )
        .expect("chunk vectors");
    assert!(supplied >= 1, "chunk rows must carry a supplied vector");
}

#[tokio::test]
async fn text_files_in_old_korean_encodings_are_stored_as_readable_text() {
    const CP949: &[u8] = &[
        0xC8, 0xB8, 0xC0, 0xC7, 0xB7, 0xCF, 0x20, 0xBF, 0xE4, 0xBE, 0xE0, 0x3A, 0x20, 0xB8, 0xC5,
        0xC3, 0xE2, 0xC0, 0xBA, 0x20, 0xB9, 0xE9, 0xBE, 0xEF, 0x20, 0xBF, 0xF8, 0xC0, 0xD4, 0xB4,
        0xCF, 0xB4, 0xD9, 0x2E, 0x0A,
    ];
    const JOHAB: &[u8] = &[
        0xD2, 0x41, 0xB7, 0x81, 0x9D, 0xA2, 0x20, 0xB6, 0x61, 0xB4, 0xA2, 0x3A, 0x20, 0xA0, 0x81,
        0xC2, 0x89, 0xB7, 0x65, 0x20, 0xA4, 0x82, 0xB4, 0xE2, 0x20, 0xB6, 0xA5, 0xB7, 0xB3, 0x93,
        0xA1, 0x94, 0x61, 0x2E, 0x0A,
    ];
    let data = tempfile::tempdir().expect("data");
    let log = SeamLog::default();
    let (worker, models) = spawn_worker(WorkerSpec::default(), log.clone()).await;
    let (origin, token, db) = boot(data.path(), &worker, models).await;
    for (name, body) in [("cp949.txt", CP949), ("johab.txt", JOHAB)] {
        let (status, payload) =
            post_bytes(&origin, &token, body.to_vec(), name, "text/plain").await;
        assert_eq!(status, 200, "{payload}");
    }
    assert!(!log.paths().iter().any(|path| path == "/worker/parse"));
    let conn = rusqlite::Connection::open(&db).expect("db");
    let readable: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM chunks WHERE text LIKE '%회의록 요약: 매출은 백억 원입니다.%'",
            [],
            |row| row.get(0),
        )
        .expect("chunks");
    assert_eq!(readable, 2);
}

#[tokio::test]
async fn a_binary_pdf_goes_through_worker_parse_then_the_enrichment_chain() {
    let data = tempfile::tempdir().expect("data");
    let log = SeamLog::default();
    let (worker, models) = spawn_worker(WorkerSpec::default(), log.clone()).await;
    let (origin, token, db) = boot(data.path(), &worker, models).await;
    let pdf = std::fs::read(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("fixtures")
            .join("ingest")
            .join("tiny.pdf"),
    )
    .expect("rust/fixtures/ingest/tiny.pdf");
    let (status, payload) = post_bytes(
        &origin,
        &token,
        pdf.to_vec(),
        "report.pdf",
        "application/pdf",
    )
    .await;
    assert_eq!(status, 200, "{payload}");
    assert_eq!(payload["type"], "Document");
    let parses = log.bodies("/worker/parse");
    assert_eq!(parses.len(), 1, "binary uploads must call /worker/parse");
    assert_eq!(parses[0]["filename"], "report.pdf");
    assert!(parses[0]["content_b64"].as_str().unwrap_or("").len() > 8);
    let extracts = log.bodies("/worker/extract");
    assert_eq!(extracts.len(), 1);
    let extract_text = extracts[0]["text"].as_str().unwrap_or("");
    assert!(
        extract_text.contains("Extracted PDF body about Lattice."),
        "{extract_text}"
    );
    let conn = rusqlite::Connection::open(&db).expect("db");
    let concepts: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM nodes WHERE type='Concept'",
            [],
            |row| row.get(0),
        )
        .expect("concepts");
    assert_eq!(concepts, 1, "parse text must feed the extract seam");
    let chunk_vectors: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM vector_embeddings WHERE item_type='chunk'",
            [],
            |row| row.get(0),
        )
        .expect("chunk vectors");
    assert!(chunk_vectors >= 1);
}

#[tokio::test]
async fn parse_seam_failure_still_records_the_document() {
    let data = tempfile::tempdir().expect("data");
    let log = SeamLog::default();
    let (worker, models) = spawn_worker(
        WorkerSpec {
            parse_ok: false,
            ..WorkerSpec::default()
        },
        log.clone(),
    )
    .await;
    let (origin, token, db) = boot(data.path(), &worker, models).await;
    let pdf = b"%PDF-1.1\n1 0 obj<</Type/Catalog/Pages 2 0 R>>endobj\n%%EOF\n";
    let (status, payload) = post_bytes(
        &origin,
        &token,
        pdf.to_vec(),
        "broken.pdf",
        "application/pdf",
    )
    .await;
    assert_eq!(status, 200, "{payload}");
    assert_eq!(payload["type"], "Document");
    assert!(!log.paths().iter().any(|path| path == "/worker/extract"));
    let conn = rusqlite::Connection::open(&db).expect("db");
    let docs: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM nodes WHERE type='Document'",
            [],
            |row| row.get(0),
        )
        .expect("docs");
    assert_eq!(docs, 1);
}

#[tokio::test]
async fn embed_seam_failure_still_records_the_document() {
    let data = tempfile::tempdir().expect("data");
    let log = SeamLog::default();
    let (worker, models) = spawn_worker(
        WorkerSpec {
            embed_ok: false,
            ..WorkerSpec::default()
        },
        log,
    )
    .await;
    let (origin, token, db) = boot(data.path(), &worker, models).await;
    let (status, payload) = post_bytes(
        &origin,
        &token,
        b"plain note about Lattice\n".to_vec(),
        "note.txt",
        "text/plain",
    )
    .await;
    assert_eq!(status, 200, "{payload}");
    assert_eq!(payload["type"], "Document");
    let conn = rusqlite::Connection::open(&db).expect("db");
    let docs: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM nodes WHERE type='Document'",
            [],
            |row| row.get(0),
        )
        .expect("docs");
    assert_eq!(docs, 1);
}

#[tokio::test]
async fn multipart_unwraps_the_spa_file_field() {
    let data = tempfile::tempdir().expect("data");
    let log = SeamLog::default();
    let (worker, models) = spawn_worker(WorkerSpec::default(), log.clone()).await;
    let (origin, token, _) = boot(data.path(), &worker, models).await;
    let body = b"--xyz\r\nContent-Disposition: form-data; name=\"file\"; filename=\"report.pdf\"\r\nContent-Type: application/pdf\r\n\r\n%PDF-1.1\nfixture\n%%EOF\r\n--xyz--\r\n";
    let client = lattice_egress::http_client::HttpClientSpec::new(
        lattice_egress::http_client::HttpPurpose::LocalService,
    )
    .bypass_proxy()
    .build()
    .expect("client");
    let response = client
        .post(format!("{origin}/upload/document"))
        .header("cookie", format!("session_token={token}"))
        .header("content-type", "multipart/form-data; boundary=xyz")
        .body(body.as_slice())
        .send()
        .await
        .expect("upload");
    assert_eq!(response.status().as_u16(), 200);
    let parses = log.bodies("/worker/parse");
    assert_eq!(parses.len(), 1);
    assert_eq!(parses[0]["filename"], "report.pdf");
}

#[tokio::test]
async fn re_uploading_a_file_supersedes_the_older_version_and_records_its_scope() {
    let data = tempfile::tempdir().expect("data");
    let log = SeamLog::default();
    let (worker, models) = spawn_worker(WorkerSpec::default(), log.clone()).await;
    let (origin, token, db) = boot(data.path(), &worker, models).await;
    let mut ids = Vec::new();
    for body in [
        "# Handbook\n\nThe gateway listens on port one.\n",
        "# Handbook\n\nThe gateway listens on port two.\n",
    ] {
        let (status, payload) = post_bytes(
            &origin,
            &token,
            body.as_bytes().to_vec(),
            "handbook.md",
            "text/markdown",
        )
        .await;
        assert_eq!(status, 200, "{payload}");
        ids.push(payload["node_id"].as_str().expect("id").to_string());
    }
    let conn = rusqlite::Connection::open(&db).expect("db");
    let read = |id: &str, path: &str| -> Option<String> {
        conn.query_row(
            "SELECT json_extract(metadata_json, ?2) FROM nodes WHERE id = ?1",
            [id, path],
            |row| row.get(0),
        )
        .expect("metadata")
    };
    assert_eq!(
        read(&ids[0], "$.superseded_by").as_deref(),
        Some(ids[1].as_str())
    );
    assert_eq!(read(&ids[1], "$.superseded_by"), None);
    for id in &ids {
        assert_eq!(read(id, "$.owner").as_deref(), Some("owner@lattice.test"));
        assert_eq!(
            read(id, "$.source_uri").as_deref(),
            Some("upload://handbook.md")
        );
    }
    let kept: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM chunks WHERE source_node = ?1",
            [&ids[0]],
            |row| row.get(0),
        )
        .expect("chunks");
    assert!(kept >= 1);
}

#[tokio::test]
async fn an_uploaded_table_is_stored_with_its_merged_cells_in_place() {
    let data = tempfile::tempdir().expect("data");
    let (worker, models) = spawn_worker(WorkerSpec::default(), SeamLog::default()).await;
    let (origin, token, db) = boot(data.path(), &worker, models).await;
    let (status, payload) = post_bytes(
        &origin,
        &token,
        documents::merged_sales_docx("140"),
        "sales.docx",
        "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
    )
    .await;
    assert_eq!(status, 200, "{payload}");
    assert_eq!(payload["table_count"], 1, "{payload}");
    let chunks = documents::stored_table_chunks(&db);
    assert_eq!(chunks.len(), 1, "{chunks:?}");
    for row in [
        "지역=서울; 매출 / 분기=1분기; 매출 / 금액=120",
        "지역=서울; 매출 / 분기=2분기; 매출 / 금액=140",
    ] {
        assert!(chunks[0].contains(row), "{}", chunks[0]);
    }
}

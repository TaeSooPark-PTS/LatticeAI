use std::collections::HashMap;
use std::net::SocketAddr;
use std::path::Path;
use std::sync::Arc;

use axum::extract::Json;
use axum::routing::post;
use axum::Router;
use lattice_auth::{AuthConfig, AuthState, Clock};
use lattice_base::inference::worker::WorkerSeamClient;
use lattice_base::pyjson::OrderedMap;
use lattice_base::store::{RuntimeConfig, Store};
use lattice_knowledge::graph_write::GraphWriter;
use lattice_knowledge::text_models::{FnEmbedder, TextModels};
use lattice_retrieval::garden_api;
use lattice_search::state::shared::BrainState;
use serde_json::{json, Value};

fn seed_users(dir: &Path) {
    let email = "owner@fixture.local";
    let mut owner = OrderedMap::new();
    owner.insert("password", json!("x"));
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

async fn spawn_worker() -> String {
    let app = Router::new()
        .route(
            "/worker/sysinfo",
            axum::routing::get(|| async {
                axum::Json(json!({"capabilities": {"llm_extraction_ready": true}}))
            }),
        )
        .route(
            "/worker/extract",
            post(|Json(_body): Json<Value>| async move {
                axum::Json(json!({
                    "concepts": [{"text": "Lattice", "node_type": "Concept"}],
                    "triples": [],
                    "semantic": [],
                }))
            }),
        );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind");
    let addr = listener.local_addr().expect("addr");
    tokio::spawn(async move {
        let _ = axum::serve(listener, app.into_make_service()).await;
    });
    format!("http://{addr}")
}

fn local_models() -> TextModels {
    let model = lattice_knowledge::embeddings::LocalEmbeddingModel::from_env();
    let id = model.model_id().to_string();
    let dim = model.dim();
    let embedder = FnEmbedder::new(
        "hash",
        id,
        dim,
        Arc::new(move |texts: Vec<String>, _purpose| {
            let model = model.clone();
            Box::pin(async move { Ok(texts.iter().map(|text| model.embed(text)).collect()) })
        }),
    );
    TextModels::fixed(Some(Arc::new(embedder)), None).with_configured_embedding(false)
}

#[tokio::test]
async fn a_garden_note_writes_chunk_vectors_when_the_embedder_agrees() {
    let data = tempfile::tempdir().expect("data");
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
    let db = data.path().join("knowledge_graph.sqlite");
    let store = Arc::new(Store::open(&db).expect("store"));
    let graph = GraphWriter::open(
        Arc::clone(&store),
        data.path().join("knowledge_graph_blobs"),
    )
    .expect("graph");
    let worker = spawn_worker().await;
    let runtime = RuntimeConfig::resolve(
        Some(data.path().to_str().unwrap()),
        None,
        Some(worker.as_str()),
        Some(data.path()),
    );
    let state = BrainState::new(auth, runtime, store)
        .with_graph(graph)
        .with_seam(WorkerSeamClient::new(&worker).expect("seam"))
        .with_text_models(local_models())
        .with_brain_dir(data.path().join("brain"));
    let app = garden_api::router(state);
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
    let client = reqwest::Client::builder()
        .no_proxy()
        .build()
        .expect("client");
    let response = client
        .post(format!("http://{addr}/garden"))
        .header("cookie", format!("session_token={token}"))
        .header("content-type", "application/json")
        .body(
            serde_json::to_vec(&json!({
                "raw_data": "A garden note about Lattice retrieval."
            }))
            .unwrap(),
        )
        .send()
        .await
        .expect("garden");
    assert_eq!(response.status().as_u16(), 200);
    let body: Value = serde_json::from_str(&response.text().await.expect("text")).expect("json");
    assert_eq!(body["status"], "saved");
    assert_eq!(body["graph"], "ok");
    let conn = rusqlite::Connection::open(&db).expect("db");
    let chunks: i64 = conn
        .query_row("SELECT COUNT(*) FROM chunks", [], |row| row.get(0))
        .expect("chunks");
    assert!(chunks >= 1, "garden ingest must write chunk rows");
    let vectors: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM vector_embeddings WHERE item_type='chunk'",
            [],
            |row| row.get(0),
        )
        .expect("vectors");
    assert!(vectors >= 1, "chunk rows must carry supplied vectors");
}

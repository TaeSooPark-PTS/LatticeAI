use std::sync::Arc;
use std::time::Duration;

use axum::http::StatusCode;
use axum::routing::post;
use axum::{Json, Router};
use lattice_egress::embed_http::Protocol;
use lattice_egress::text_models::{FnReranker, TextModels};
use lattice_harness_api::ids::ChunkId;
use lattice_harness_api::retrieval::{
    EmbedKind, Embedder, Reranker, RetrievalChannel, RetrievedChunk,
};
use lattice_harness_api::HarnessError;
use lattice_rag::{HashEmbedder, HttpEmbedding, IndexedEmbedder, ModelsReranker};
use lattice_search::rerank::RerankConfig;
use serde_json::{json, Value};

async fn serve(router: Router) -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind");
    let addr = listener.local_addr().expect("addr");
    tokio::spawn(async move {
        axum::serve(listener, router).await.expect("serve");
    });
    format!("http://{addr}")
}

async fn embeddings(Json(body): Json<Value>) -> Json<Value> {
    let inputs = body["input"].as_array().cloned().unwrap_or_default();
    let data: Vec<Value> = inputs
        .iter()
        .enumerate()
        .map(|(index, text)| {
            let len = text.as_str().unwrap_or("").len() as f64;
            json!({"index": index, "embedding": [len, 1.0, 0.0]})
        })
        .collect();
    Json(json!({"data": data}))
}

#[tokio::test]
async fn http_embedding_speaks_openai_on_loopback() {
    let origin = serve(Router::new().route("/v1/embeddings", post(embeddings))).await;
    let embedder = HttpEmbedding::new(
        Protocol::OpenAi,
        &format!("{origin}/v1"),
        "mini",
        "",
        3,
        Duration::from_secs(5),
    )
    .expect("embedder");
    assert_eq!(embedder.dimensions(), 3);
    assert_eq!(embedder.index_model_id(), "openai:mini:3");
    assert!(!embedder.is_hash_fallback());
    let rows = embedder
        .embed(vec!["abc".into(), "".into()], EmbedKind::Document)
        .await
        .expect("vectors");
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0].len(), 3);
    let norm: f32 = rows[0].iter().map(|v| v * v).sum();
    assert!((norm - 1.0).abs() < 1e-5);
    assert!(embedder
        .embed(Vec::new(), EmbedKind::Query)
        .await
        .expect("empty")
        .is_empty());
}

#[tokio::test]
async fn http_embedding_errors_carry_truthful_transience() {
    let origin = serve(
        Router::new()
            .route(
                "/busy/embeddings",
                post(|| async { StatusCode::SERVICE_UNAVAILABLE }),
            )
            .route(
                "/bad/embeddings",
                post(|| async { StatusCode::BAD_REQUEST }),
            )
            .route("/wide/embeddings", post(embeddings)),
    )
    .await;
    let make = |path: &str, dims: usize| {
        HttpEmbedding::new(
            Protocol::OpenAi,
            &format!("{origin}/{path}"),
            "m",
            "",
            dims,
            Duration::from_secs(5),
        )
        .expect("embedder")
    };
    let busy = make("busy", 3)
        .embed(vec!["x".into()], EmbedKind::Query)
        .await
        .expect_err("503");
    assert!(busy.is_transient());
    let bad = make("bad", 3)
        .embed(vec!["x".into()], EmbedKind::Query)
        .await
        .expect_err("400");
    assert!(!bad.is_transient());
    let wide = make("wide", 4)
        .embed(vec!["x".into()], EmbedKind::Query)
        .await
        .expect_err("shape");
    assert!(!wide.is_transient());
    assert!(HttpEmbedding::new(
        Protocol::OpenAi,
        "not a url",
        "m",
        "",
        3,
        Duration::from_secs(1)
    )
    .is_err());
    assert!(HttpEmbedding::new(
        Protocol::OpenAi,
        &origin,
        "m",
        "",
        0,
        Duration::from_secs(1)
    )
    .is_err());
}

#[tokio::test]
async fn hash_embedder_is_deterministic_and_normalised() {
    let embedder = HashEmbedder::new(32);
    let a = embedder
        .embed(vec!["kiln firing".into()], EmbedKind::Query)
        .await
        .expect("a");
    let b = embedder
        .embed(vec!["kiln firing".into()], EmbedKind::Document)
        .await
        .expect("b");
    assert_eq!(a, b);
    assert_eq!(a[0].len(), 32);
    assert!(embedder.is_hash_fallback());
    assert_eq!(embedder.index_model_id(), "lattice-local-hash-v1:32");
}

fn chunk(id: &str, text: &str) -> RetrievedChunk {
    RetrievedChunk {
        chunk_id: ChunkId::new(id),
        parent_id: None,
        source: format!("node:{id}"),
        context_header: String::new(),
        text: text.into(),
        fused_score: 0.01,
        channel_scores: Vec::new(),
        tokens: 2,
    }
}

fn config(timeout_ms: u64) -> RerankConfig {
    RerankConfig {
        enabled: true,
        always: false,
        timeout: Duration::from_millis(timeout_ms),
        candidates: 8,
        promote: 3,
    }
}

fn scripted(delay: Duration, scores: Vec<f64>) -> TextModels {
    let reranker = FnReranker::new(
        "ce",
        Arc::new(move |_query, _documents| {
            let scores = scores.clone();
            Box::pin(async move {
                tokio::time::sleep(delay).await;
                Ok(scores)
            })
        }),
    );
    TextModels::fixed(None, Some(Arc::new(reranker)))
}

#[tokio::test]
async fn models_reranker_reorders_by_cross_encoder_scores() {
    let reranker =
        ModelsReranker::new(scripted(Duration::ZERO, vec![0.1, 0.9, 0.5]), config(2_000));
    let out = reranker
        .rerank(
            "kiln",
            vec![chunk("a", "alpha"), chunk("b", "beta"), chunk("c", "gamma")],
            2,
        )
        .await
        .expect("reranked");
    let ids: Vec<&str> = out.iter().map(|c| c.chunk_id.as_str()).collect();
    assert_eq!(ids, vec!["b", "c"]);
    assert_eq!(out[0].channel_scores[0].channel, RetrievalChannel::Rerank);
    assert_eq!(out[0].channel_scores[0].rank, 1);
}

#[tokio::test]
async fn models_reranker_failures_are_errors_not_silent_success() {
    let slow = ModelsReranker::new(
        scripted(Duration::from_millis(800), vec![0.1, 0.2]),
        config(80),
    );
    let error = slow
        .rerank("kiln", vec![chunk("a", "alpha"), chunk("b", "beta")], 2)
        .await
        .expect_err("timeout");
    assert!(error.is_transient(), "{error:?}");
    let absent = ModelsReranker::new(TextModels::none(), config(80));
    assert!(matches!(
        absent
            .rerank("kiln", vec![chunk("a", "x"), chunk("b", "y")], 2)
            .await,
        Err(HarnessError::Unsupported { .. })
    ));
    let single = absent
        .rerank("kiln", vec![chunk("a", "x")], 5)
        .await
        .expect("nothing to rerank");
    assert_eq!(single.len(), 1);
}

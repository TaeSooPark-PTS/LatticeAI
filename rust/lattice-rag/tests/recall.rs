use std::sync::Arc;

use lattice_harness_api::retrieval::{RetrievalChannel, RetrievalQuery, Retriever};
use lattice_rag::{GraphSource, HashEmbedder, HybridRetriever};
use lattice_retrieval_eval::rag_eval::{build_default_eval_fixture, recall_at_k};
use rusqlite::Connection;

const WORKSPACE: &str = "ws-eval";

fn fixture() -> (
    Connection,
    Vec<lattice_retrieval_eval::rag_eval::RagEvalCase>,
) {
    let (conn, _, cases) = build_default_eval_fixture(WORKSPACE, 300).expect("fixture");
    (conn, cases)
}

fn query(text: &str) -> RetrievalQuery {
    let mut query = RetrievalQuery::hybrid(text, 10);
    query.workspace_id = Some(WORKSPACE.to_string());
    query.rerank = false;
    query
}

#[tokio::test]
async fn recall_at_five_meets_the_floor_on_the_rag_eval_corpus() {
    let (conn, cases) = fixture();
    let retriever = HybridRetriever::new(GraphSource::shared(conn))
        .with_embedder(Arc::new(HashEmbedder::default()));
    let mut total = 0.0f64;
    for case in &cases {
        let result = retriever
            .retrieve(query(&case.query))
            .await
            .expect("retrieve");
        assert!(
            result.degraded.is_empty(),
            "{}: {:?}",
            case.id,
            result.degraded
        );
        let ids: Vec<String> = result
            .chunks
            .iter()
            .map(|chunk| chunk.chunk_id.as_str().to_string())
            .collect();
        for retired in &case.retired_trap_ids {
            assert!(!ids.contains(retired), "{} leaked {retired}", case.id);
        }
        total += recall_at_k(&ids, &case.expected_ids, 5);
    }
    let recall = total / cases.len() as f64;
    eprintln!(
        "lattice-rag Recall@5 = {recall:.3} over {} cases",
        cases.len()
    );
    assert!(recall >= 0.80, "Recall@5 {recall} below 0.80");
}

#[tokio::test]
async fn graph_channel_fuses_with_lexical_and_dense() {
    let (conn, cases) = fixture();
    let retriever = HybridRetriever::new(GraphSource::shared(conn))
        .with_embedder(Arc::new(HashEmbedder::default()));
    let mut request = query(&cases[0].query);
    request.channels.push(RetrievalChannel::Graph);
    let result = retriever.retrieve(request).await.expect("retrieve");
    assert!(result.degraded.is_empty(), "{:?}", result.degraded);
    assert!(result.chunks.iter().any(|chunk| chunk
        .channel_scores
        .iter()
        .any(|s| s.channel == RetrievalChannel::Graph)));
    for pair in result.chunks.windows(2) {
        assert!(pair[0].fused_score >= pair[1].fused_score);
    }
    for chunk in &result.chunks {
        let expected: f64 = chunk
            .channel_scores
            .iter()
            .map(|score| 1.0 / (60.0 + f64::from(score.rank)))
            .sum();
        assert!((f64::from(chunk.fused_score) - expected).abs() < 1e-6);
    }
}

#[tokio::test]
async fn missing_vector_index_returns_bm25_only_and_reports_dense() {
    let (conn, cases) = fixture();
    conn.execute_batch("DROP TABLE vector_embeddings")
        .expect("drop");
    let retriever = HybridRetriever::new(GraphSource::shared(conn))
        .with_embedder(Arc::new(HashEmbedder::default()));
    let result = retriever
        .retrieve(query(&cases[0].query))
        .await
        .expect("retrieve");
    assert_eq!(result.degraded, vec!["dense".to_string()]);
    assert!(!result.chunks.is_empty());
    assert!(result.chunks.iter().all(|chunk| chunk
        .channel_scores
        .iter()
        .all(|score| score.channel == RetrievalChannel::Bm25)));
    assert_eq!(result.chunks[0].chunk_id.as_str(), cases[0].expected_ids[0]);
}

#[tokio::test]
async fn unaligned_or_absent_embedders_degrade_dense_honestly() {
    let (conn, cases) = fixture();
    let source = GraphSource::shared(conn);
    let mismatched =
        HybridRetriever::new(source.clone()).with_embedder(Arc::new(HashEmbedder::new(7)));
    let result = mismatched
        .retrieve(query(&cases[1].query))
        .await
        .expect("retrieve");
    assert_eq!(result.degraded, vec!["dense".to_string()]);
    assert!(!result.chunks.is_empty());
    let bare = HybridRetriever::new(source);
    let result = bare
        .retrieve(query(&cases[1].query))
        .await
        .expect("retrieve");
    assert_eq!(result.degraded, vec!["dense".to_string()]);
    let mut reranked = query(&cases[1].query);
    reranked.rerank = true;
    let result = bare.retrieve(reranked).await.expect("retrieve");
    assert_eq!(
        result.degraded,
        vec!["dense".to_string(), "rerank".to_string()]
    );
}

#[tokio::test]
async fn empty_query_is_an_empty_result_not_an_error() {
    let (conn, _) = fixture();
    let retriever = HybridRetriever::new(GraphSource::shared(conn));
    let result = retriever
        .retrieve(query("   "))
        .await
        .expect("empty is fine");
    assert!(result.chunks.is_empty());
    assert!(result.degraded.is_empty());
}

#[tokio::test]
async fn identical_queries_return_identical_rankings() {
    let (conn, cases) = fixture();
    let retriever = HybridRetriever::new(GraphSource::shared(conn))
        .with_embedder(Arc::new(HashEmbedder::default()));
    for case in &cases {
        let first = retriever.retrieve(query(&case.query)).await.expect("first");
        let second = retriever
            .retrieve(query(&case.query))
            .await
            .expect("second");
        assert_eq!(first.chunks, second.chunks);
    }
}

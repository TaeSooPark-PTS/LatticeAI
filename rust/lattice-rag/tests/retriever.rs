mod common;

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use lattice_base::embeddings::LocalEmbeddingModel;
use lattice_harness_api::retrieval::{
    Reranker, RetrievalChannel, RetrievalQuery, RetrievedChunk, Retriever,
};
use lattice_harness_api::{BoxFuture, HarnessError, HarnessResult};
use lattice_rag::{GraphSource, HashEmbedder, HybridConfig, HybridRetriever};
use rusqlite::Connection;

const DIM: usize = 64;

fn seed(dir: &Path) {
    let conn = Connection::open(dir.join(lattice_base::paths::DB_FILE_NAME)).expect("db");
    common::schema(&conn);
    let model = LocalEmbeddingModel::new(DIM);
    common::insert_node(
        &conn,
        "doc-guide",
        "Document",
        "Kiln Operations Guide",
        "The complete kiln operations guide covering firing schedules and glaze chemistry.",
        r#"{"path":"docs/kiln.md"}"#,
    );
    common::insert_chunk(
        &conn,
        "doc-guide#c1",
        "doc-guide",
        "Firing schedules ramp the kiln temperature slowly to cone six.",
        r#"{"heading_path":"Firing > Schedules"}"#,
    );
    common::insert_chunk(
        &conn,
        "doc-guide#c2",
        "doc-guide",
        "Firing schedules hold the kiln temperature at peak before cooling.",
        r#"{"heading_path":"Firing > Holding"}"#,
    );
    common::insert_vector(
        &conn,
        &model,
        "doc-guide#c1",
        "chunk",
        "doc-guide",
        "Firing schedules ramp the kiln temperature slowly to cone six.",
    );
    common::insert_vector(
        &conn,
        &model,
        "doc-guide#c2",
        "chunk",
        "doc-guide",
        "Firing schedules hold the kiln temperature at peak before cooling.",
    );
    for index in 0..6 {
        let id = format!("note-{index}");
        let summary = format!("Kiln firing schedules note number {index} about temperature logs.");
        common::insert_node(
            &conn,
            &id,
            "Note",
            &format!("Kiln note {index}"),
            &summary,
            "{}",
        );
        common::insert_vector(&conn, &model, &id, "node", &id, &summary);
    }
}

fn retriever(dir: &Path) -> HybridRetriever {
    HybridRetriever::new(GraphSource::in_data_dir(dir))
        .with_embedder(Arc::new(HashEmbedder::new(DIM)))
}

fn request(text: &str, expand: bool) -> RetrievalQuery {
    let mut query = RetrievalQuery::hybrid(text, 10);
    query.expand_parents = expand;
    query.rerank = false;
    query
}

#[tokio::test]
async fn child_chunks_carry_parents_and_expand_once_per_parent() {
    let dir = tempfile::tempdir().expect("tempdir");
    seed(dir.path());
    let retriever = retriever(dir.path());
    let plain = retriever
        .retrieve(request("firing schedules kiln temperature", false))
        .await
        .expect("plain");
    assert!(plain.degraded.is_empty(), "{:?}", plain.degraded);
    let children: Vec<&RetrievedChunk> = plain
        .chunks
        .iter()
        .filter(|chunk| chunk.parent_id.as_ref().map(|p| p.as_str()) == Some("doc-guide"))
        .collect();
    assert_eq!(children.len(), 2);
    assert!(children
        .iter()
        .any(|c| c.context_header == "Kiln Operations Guide > Firing > Schedules"));
    assert!(children.iter().all(|c| c.source == "docs/kiln.md"));
    assert!(children
        .iter()
        .all(|c| c.text.starts_with("Firing schedules")));
    let expanded = retriever
        .retrieve(request("firing schedules kiln temperature", true))
        .await
        .expect("expanded");
    let parents: Vec<&RetrievedChunk> = expanded
        .chunks
        .iter()
        .filter(|chunk| chunk.parent_id.as_ref().map(|p| p.as_str()) == Some("doc-guide"))
        .collect();
    assert_eq!(parents.len(), 1);
    assert!(parents[0]
        .text
        .starts_with("The complete kiln operations guide"));
    assert_eq!(parents[0].context_header, "Kiln Operations Guide");
    let family = plain
        .chunks
        .iter()
        .filter(|c| {
            c.chunk_id.as_str() == "doc-guide"
                || c.parent_id.as_ref().map(|p| p.as_str()) == Some("doc-guide")
        })
        .count();
    assert_eq!(family, 3);
    assert!(expanded
        .chunks
        .iter()
        .all(|c| c.chunk_id.as_str() != "doc-guide"));
    assert_eq!(expanded.chunks.len(), plain.chunks.len() - family + 1);
}

#[tokio::test]
async fn token_budget_truncates_the_list_but_keeps_whole_chunks() {
    let dir = tempfile::tempdir().expect("tempdir");
    seed(dir.path());
    let retriever = retriever(dir.path());
    let full = retriever
        .retrieve(request("kiln firing schedules", false))
        .await
        .expect("full");
    assert!(full.chunks.len() >= 3);
    let budget = full.chunks[0].tokens + full.chunks[1].tokens;
    let mut limited = request("kiln firing schedules", false);
    limited.token_budget = budget;
    let cut = retriever.retrieve(limited).await.expect("cut");
    assert_eq!(cut.chunks.len(), 2);
    assert_eq!(cut.chunks[..], full.chunks[..2]);
    let total: u32 = cut.chunks.iter().map(|c| c.tokens).sum();
    assert!(total <= budget);
}

#[tokio::test]
async fn filters_and_bm25_only_channel_selection() {
    let dir = tempfile::tempdir().expect("tempdir");
    seed(dir.path());
    let retriever = retriever(dir.path());
    let mut query = request("kiln firing schedules", false);
    query.channels = vec![RetrievalChannel::Bm25];
    query.filters.insert("type".into(), "Note".into());
    let result = retriever.retrieve(query).await.expect("filtered");
    assert!(!result.chunks.is_empty());
    assert!(result
        .chunks
        .iter()
        .all(|c| c.chunk_id.as_str().starts_with("note-")));
    assert!(result.degraded.is_empty());
}

struct SlowReranker;

impl Reranker for SlowReranker {
    fn rerank<'a>(
        &'a self,
        _query: &'a str,
        chunks: Vec<RetrievedChunk>,
        _top_k: usize,
    ) -> BoxFuture<'a, HarnessResult<Vec<RetrievedChunk>>> {
        Box::pin(async move {
            tokio::time::sleep(Duration::from_secs(5)).await;
            Ok(chunks)
        })
    }
}

struct ReverseReranker;

impl Reranker for ReverseReranker {
    fn rerank<'a>(
        &'a self,
        _query: &'a str,
        mut chunks: Vec<RetrievedChunk>,
        top_k: usize,
    ) -> BoxFuture<'a, HarnessResult<Vec<RetrievedChunk>>> {
        Box::pin(async move {
            chunks.reverse();
            chunks.truncate(top_k);
            Ok(chunks)
        })
    }
}

struct FailingReranker;

impl Reranker for FailingReranker {
    fn rerank<'a>(
        &'a self,
        _query: &'a str,
        _chunks: Vec<RetrievedChunk>,
        _top_k: usize,
    ) -> BoxFuture<'a, HarnessResult<Vec<RetrievedChunk>>> {
        Box::pin(async move { Err(HarnessError::backend("rerank", "down", true)) })
    }
}

#[tokio::test]
async fn rerank_timeout_or_failure_keeps_rrf_order_and_reports_rerank() {
    let dir = tempfile::tempdir().expect("tempdir");
    seed(dir.path());
    let baseline = retriever(dir.path())
        .retrieve(request("kiln firing", false))
        .await
        .expect("baseline");
    let config = HybridConfig {
        rerank_timeout: Duration::from_millis(50),
        ..HybridConfig::default()
    };
    let mut reranked = request("kiln firing", false);
    reranked.rerank = true;
    for reranker in [
        Arc::new(SlowReranker) as Arc<dyn Reranker>,
        Arc::new(FailingReranker),
    ] {
        let slow = retriever(dir.path())
            .with_config(config)
            .with_reranker(reranker);
        let result = slow
            .retrieve(reranked.clone())
            .await
            .expect("degraded, not failed");
        assert_eq!(result.degraded, vec!["rerank".to_string()]);
        assert_eq!(result.chunks, baseline.chunks);
    }
    let reverse = retriever(dir.path()).with_reranker(Arc::new(ReverseReranker));
    let result = reverse.retrieve(reranked).await.expect("reranked");
    assert!(result.degraded.is_empty());
    let mut expected = baseline.chunks.clone();
    expected.reverse();
    assert_eq!(result.chunks, expected);
}

#[tokio::test]
async fn missing_database_is_a_not_found_error() {
    let dir = tempfile::tempdir().expect("tempdir");
    let error = retriever(dir.path())
        .retrieve(request("kiln", false))
        .await
        .expect_err("no database");
    assert!(matches!(error, HarnessError::NotFound { .. }));
    assert!(!error.is_transient());
}

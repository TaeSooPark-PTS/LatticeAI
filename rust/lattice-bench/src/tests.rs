use super::*;
use lattice_harness::prompt::PromptCompiler;
use lattice_ingest_pipeline::chunk::ChunkingConfig;
use lattice_ingest_pipeline::chunk_pieces::chunk_set_with;
use lattice_retrieval_engine::bm25::Bm25fParams;

#[test]
fn the_corpus_answers_the_benchmark_query() {
    let index = bm25_index();
    assert_eq!(index.doc_count(), CORPUS_NODES);
    let hits = index.score(BM25_QUERY, &Bm25fParams::default());
    assert!(hits.len() > 100, "{}", hits.len());
}

#[test]
fn the_vector_graph_returns_a_full_page() {
    let graph = hnsw_graph();
    assert_eq!(graph.active_len(), VECTOR_COUNT);
    assert_eq!(graph.query(&query_vector(), 10).len(), 10);
}

#[test]
fn the_markdown_fixture_is_a_megabyte_of_structured_text() {
    let text = markdown_document();
    assert!(text.len() >= MARKDOWN_BYTES);
    let set = chunk_set_with(
        text,
        "bench.md",
        "text/markdown",
        "Bench",
        &ChunkingConfig::default(),
    );
    assert!(set.children.len() > 100, "{}", set.children.len());
}

#[test]
fn every_action_sample_parses() {
    let samples = action_samples();
    assert_eq!(samples.len(), ACTION_SAMPLES);
    let failures: Vec<&String> = samples
        .iter()
        .filter(|raw| lattice_agent_parse::parse::action::extract_action_details(raw).is_err())
        .collect();
    assert!(failures.is_empty(), "{failures:?}");
}

#[test]
fn the_stream_carries_every_event_before_done() {
    let stream = sse_stream();
    let parsed = stream
        .lines()
        .filter_map(lattice_backends::http::sse_data)
        .filter(|data| *data != "[DONE]")
        .filter(|data| serde_json::from_str::<serde_json::Value>(data).is_ok())
        .count();
    assert_eq!(parsed, SSE_EVENTS);
}

#[test]
fn the_prompt_segments_are_already_in_stability_order() {
    let segments = prompt_segments();
    assert_eq!(segments.len(), 15);
    assert_eq!(
        PromptCompiler::compile(segments)
            .map(|messages| messages.len())
            .ok(),
        Some(15)
    );
}

#[test]
fn fixtures_are_deterministic() {
    assert_eq!(markdown_document(), markdown_document());
    assert_eq!(action_samples(), action_samples());
    assert_eq!(query_vector(), query_vector());
    let mut rng = Lcg::new(9);
    let unit = rng.unit();
    assert!((-1.0..=1.0).contains(&unit));
}

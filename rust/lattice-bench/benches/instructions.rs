use std::hint::black_box;

use gungraun::prelude::*;
use lattice_backends::http::sse_data;
use lattice_harness::prompt::PromptCompiler;
use lattice_harness_api::context::PromptSegment;
use lattice_hnsw::NativeHnswGraph;
use lattice_ingest_pipeline::chunk::ChunkingConfig;
use lattice_ingest_pipeline::chunk_pieces::chunk_set_with;
use lattice_retrieval_engine::bm25::{Bm25SidecarIndex, Bm25fParams};

#[library_benchmark]
#[bench::corpus_2k(lattice_bench::bm25_index())]
fn bm25_query(index: &'static Bm25SidecarIndex) -> usize {
    black_box(
        index
            .score(
                black_box(lattice_bench::BM25_QUERY),
                &Bm25fParams::default(),
            )
            .len(),
    )
}

#[library_benchmark]
#[bench::vectors_5k((lattice_bench::hnsw_graph(), lattice_bench::query_vector()))]
fn hnsw_query((graph, query): (&'static NativeHnswGraph, Vec<f64>)) -> usize {
    black_box(graph.query(black_box(&query), 10).len())
}

#[library_benchmark]
#[bench::markdown_1mb(lattice_bench::markdown_document())]
fn chunk_markdown(text: &'static str) -> usize {
    let config = ChunkingConfig::default();
    black_box(
        chunk_set_with(
            black_box(text),
            "bench.md",
            "text/markdown",
            "Bench",
            &config,
        )
        .children
        .len(),
    )
}

#[library_benchmark]
#[bench::samples_100(lattice_bench::action_samples())]
fn parse_actions(samples: &'static [String]) -> usize {
    black_box(count_valid_actions(samples))
}

#[inline(never)]
fn count_valid_actions(samples: &[String]) -> usize {
    samples
        .iter()
        .filter(|raw| {
            lattice_agent_parse::parse::action::extract_action_details(black_box(raw)).is_ok()
        })
        .count()
}

#[library_benchmark]
#[bench::events_2k(lattice_bench::sse_stream())]
fn parse_sse(stream: &'static str) -> usize {
    black_box(count_json_frames(stream))
}

#[inline(never)]
fn count_json_frames(stream: &str) -> usize {
    stream
        .lines()
        .filter_map(sse_data)
        .filter(|data| *data != "[DONE]")
        .filter(|data| serde_json::from_str::<serde_json::Value>(black_box(data)).is_ok())
        .count()
}

#[library_benchmark]
#[bench::segments_15(lattice_bench::prompt_segments())]
fn compile_prompt(segments: Vec<PromptSegment>) -> usize {
    black_box(
        PromptCompiler::compile(black_box(segments))
            .map(|messages| messages.len())
            .unwrap_or(0),
    )
}

#[library_benchmark]
#[bench::segments_15(lattice_bench::prompt_segments())]
fn compile_reported_prompt(segments: Vec<PromptSegment>) -> usize {
    let report = PromptCompiler::compile_with_report(black_box(segments)).expect("ordered fixture");
    black_box(report).messages.len()
}

library_benchmark_group!(name = retrieval, benchmarks = [bm25_query, hnsw_query]);
library_benchmark_group!(name = ingest, benchmarks = [chunk_markdown]);
library_benchmark_group!(
    name = agent,
    benchmarks = [
        parse_actions,
        parse_sse,
        compile_prompt,
        compile_reported_prompt
    ]
);

main!(library_benchmark_groups = retrieval, ingest, agent);

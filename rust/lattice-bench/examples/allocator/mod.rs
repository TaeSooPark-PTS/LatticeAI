use std::error::Error;
use std::io::{BufWriter, Write};
use std::sync::Arc;
use std::time::{Duration, Instant};

use lattice_base::embeddings::LocalEmbeddingModel;
use lattice_base::store::Store;
use lattice_bench::{sentence, Lcg, BM25_QUERY};
use lattice_graph_store::graph_write::GraphWriter;
use lattice_ingest_pipeline::{sync_document_incremental, IncrementalSyncRequest};
use lattice_search::bm25::{Bm25SidecarIndex, Bm25fParams};
use lattice_search::service::Scope;
use lattice_sys::{current_process_memory, ProcessMemorySample};
use serde_json::{json, Value};

type BenchResult<T> = Result<T, Box<dyn Error>>;

struct Options {
    documents: usize,
    settle: Duration,
    mixed: Duration,
}

impl Options {
    fn parse() -> BenchResult<Self> {
        let mut options = Self {
            documents: 5_000,
            settle: Duration::from_secs(60),
            mixed: Duration::ZERO,
        };
        let mut args = std::env::args().skip(1);
        while let Some(flag) = args.next() {
            let value = args.next().ok_or("missing option value")?;
            match flag.as_str() {
                "--documents" => options.documents = value.parse()?,
                "--settle-seconds" => options.settle = Duration::from_secs(value.parse()?),
                "--mixed-seconds" => options.mixed = Duration::from_secs(value.parse()?),
                _ => return Err(format!("unknown option {flag}").into()),
            }
        }
        if !(1..=5_000).contains(&options.documents) {
            return Err("--documents must be in 1..=5000".into());
        }
        Ok(options)
    }
}

fn sample() -> BenchResult<ProcessMemorySample> {
    current_process_memory().ok_or_else(|| "process memory counters unavailable".into())
}

fn emit(out: &mut impl Write, row: &Value) -> BenchResult<()> {
    serde_json::to_writer(&mut *out, row)?;
    out.write_all(b"\n")?;
    out.flush()?;
    Ok(())
}

fn search(index: &Bm25SidecarIndex) -> BenchResult<()> {
    let hits = std::hint::black_box(index.score(BM25_QUERY, &Bm25fParams::default()));
    if hits.is_empty() {
        return Err("no BM25 hits for the benchmark corpus".into());
    }
    Ok(())
}

fn workload(documents: usize, cycle: u64) -> BenchResult<Value> {
    let temp = tempfile::tempdir()?;
    let store = Arc::new(Store::open(&temp.path().join("graph.sqlite3"))?);
    let writer = GraphWriter::open(Arc::clone(&store), temp.path().join("blobs"))?;
    let model = LocalEmbeddingModel::new(64);
    let contract = model.contract();
    let mut rng = Lcg::new(42);
    let mut peak = sample()?.bytes;
    let mut chunks = 0;
    let mut index = Bm25SidecarIndex::new();
    let scope = Scope::for_workspace("bench");
    let sync_index = |index: &mut Bm25SidecarIndex| {
        store.with_read_conn(|conn| index.sync_from_conn(conn, &scope, 20_000))
    };
    let mut interleaved_queries = 0;
    let ingest_start = Instant::now();
    for number in 0..documents {
        let title = format!("local graph {number}");
        let text = format!(
            "# {title}\n\n{}\n\n{}",
            sentence(&mut rng, 75),
            sentence(&mut rng, 100)
        );
        let request = IncrementalSyncRequest {
            title,
            text,
            source_uri: format!("/bench/document-{number}.md"),
            moved_from_uri: None,
            workspace_id: Some("bench".into()),
            owner: Some("bench".into()),
            modified_at: Some("2026-12-04T00:00:00Z".into()),
            metadata: Default::default(),
            table_chunks: Vec::new(),
            parts: Default::default(),
        };
        let receipt =
            sync_document_incremental(&writer, &request, &contract, |texts: &[String]| {
                Ok(texts.iter().map(|text| model.embed(text)).collect())
            })?;
        if receipt.duplicate || receipt.total_chunks == 0 {
            return Err(format!("document {number} was not ingested").into());
        }
        chunks += receipt.total_chunks;
        if (number + 1) % 128 == 0 || number + 1 == documents {
            peak = peak.max(sample()?.bytes);
            if cycle > 0 {
                sync_index(&mut index)?;
                search(&index)?;
                interleaved_queries += 1;
                peak = peak.max(sample()?.bytes);
            }
        }
    }
    let ingest_seconds = ingest_start.elapsed().as_secs_f64();
    sync_index(&mut index)?;
    if index.doc_count() < documents {
        return Err(format!("indexed {} of {documents} documents", index.doc_count()).into());
    }
    search(&index)?;
    let start = Instant::now();
    let mut queries = 0u64;
    while start.elapsed() < Duration::from_secs(2) {
        search(&index)?;
        queries += 1;
    }
    let query_seconds = start.elapsed().as_secs_f64();
    Ok(json!({
        "cycle": cycle, "documents": documents, "chunks": chunks,
        "indexed_nodes": index.doc_count(), "interleaved_queries": interleaved_queries,
        "ingest_seconds": ingest_seconds, "sampled_ingest_peak_bytes": peak,
        "queries": queries, "query_seconds": query_seconds,
        "queries_per_second": queries as f64 / query_seconds, "live": sample()?,
    }))
}

pub fn run(allocator: &str) -> BenchResult<()> {
    let options = Options::parse()?;
    let mut out = BufWriter::new(std::io::stdout().lock());
    let hardware = lattice_sys::detect_for(Some(&std::env::temp_dir()));
    emit(
        &mut out,
        &json!({"event":"start", "schema":"lattice.allocator-bench.v1",
        "allocator":allocator, "hardware":hardware, "documents":options.documents,
        "settle_seconds":options.settle.as_secs(), "mixed_seconds":options.mixed.as_secs(),
        "idle":sample()?}),
    )?;
    let batch = workload(options.documents, 0)?;
    let released = Instant::now();
    emit(
        &mut out,
        &json!({"event":"batch", "work":batch, "released":sample()?}),
    )?;
    std::thread::sleep(options.settle.saturating_sub(released.elapsed()));
    emit(
        &mut out,
        &json!({"event":"settled", "seconds_since_release":released.elapsed().as_secs_f64(), "memory":sample()?}),
    )?;
    let start = Instant::now();
    let mut cycles = 0;
    while start.elapsed() < options.mixed {
        cycles += 1;
        let batch = workload(options.documents, cycles)?;
        emit(
            &mut out,
            &json!({"event":"mixed", "elapsed_seconds":start.elapsed().as_secs_f64(), "work":batch, "released":sample()?}),
        )?;
    }
    emit(
        &mut out,
        &json!({"event":"completed", "mixed_cycles":cycles, "mixed_elapsed_seconds":start.elapsed().as_secs_f64()}),
    )
}

use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::time::{Duration, Instant};

use base64::prelude::*;
use lattice_core::worker::WorkerSeamClient;
use serde_json::{json, Map, Value};

const DIM: usize = 64;
const VECTORS: usize = 10_000;

struct Worker(Child);

impl Drop for Worker {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn fixture_json(path: &Path) -> Value {
    serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap()
}

fn vector(text: &str, seed: usize) -> Vec<f32> {
    let mut state = text.bytes().fold(seed as u64 + 1, |state, byte| {
        state.wrapping_mul(1099511628211) ^ u64::from(byte)
    });
    (0..DIM)
        .map(|_| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            (state >> 48) as f32 / 32768.0 - 1.0
        })
        .collect()
}

fn seed_vectors(path: &Path, documents: &[Value]) {
    let mut conn = rusqlite::Connection::open(path).unwrap();
    let tx = conn.transaction().unwrap();
    tx.execute_batch(
        "CREATE TABLE vector_embeddings(
            item_id TEXT PRIMARY KEY, embedding BLOB, embedding_dim INTEGER,
            embedding_model TEXT, indexed_at TEXT, text_hash TEXT
        )",
    )
    .unwrap();
    {
        let mut insert = tx
            .prepare("INSERT INTO vector_embeddings VALUES (?1, ?2, ?3, 'bench', '2026-01-15', ?1)")
            .unwrap();
        for index in 0..VECTORS {
            let text = documents[index % documents.len()]["text"].as_str().unwrap();
            let bytes: Vec<u8> = vector(text, index)
                .into_iter()
                .flat_map(f32::to_le_bytes)
                .collect();
            insert
                .execute(rusqlite::params![
                    format!("bench-{index:05}"),
                    bytes,
                    DIM as i64
                ])
                .unwrap();
        }
    }
    tx.commit().unwrap();
}

async fn measure(
    client: &WorkerSeamClient,
    endpoint: &str,
    requests: &[Value],
    validate: impl Fn(usize, &Value),
) -> Value {
    let mut elapsed = Vec::new();
    for (index, request) in requests.iter().enumerate() {
        let start = Instant::now();
        let reply = client.post_json(endpoint, request).await.unwrap();
        elapsed.push(start.elapsed().as_secs_f64() * 1000.0);
        validate(index, &reply);
    }
    timing_summary(elapsed)
}

fn timing_summary(mut elapsed: Vec<f64>) -> Value {
    let cold = elapsed.remove(0);
    let mut sorted = elapsed.clone();
    sorted.sort_by(f64::total_cmp);
    json!({
        "cold_ms": cold,
        "warm_samples_ms": elapsed,
        "warm_p50_ms": sorted[(sorted.len() - 1) / 2],
        "warm_p95_ms": sorted[(sorted.len() * 95).div_ceil(100) - 1],
    })
}

#[test]
#[ignore]
fn native_vector_10k() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let dataset = fixture_json(&root.join("datasets/rag_eval_v1.json"));
    let temp = tempfile::tempdir().unwrap();
    let db = temp.path().join("knowledge_graph.sqlite");
    seed_vectors(&db, dataset["documents"].as_array().unwrap());
    let conn = rusqlite::Connection::open(&db).unwrap();
    let elapsed = dataset["queries"]
        .as_array()
        .unwrap()
        .iter()
        .take(41)
        .enumerate()
        .map(|(index, query)| {
            let query: Vec<f64> = vector(query["query"].as_str().unwrap(), index)
                .into_iter()
                .map(f64::from)
                .collect();
            let start = Instant::now();
            let (ids, active) =
                lattice_retrieval::native_hnsw::query_native_hnsw(&conn, "bench", DIM, &query, 10)
                    .unwrap();
            let ms = start.elapsed().as_secs_f64() * 1000.0;
            assert_eq!(active, VECTORS);
            assert_eq!(ids.len(), 10);
            ms
        })
        .collect();
    let vector = timing_summary(elapsed);
    let path = root.join("output/bench/v14.9.0");
    let baseline = fixture_json(&path.join("baseline_14.8.0.json"));
    assert_eq!(baseline["vector_count"], VECTORS);
    assert_eq!(baseline["vector_dim"], DIM);
    assert_eq!(baseline["dataset_version"], dataset["dataset_version"]);
    assert_eq!(baseline["os"], std::env::consts::OS);
    assert_eq!(baseline["architecture"], std::env::consts::ARCH);
    let baseline_p50 = baseline["vector"]["warm_p50_ms"].as_f64().unwrap();
    let speedup = baseline_p50 / vector["warm_p50_ms"].as_f64().unwrap();
    let report = json!({
        "baseline": "baseline_14.8.0.json",
        "os": std::env::consts::OS,
        "architecture": std::env::consts::ARCH,
        "dataset_version": dataset["dataset_version"],
        "vector_count": VECTORS,
        "vector_dim": DIM,
        "transport": "in-process native Rust HNSW",
        "baseline_warm_p50_ms": baseline_p50,
        "warm_p50_speedup": speedup,
        "vector": vector,
    });
    std::fs::write(
        path.join("native_vector_14.9.0.json"),
        format!("{}\n", serde_json::to_string_pretty(&report).unwrap()),
    )
    .unwrap();
    println!("10k native vector warm p50 speedup: {speedup:.2}x");
    assert!(speedup >= 3.0, "{report}");
}

#[tokio::test]
#[ignore]
async fn native_paths() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let fixtures = root.join("rust/fixtures/native_parity");
    let dataset = fixture_json(&root.join("datasets/rag_eval_v1.json"));
    let temp = tempfile::tempdir().unwrap();
    let port = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let python = std::env::var_os("LATTICEAI_BENCH_PYTHON")
        .map(PathBuf::from)
        .unwrap_or_else(|| root.join(".venv/bin/python"));
    let mut worker = Worker(
        Command::new(python)
            .current_dir(&root)
            .args(["-m", "latticeai.worker_app"])
            .env("LATTICEAI_DATA_DIR", temp.path())
            .env("LATTICEAI_MODE", "local")
            .env("LATTICEAI_REQUIRE_AUTH", "0")
            .env("LATTICEAI_PORT", port.to_string())
            .env("LATTICEAI_HOST", "127.0.0.1")
            .env("LATTICEAI_AGENT_TOOL_SEAM", "1")
            .env("LATTICEAI_LLM_EXTRACTION", "false")
            .env("LATTICEAI_AUTOLOAD_MODELS", "false")
            .env("PYTHONHASHSEED", "0")
            .env("OMP_NUM_THREADS", "1")
            .spawn()
            .unwrap(),
    );
    let client = WorkerSeamClient::new(format!("http://127.0.0.1:{port}")).unwrap();
    let startup = Instant::now();
    while client.get_json("/health").await.is_err() {
        assert!(worker.0.try_wait().unwrap().is_none(), "worker exited");
        assert!(startup.elapsed() < Duration::from_secs(30));
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let extraction = fixture_json(&fixtures.join("extract.json"));
    let cases = extraction.as_array().unwrap();
    let requests: Vec<_> = cases
        .iter()
        .map(|case| json!({"text": case["text"], "kind": case["kind"]}))
        .collect();
    let extraction_times = measure(&client, "/worker/extract", &requests, |index, reply| {
        assert_eq!(*reply, cases[index]["expected"], "{}", cases[index]["id"]);
    })
    .await;
    let mut parse_times = Map::new();
    for name in [
        "article.html",
        "paragraphs.docx",
        "sparse.xlsx",
        "cells-50000.xlsx",
        "slides.pptx",
    ] {
        let path = fixtures.join("parse").join(name);
        let expected = fixture_json(&path.with_file_name(format!("{name}.json")));
        let request = json!({
            "filename": name,
            "content_b64": BASE64_STANDARD.encode(std::fs::read(&path).unwrap()),
        });
        let timings = measure(&client, "/worker/parse", &vec![request; 12], |_, reply| {
            assert_eq!(*reply, expected, "{name}");
        })
        .await;
        parse_times.insert(name.into(), timings);
    }
    let revision = Command::new("git")
        .args(["rev-parse", "HEAD"])
        .current_dir(&root)
        .output()
        .unwrap();
    assert!(revision.status.success());
    let report = json!({
        "release": env!("CARGO_PKG_VERSION"),
        "revision": String::from_utf8(revision.stdout).unwrap().trim(),
        "os": std::env::consts::OS,
        "architecture": std::env::consts::ARCH,
        "dataset_version": dataset["dataset_version"],
        "transport": "loopback HTTP to live Python worker",
        "cold_definition": "first request per route or fixture after worker startup",
        "warm_definition": "subsequent requests on the same worker",
        "extract": extraction_times,
        "parse": parse_times,
    });
    let path = root
        .join("output/bench/v14.9.0")
        .join("workers_extract_parse_14.9.0.json");
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(
        path,
        format!("{}\n", serde_json::to_string_pretty(&report).unwrap()),
    )
    .unwrap();
}

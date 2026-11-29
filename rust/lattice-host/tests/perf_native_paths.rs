use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::time::{Duration, Instant};

use lattice_core::worker::WorkerSeamClient;
use serde_json::{json, Map, Value};

#[path = "perf_native_paths/folder.rs"]
mod folder;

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

async fn launch_worker(root: &Path, data: &Path) -> (Worker, WorkerSeamClient) {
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
            .current_dir(root)
            .args(["-m", "latticeai.worker_app"])
            .env("LATTICEAI_DATA_DIR", data)
            .env("LATTICEAI_MODE", "local")
            .env("LATTICEAI_REQUIRE_AUTH", "0")
            .env("LATTICEAI_RATE_LIMIT", "0")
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
    (worker, client)
}

fn cases(root: &Path) -> Vec<Value> {
    serde_json::from_reader(
        std::fs::File::open(root.join("rust/fixtures/native_parity/extract.json")).unwrap(),
    )
    .unwrap()
}

fn write_report(path: &Path, report: &Value) {
    std::fs::write(
        path,
        format!("{}\n", serde_json::to_string_pretty(report).unwrap()),
    )
    .unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore]
async fn capture_folder_baseline() {
    let Some(path) = std::env::var_os("LATTICEAI_FOLDER_BASELINE_OUTPUT") else {
        return;
    };
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut baseline = fixture_json(&root.join("output/bench/v14.9.0/baseline_14.8.0.json"));
    let revision = Command::new("git")
        .args(["rev-parse", "HEAD"])
        .current_dir(&root)
        .output()
        .unwrap();
    assert!(revision.status.success());
    assert_eq!(
        baseline["revision"],
        String::from_utf8(revision.stdout).unwrap().trim()
    );
    let temp = tempfile::tempdir().unwrap();
    let data = tempfile::tempdir().unwrap();
    folder::seed(temp.path(), &cases(&root));
    let (_worker, client) = launch_worker(&root, data.path()).await;
    let mut elapsed = Vec::new();
    for _ in 0..4 {
        elapsed.push(folder::ingest(temp.path(), &client, None).await);
    }
    baseline["folder_ingest"] = json!({
        "files": folder::FILES,
        "corpus": "cycled EN, KO, mixed and code native extraction fixtures, unique Markdown headings",
        "timings": timing_summary(elapsed),
    });
    write_report(&PathBuf::from(path), &baseline);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore]
async fn native_paths() {
    use lattice_core::extract::{ExtractKind, Extractor};

    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let fixtures = root.join("rust/fixtures/native_parity/parse");
    let dataset = fixture_json(&root.join("datasets/rag_eval_v1.json"));
    let path = root.join("output/bench/v14.9.0");
    let baseline = fixture_json(&path.join("baseline_14.8.0.json"));
    assert_eq!(baseline["dataset_version"], dataset["dataset_version"]);
    assert_eq!(baseline["os"], std::env::consts::OS);
    assert_eq!(baseline["architecture"], std::env::consts::ARCH);
    let cases = cases(&root);
    let mut times = Vec::new();
    for case in &cases {
        let text = case["text"].as_str().unwrap();
        let kind = if case["kind"] == "message" {
            ExtractKind::Message
        } else {
            ExtractKind::Document
        };
        let start = Instant::now();
        let reply = Extractor::rules(text, kind);
        times.push(start.elapsed().as_secs_f64() * 1_000.0);
        assert_eq!(serde_json::to_value(reply).unwrap(), case["expected"]);
    }
    let mut gates = Vec::new();
    let mut parsing = Map::new();
    for (name, minimum) in [
        ("article.html", 0.0),
        ("paragraphs.docx", 5.0),
        ("sparse.xlsx", 0.0),
        ("cells-50000.xlsx", 10.0),
        ("slides.pptx", 5.0),
    ] {
        let bytes = std::fs::read(fixtures.join(name)).unwrap();
        let expected = fixture_json(&fixtures.join(format!("{name}.json")));
        let mut elapsed = Vec::new();
        for _ in 0..12 {
            let start = Instant::now();
            let parsed = lattice_ingest::parse::native_parse(name, &bytes)
                .await
                .unwrap()
                .unwrap();
            elapsed.push(start.elapsed().as_secs_f64() * 1_000.0);
            assert_eq!(parsed["chars"], expected["chars"]);
        }
        let timings = timing_summary(elapsed);
        let speedup = warm_speedup(&baseline["parse"][name], &timings);
        parsing.insert(
            name.into(),
            json!({"timings": timings, "warm_p50_speedup": speedup, "minimum": minimum}),
        );
        gates.push((name, speedup, minimum));
    }
    let temp = tempfile::tempdir().unwrap();
    let data = tempfile::tempdir().unwrap();
    folder::seed(temp.path(), &cases);
    let (mut worker, client) = launch_worker(&root, data.path()).await;
    let mut elapsed = Vec::new();
    for _ in 0..4 {
        elapsed.push(folder::ingest(temp.path(), &client, None).await);
    }
    let outage_ms = folder::ingest(temp.path(), &client, Some(&mut worker.0)).await;
    let folder_timings = timing_summary(elapsed);
    assert_eq!(baseline["folder_ingest"]["files"], folder::FILES);
    let folder_speedup = warm_speedup(&baseline["folder_ingest"]["timings"], &folder_timings);
    gates.push(("folder_ingest", folder_speedup, 2.0));
    let report = json!({
        "baseline": "baseline_14.8.0.json",
        "os": std::env::consts::OS,
        "architecture": std::env::consts::ARCH,
        "dataset_version": dataset["dataset_version"],
        "timing": "first operation is cold; remaining operations are warm; each folder run starts with an empty graph",
        "extract": timing_summary(times),
        "parse": parsing,
        "folder_ingest": {
            "files": folder::FILES,
            "timings": folder_timings,
            "warm_p50_speedup": folder_speedup,
            "minimum": 2.0,
            "warm_documents_per_second": folder::FILES as f64 * 1_000.0 / folder_timings["warm_p50_ms"].as_f64().unwrap(),
            "worker_stopped_mid_ingest_ms": outage_ms,
        },
    });
    write_report(&path.join("native_paths.json"), &report);
    for (name, speedup, minimum) in &gates {
        println!("{name}: {speedup:.2}x, target {minimum:.2}x");
    }
    assert!(
        gates.iter().all(|(_, speedup, minimum)| speedup >= minimum),
        "{gates:?}"
    );
}

fn warm_speedup(baseline: &Value, native: &Value) -> f64 {
    baseline["warm_p50_ms"].as_f64().unwrap() / native["warm_p50_ms"].as_f64().unwrap()
}

#[test]
#[ignore]
fn native_graph_layout_500() {
    let ids: Vec<_> = (0..500).map(|index| format!("node-{index:03}")).collect();
    let nodes: Vec<_> = ids.iter().map(String::as_str).collect();
    let edges: Vec<_> = (0..500)
        .flat_map(|index| [1, 11, 43].map(|gap| (nodes[index], nodes[(index + gap) % 500])))
        .collect();
    let scope = lattice_retrieval::service::Scope::for_workspace("bench");
    let cache = lattice_retrieval::graph_layout::LayoutCache::default();
    let times = |cache: &lattice_retrieval::graph_layout::LayoutCache| {
        let start = Instant::now();
        assert_eq!(
            cache
                .positions(&scope, 500, nodes.clone(), edges.clone())
                .len(),
            500
        );
        start.elapsed().as_secs_f64() * 1000.0
    };
    let cached = timing_summary((0..21).map(|_| times(&cache)).collect());
    let uncached = timing_summary((0..12).map(|_| times(&Default::default())).collect());
    let path =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../output/bench/v14.9.0/native_paths.json");
    let mut report = fixture_json(&path);
    report["graph_layout"] = json!({
        "nodes": nodes.len(),
        "edges": edges.len(),
        "algorithm": "seeded Fruchterman–Reingold with Barnes–Hut",
        "cached": cached,
        "uncached": uncached,
    });
    write_report(&path, &report);
    println!("Native graph layout: {}", report["graph_layout"]);
}

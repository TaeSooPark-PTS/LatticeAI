use std::collections::HashSet;
use std::sync::Mutex;
use std::time::Instant;

use lattice_search::hnsw::{
    cache_stats, decode_snapshot, encode_snapshot, invalidate_db, load_snapshot, query_native_hnsw,
    vector_watermark, watermark_token, NativeHnswGraph, SNAPSHOT_MAGIC,
};
use rusqlite::Connection;

static CACHE_STATS_LOCK: Mutex<()> = Mutex::new(());

const DIM: usize = 32;
const CLUSTERS: usize = 32;
const CORPUS: usize = 10_000;
const QUERIES: usize = 200;
const K: usize = 10;

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    fn unit(&mut self) -> f32 {
        (self.next() >> 40) as f32 / (1u64 << 24) as f32 * 2.0 - 1.0
    }
}

fn normalized(mut vector: Vec<f32>) -> Vec<f32> {
    let norm = vector.iter().map(|v| v * v).sum::<f32>().sqrt();
    vector.iter_mut().for_each(|v| *v /= norm);
    vector
}

fn corpus(seed: u64, count: usize) -> (Vec<Vec<f32>>, Vec<Vec<f32>>) {
    let mut rng = Rng(seed);
    let centers: Vec<Vec<f32>> = (0..CLUSTERS)
        .map(|_| normalized((0..DIM).map(|_| rng.unit()).collect()))
        .collect();
    let sample = |rng: &mut Rng| {
        let center = &centers[(rng.next() % CLUSTERS as u64) as usize];
        normalized(center.iter().map(|c| c + 0.6 * rng.unit()).collect())
    };
    let vectors = (0..count).map(|_| sample(&mut rng)).collect();
    let queries = (0..QUERIES).map(|_| sample(&mut rng)).collect();
    (vectors, queries)
}

fn exact(vectors: &[Vec<f32>], query: &[f32]) -> HashSet<String> {
    let mut scored: Vec<(f32, usize)> = vectors
        .iter()
        .enumerate()
        .map(|(i, v)| (v.iter().zip(query).map(|(a, b)| a * b).sum::<f32>(), i))
        .collect();
    scored.sort_by(|a, b| b.0.total_cmp(&a.0));
    scored
        .iter()
        .take(K)
        .map(|(_, i)| format!("v{i:05}"))
        .collect()
}

fn recall(graph: &NativeHnswGraph, vectors: &[Vec<f32>], queries: &[Vec<f32>]) -> f64 {
    let mut found = 0usize;
    for query in queries {
        let wide: Vec<f64> = query.iter().map(|v| f64::from(*v)).collect();
        let truth = exact(vectors, query);
        found += graph
            .query(&wide, K)
            .iter()
            .filter(|id| truth.contains(*id))
            .count();
    }
    found as f64 / (queries.len() * K) as f64
}

#[test]
fn ten_thousand_vectors_reach_recall_at_10_of_0_995_and_survive_a_snapshot() {
    let (vectors, queries) = corpus(0x00C0_FFEE, CORPUS);
    let started = Instant::now();
    let mut graph = NativeHnswGraph::new(DIM);
    for (i, vector) in vectors.iter().enumerate() {
        graph.upsert(format!("v{i:05}"), format!("h{i}"), vector);
    }
    let built = started.elapsed();
    assert!(graph.max_level() >= 1, "multi-layer graph expected");
    let population = graph.layer_population();
    assert_eq!(population[0], CORPUS);
    assert!(population.windows(2).all(|pair| pair[0] >= pair[1]));
    let measured = recall(&graph, &vectors, &queries);
    let bytes = encode_snapshot(&graph);
    assert_eq!(&bytes[..8], SNAPSHOT_MAGIC);
    let decode_started = Instant::now();
    let restored = decode_snapshot(&bytes).expect("snapshot decodes");
    let decoded = decode_started.elapsed();
    println!(
        "10k HNSW: build={built:?} recall@{K}={measured:.4} layers={population:?} \
         snapshot={} bytes decode={decoded:?}",
        bytes.len()
    );
    assert!(measured >= 0.995, "recall@{K} = {measured:.4}");
    assert_eq!(recall(&restored, &vectors, &queries), measured);
}

fn seeded_db(dir: &std::path::Path, count: usize) -> (std::path::PathBuf, Connection) {
    let db = dir.join("brain.sqlite");
    let conn = Connection::open(&db).unwrap();
    conn.execute_batch(
        "CREATE TABLE vector_embeddings (
            item_id TEXT, text_hash TEXT, embedding BLOB, indexed_at TEXT,
            embedding_model TEXT, embedding_dim INTEGER)",
    )
    .unwrap();
    conn.execute_batch(lattice_base::store::schema_v15::V15_SCHEMA_SQL)
        .unwrap();
    let (vectors, _) = corpus(7, count);
    for (i, vector) in vectors.iter().enumerate() {
        insert(
            &conn,
            &format!("v{i:05}"),
            vector,
            &format!("2026-11-{:02}", 1 + i % 20),
        );
    }
    (db, conn)
}

fn insert(conn: &Connection, id: &str, vector: &[f32], at: &str) {
    let blob: Vec<u8> = vector.iter().flat_map(|v| v.to_le_bytes()).collect();
    conn.execute(
        "INSERT INTO vector_embeddings VALUES (?1, ?1, ?2, ?3, 'model', ?4)",
        rusqlite::params![id, blob, at, DIM as i64],
    )
    .unwrap();
}

#[test]
fn cold_start_reloads_the_persisted_snapshot_instead_of_rebuilding() {
    let _guard = CACHE_STATS_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let dir = tempfile::tempdir().unwrap();
    let (db, conn) = seeded_db(dir.path(), 600);
    let probe: Vec<f64> = vec![1.0 / (DIM as f64).sqrt(); DIM];
    let (first, size) = query_native_hnsw(&conn, "model", DIM, &probe, K).unwrap();
    assert_eq!(size, 600);
    let stored = load_snapshot(&conn, "model", DIM)
        .unwrap()
        .expect("snapshot persisted");
    let watermark = watermark_token(&vector_watermark(&conn, "model", DIM).unwrap());
    assert_eq!(stored.watermark, watermark);
    assert_eq!(stored.graph.active_len(), 600);
    let node_count: i64 = conn
        .query_row("SELECT COUNT(*) FROM hnsw_snapshots", [], |r| r.get(0))
        .unwrap();
    assert_eq!(node_count, 0);

    invalidate_db(&db);
    let before = cache_stats();
    let cold = Instant::now();
    let (second, size) = query_native_hnsw(&conn, "model", DIM, &probe, K).unwrap();
    let elapsed = cold.elapsed();
    let after = cache_stats();
    println!("cold start from snapshot: {elapsed:?}");
    assert_eq!(size, 600);
    assert_eq!(second, first);
    assert_eq!(after.snapshot_loads, before.snapshot_loads + 1);
    assert_eq!(
        after.syncs, before.syncs,
        "a matching watermark must skip the rebuild"
    );
    invalidate_db(&db);
}

#[test]
fn a_new_vector_invalidates_the_watermark_and_refreshes_the_snapshot() {
    let _guard = CACHE_STATS_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let dir = tempfile::tempdir().unwrap();
    let (db, conn) = seeded_db(dir.path(), 200);
    let probe: Vec<f64> = (0..DIM).map(|i| if i == 0 { 1.0 } else { 0.0 }).collect();
    query_native_hnsw(&conn, "model", DIM, &probe, K).unwrap();
    assert!(load_snapshot(&conn, "model", DIM).unwrap().is_none());
    lattice_search::hnsw::flush_dirty();
    let stale = load_snapshot(&conn, "model", DIM)
        .unwrap()
        .unwrap()
        .watermark;
    let mut spike = vec![0.0f32; DIM];
    spike[0] = 1.0;
    insert(&conn, "fresh", &spike, "2026-12-01");
    invalidate_db(&db);
    let before = cache_stats();
    let (hits, size) = query_native_hnsw(&conn, "model", DIM, &probe, K).unwrap();
    let after = cache_stats();
    assert_eq!(size, 201);
    assert_eq!(hits[0], "fresh");
    assert_eq!(after.snapshot_loads, before.snapshot_loads + 1);
    assert_eq!(
        after.syncs,
        before.syncs + 1,
        "stale snapshot reconciles incrementally"
    );
    lattice_search::hnsw::flush_dirty();
    let refreshed = load_snapshot(&conn, "model", DIM).unwrap().unwrap();
    assert_ne!(refreshed.watermark, stale);
    assert_eq!(refreshed.graph.active_len(), 201);
    invalidate_db(&db);
}

#[test]
fn a_corrupted_snapshot_is_ignored_and_rebuilt_from_vectors() {
    let _guard = CACHE_STATS_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let dir = tempfile::tempdir().unwrap();
    let (db, conn) = seeded_db(dir.path(), 120);
    let probe: Vec<f64> = vec![0.5; DIM];
    let (expected, _) = query_native_hnsw(&conn, "model", DIM, &probe, K).unwrap();
    lattice_search::hnsw::flush_dirty();
    let file = std::fs::read_dir(dir.path().join("ann"))
        .unwrap()
        .flatten()
        .find(|e| e.path().extension().is_some_and(|e| e == "v2"))
        .unwrap();
    std::fs::write(file.path(), [0, 1, 2]).unwrap();
    invalidate_db(&db);
    let before = cache_stats();
    let (hits, size) = query_native_hnsw(&conn, "model", DIM, &probe, K).unwrap();
    let after = cache_stats();
    assert_eq!(size, 120);
    assert_eq!(hits.len(), expected.len());
    assert_eq!(after.snapshot_failures, before.snapshot_failures + 1);
    assert_eq!(after.syncs, before.syncs + 1);
    invalidate_db(&db);
}

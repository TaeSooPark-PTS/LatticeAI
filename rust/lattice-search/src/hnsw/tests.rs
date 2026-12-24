use super::*;

#[test]
fn invalidating_a_restored_database_admits_older_vectors() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("brain.sqlite");
    let conn = Connection::open(&db).unwrap();
    std::fs::write(
        db.with_extension("hnsw.meta.json"),
        r#"{"embedding_model":"legacy","embedding_dim":384}"#,
    )
    .unwrap();
    conn.execute_batch(
        "CREATE TABLE vector_embeddings (
        item_id TEXT, text_hash TEXT, embedding BLOB, indexed_at TEXT,
        embedding_model TEXT, embedding_dim INTEGER
    )",
    )
    .unwrap();
    let vector = [1.0_f32, 0.0]
        .iter()
        .flat_map(|value| value.to_le_bytes())
        .collect::<Vec<_>>();
    let insert = |id, at| {
        conn.execute(
            "INSERT INTO vector_embeddings VALUES (?1, ?1, ?2, ?3, 'model', 2)",
            rusqlite::params![id, vector, at],
        )
        .unwrap();
    };
    insert("existing", "2026-11-29");
    assert_eq!(
        query_native_hnsw(&conn, "model", 2, &[1.0, 0.0], 5)
            .unwrap()
            .1,
        1
    );
    insert("ingested", "2026-11-30");
    let another_reader = Connection::open(&db).unwrap();
    let (hits, count) = query_native_hnsw(&another_reader, "model", 2, &[1.0, 0.0], 5).unwrap();
    assert_eq!(count, 2);
    assert!(hits.iter().any(|id| id == "ingested"));
    conn.execute(
        "DELETE FROM vector_embeddings WHERE item_id = 'ingested'",
        [],
    )
    .unwrap();
    insert("restored", "2026-11-27");
    invalidate_db(&db);
    let (hits, count) = query_native_hnsw(&conn, "model", 2, &[1.0, 0.0], 5).unwrap();
    assert_eq!(count, 2);
    assert!(hits.iter().any(|id| id == "restored"));
    invalidate_db(&db);
}

#[test]
fn blobs_decode_from_f32_or_f64_and_reject_other_widths() {
    let f32s: Vec<u8> = [1.0f32, 2.0].iter().flat_map(|v| v.to_le_bytes()).collect();
    let f64s: Vec<u8> = [1.0f64, 2.0].iter().flat_map(|v| v.to_le_bytes()).collect();
    assert_eq!(decode_f32_blob(&f32s, 2), Some(vec![1.0, 2.0]));
    assert_eq!(decode_f32_blob(&f64s, 2), Some(vec![1.0, 2.0]));
    assert_eq!(decode_f32_blob(&[0u8; 3], 2), None);
}

#[test]
fn in_memory_connections_build_a_throwaway_graph() {
    let conn = Connection::open_in_memory().unwrap();
    conn.execute_batch(
        "CREATE TABLE vector_embeddings (item_id TEXT, text_hash TEXT, embedding BLOB,
         indexed_at TEXT, embedding_model TEXT, embedding_dim INTEGER)",
    )
    .unwrap();
    let blob: Vec<u8> = [0.0f32, 1.0].iter().flat_map(|v| v.to_le_bytes()).collect();
    conn.execute(
        "INSERT INTO vector_embeddings VALUES ('only', 'h', ?1, 't', 'm', 2)",
        [blob],
    )
    .unwrap();
    let (hits, size) = query_native_hnsw(&conn, "m", 2, &[0.0, 1.0], 3).unwrap();
    assert_eq!((hits, size), (vec!["only".to_string()], 1));
}

fn key(name: &str) -> GraphKey {
    (std::path::PathBuf::from(name), "m".to_string(), 2)
}

#[test]
fn the_cache_evicts_the_least_recently_used_graph() {
    let graphs = GraphCache::new(2);
    assert!(graphs.checkout(&key("a")).miss);
    assert!(graphs.checkout(&key("b")).miss);
    assert!(!graphs.checkout(&key("a")).miss);
    assert!(graphs.checkout(&key("c")).miss);
    assert!(graphs.contains(&key("a")));
    assert!(!graphs.contains(&key("b")));
    assert!(graphs.contains(&key("c")));
}

#[test]
fn a_busy_graph_does_not_block_another_database() {
    let graphs = std::sync::Arc::new(GraphCache::new(4));
    let busy = graphs.checkout(&key("busy")).entry;
    let _held = busy.write();
    let other = std::sync::Arc::clone(&graphs);
    let reader = std::thread::spawn(move || {
        let entry = other.checkout(&key("idle")).entry;
        let guard = entry.write();
        guard.is_none()
    });
    assert!(reader.join().unwrap());
}

fn vector_db(dir: &Path) -> (std::path::PathBuf, Connection) {
    let db = dir.join("brain.sqlite");
    let conn = Connection::open(&db).unwrap();
    conn.execute_batch(
        "CREATE TABLE vector_embeddings (item_id TEXT PRIMARY KEY, text_hash TEXT,
         embedding BLOB, indexed_at TEXT, embedding_model TEXT, embedding_dim INTEGER);
         CREATE INDEX idx_vec ON vector_embeddings(embedding_model, embedding_dim, indexed_at);",
    )
    .unwrap();
    (db, conn)
}

fn put(conn: &Connection, id: &str, vector: [f32; 2], at: &str) {
    let blob: Vec<u8> = vector.iter().flat_map(|v| v.to_le_bytes()).collect();
    conn.execute(
        "INSERT INTO vector_embeddings VALUES (?1, ?2, ?3, ?4, 'm', 2)
         ON CONFLICT(item_id) DO UPDATE SET text_hash=excluded.text_hash,
           embedding=excluded.embedding, indexed_at=excluded.indexed_at",
        rusqlite::params![id, format!("{id}-{at}"), blob, at],
    )
    .unwrap();
}

#[test]
fn new_and_updated_rows_are_appended_and_deletes_rebuild() {
    let dir = tempfile::tempdir().unwrap();
    let (db, conn) = vector_db(dir.path());
    put(&conn, "a", [1.0, 0.0], "2026-12-01T00:00:00");
    put(&conn, "b", [0.0, 1.0], "2026-12-01T00:00:01");
    let mut cached = open_cached(&db, "m", 2).unwrap();
    cached.restored_watermark = None;
    assert_eq!(refresh(&db, "m", 2, &mut cached).unwrap(), Refresh::Rebuilt);
    assert_eq!(
        refresh(&db, "m", 2, &mut cached).unwrap(),
        Refresh::Unchanged
    );

    put(&conn, "c", [0.7, 0.7], "2026-12-01T00:00:02");
    assert_eq!(
        refresh(&db, "m", 2, &mut cached).unwrap(),
        Refresh::Appended
    );
    assert_eq!(cached.graph.active_len(), 3);

    put(&conn, "a", [-1.0, 0.0], "2026-12-01T00:00:03");
    assert_eq!(
        refresh(&db, "m", 2, &mut cached).unwrap(),
        Refresh::Appended
    );
    assert_eq!(cached.graph.query(&[-1.0, 0.0], 1), vec!["a".to_string()]);

    conn.execute("DELETE FROM vector_embeddings WHERE item_id='b'", [])
        .unwrap();
    assert_eq!(refresh(&db, "m", 2, &mut cached).unwrap(), Refresh::Rebuilt);
    assert_eq!(cached.graph.active_len(), 2);
    assert!(!cached
        .graph
        .query(&[0.0, 1.0], 3)
        .contains(&"b".to_string()));
}

#[test]
fn queries_against_separate_databases_run_concurrently() {
    let dir = tempfile::tempdir().unwrap();
    let workers: Vec<_> = (0..4)
        .map(|n| {
            let root = dir.path().join(format!("db{n}"));
            std::fs::create_dir_all(&root).unwrap();
            std::thread::spawn(move || {
                let (_, conn) = vector_db(&root);
                put(&conn, &format!("item{n}"), [1.0, 0.0], "2026-12-01");
                let (hits, count) = query_native_hnsw(&conn, "m", 2, &[1.0, 0.0], 1).unwrap();
                (hits, count, n)
            })
        })
        .collect();
    for worker in workers {
        let (hits, count, n) = worker.join().unwrap();
        assert_eq!((hits, count), (vec![format!("item{n}")], 1));
    }
}

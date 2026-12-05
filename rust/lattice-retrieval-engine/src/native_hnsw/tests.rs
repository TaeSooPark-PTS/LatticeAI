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

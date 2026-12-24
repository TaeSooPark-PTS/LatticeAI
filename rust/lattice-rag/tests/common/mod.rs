use lattice_base::embeddings::LocalEmbeddingModel;
use rusqlite::{params, Connection};

pub fn schema(conn: &Connection) {
    conn.execute_batch(
        "CREATE TABLE nodes (
            id TEXT PRIMARY KEY,
            type TEXT NOT NULL,
            title TEXT NOT NULL,
            summary TEXT NOT NULL,
            metadata_json TEXT NOT NULL DEFAULT '{}',
            created_at TEXT NOT NULL DEFAULT '2026-04-01T00:00:00Z',
            updated_at TEXT NOT NULL DEFAULT '2026-04-01T00:00:00Z'
        );
        CREATE TABLE nodes_v2 (
            id TEXT PRIMARY KEY,
            workspace_id TEXT,
            visibility TEXT,
            superseded_by TEXT,
            importance_score REAL,
            lifecycle_status TEXT
        );
        CREATE TABLE edges (
            id TEXT PRIMARY KEY,
            from_node TEXT NOT NULL,
            to_node TEXT NOT NULL,
            type TEXT NOT NULL,
            weight REAL NOT NULL DEFAULT 1.0
        );
        CREATE TABLE chunks (
            id TEXT PRIMARY KEY,
            source_node TEXT NOT NULL,
            text TEXT NOT NULL,
            metadata_json TEXT NOT NULL DEFAULT '{}'
        );
        CREATE TABLE vector_embeddings (
            item_id TEXT PRIMARY KEY,
            item_type TEXT NOT NULL DEFAULT 'node',
            source_node TEXT NOT NULL,
            embedding BLOB NOT NULL,
            embedding_dim INTEGER NOT NULL,
            embedding_model TEXT NOT NULL,
            metadata_json TEXT NOT NULL DEFAULT '{}',
            indexed_at TEXT NOT NULL DEFAULT '2026-04-01T00:00:00Z'
        );",
    )
    .expect("schema");
}

pub fn insert_node(
    conn: &Connection,
    id: &str,
    node_type: &str,
    title: &str,
    summary: &str,
    metadata: &str,
) {
    conn.execute(
        "INSERT INTO nodes (id, type, title, summary, metadata_json) VALUES (?1, ?2, ?3, ?4, ?5)",
        params![id, node_type, title, summary, metadata],
    )
    .expect("node");
}

pub fn insert_chunk(conn: &Connection, id: &str, parent: &str, text: &str, metadata: &str) {
    conn.execute(
        "INSERT INTO chunks (id, source_node, text, metadata_json) VALUES (?1, ?2, ?3, ?4)",
        params![id, parent, text, metadata],
    )
    .expect("chunk");
}

pub fn insert_vector(
    conn: &Connection,
    model: &LocalEmbeddingModel,
    item: &str,
    item_type: &str,
    source: &str,
    text: &str,
) {
    let vector = model.embed(text);
    conn.execute(
        "INSERT INTO vector_embeddings (item_id, item_type, source_node, embedding, embedding_dim, embedding_model)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        params![item, item_type, source, model.encode(&vector), model.dim() as i64, model.model_id()],
    )
    .expect("vector");
}

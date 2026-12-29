use std::sync::Arc;

use lattice_base::embeddings::LocalEmbeddingModel;
use lattice_base::store::Store;
use lattice_graph_store::graph_write::{GraphWriter, SystemClock};
use serde_json::Value;

fn is_platform_conversation_object(name: &str) -> bool {
    name == "conversation_messages"
        || name.starts_with("idx_conv_messages_")
        || name.starts_with("sqlite_autoindex_conversation_messages_")
}

const SAME_DOCUMENT_INDEXES: [&str; 2] = ["idx_nodes_type_filename", "idx_nodes_type_source_uri"];

fn is_same_document_index(name: &str) -> bool {
    SAME_DOCUMENT_INDEXES.contains(&name)
}

/// List the newest nodes, the strongest edges and the edges with details without reading them all.
const READING_INDEXES: [&str; 3] = [
    "idx_nodes_v2_recent",
    "idx_edges_v2_strong",
    "idx_edges_v2_details",
];

fn spatial_object(name: &str) -> bool {
    matches!(
        name,
        "canvas_boards"
            | "document_references"
            | "document_references_source"
            | "document_reference_position"
            | "document_reference_changes"
            | "sqlite_autoindex_canvas_boards_1"
            | "meeting_records"
            | "sqlite_autoindex_meeting_records_1"
            | "meeting_segments"
            | "sqlite_autoindex_meeting_segments_1"
            | "spatial_bookmarks"
            | "spatial_export_jobs"
            | "spatial_bookmarks_recent"
            | "spatial_export_key"
            | "spatial_export_recent"
            | "sqlite_autoindex_spatial_bookmarks_1"
            | "sqlite_autoindex_spatial_export_jobs_1"
    )
}

fn seal_object(name: &str) -> bool {
    name == "graph_outbox" || name.starts_with("lattice_touch_")
}

fn word_index_object(name: &str) -> bool {
    ["node_term", "idx_node_term", "sqlite_autoindex_node_term"]
        .iter()
        .any(|prefix| name.starts_with(prefix))
}

fn without_additive_objects(schema: &Value) -> Value {
    let mut trimmed = schema.clone();
    if let Some(objects) = trimmed["objects"].as_array_mut() {
        objects.retain(|object| {
            let name = object["name"].as_str().unwrap_or("");
            !spatial_object(name)
                && !seal_object(name)
                && !word_index_object(name)
                && !is_same_document_index(name)
                && !READING_INDEXES.contains(&name)
                && !lattice_base::store::schema_v15::is_v15_object(name)
        });
    }
    trimmed
}

fn same_document_indexes(schema: &Value) -> Vec<String> {
    schema["objects"]
        .as_array()
        .map(|objects| {
            objects
                .iter()
                .filter_map(|object| object["name"].as_str())
                .filter(|name| is_same_document_index(name))
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}

fn fixture(name: &str) -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("fixtures")
        .join(name)
}

fn schema_master(store: &Store) -> Value {
    store
        .with_read_conn(|conn| {
            let mut statement = conn.prepare(
                "SELECT type, name, tbl_name, sql FROM sqlite_master ORDER BY type, name",
            )?;
            let rows = statement.query_map([], |row| {
                Ok(serde_json::json!({
                    "type": row.get::<_, String>(0)?,
                    "name": row.get::<_, String>(1)?,
                    "tbl_name": row.get::<_, String>(2)?,
                    "sql": row.get::<_, Option<String>>(3)?,
                }))
            })?;
            let objects: Vec<Value> = rows.collect::<Result<Vec<_>, _>>()?;
            let user_version: i64 = conn.query_row("PRAGMA user_version", [], |row| row.get(0))?;
            Ok(serde_json::json!({"objects": objects, "user_version": user_version}))
        })
        .expect("read sqlite_master")
}

fn open_writer(path: &std::path::Path) -> (Arc<Store>, GraphWriter) {
    let store = Arc::new(Store::open(path).expect("open the store"));
    let writer = GraphWriter::with_parts(
        Arc::clone(&store),
        path.parent().unwrap().join("knowledge_graph_blobs"),
        LocalEmbeddingModel::new(384),
        Arc::new(SystemClock),
    )
    .expect("open the writer");
    (store, writer)
}

#[test]
fn a_fresh_rust_install_creates_the_schema_python_emits() {
    std::env::set_var("LATTICEAI_EMBED_DIM", "1024");
    let expected: Value = serde_json::from_str(
        &std::fs::read_to_string(fixture("graph_write/schema_master.json"))
            .expect("read the schema fixture"),
    )
    .expect("parse the schema fixture");

    let work = tempfile::tempdir().expect("temp dir");
    let (store, _writer) = open_writer(&work.path().join("knowledge_graph.sqlite"));
    let actual = schema_master(&store);

    let expected_objects = expected["objects"].as_array().expect("expected objects");
    let actual_objects = actual["objects"].as_array().expect("actual objects");
    for object in expected_objects {
        let name = object["name"].as_str().expect("a name");
        let found = actual_objects
            .iter()
            .find(|candidate| candidate["name"] == object["name"])
            .unwrap_or_else(|| panic!("the fresh Rust store is missing `{name}`"));
        assert_eq!(found, object, "`{name}` diverged from Python's DDL");
    }
    for object in actual_objects {
        let name = object["name"].as_str().expect("a name");
        if spatial_object(name)
            || seal_object(name)
            || word_index_object(name)
            || is_platform_conversation_object(name)
            || is_same_document_index(name)
            || READING_INDEXES.contains(&name)
            || lattice_base::store::schema_v15::is_v15_object(name)
        {
            continue;
        }
        assert!(
            expected_objects
                .iter()
                .any(|candidate| candidate["name"] == object["name"]),
            "the fresh Rust store created `{name}`, which Python does not"
        );
    }
    assert_eq!(expected["user_version"], serde_json::json!(4));
    assert_eq!(actual["user_version"], serde_json::json!(5));
}

#[test]
fn a_fresh_rust_install_creates_the_conversation_table_the_chat_writer_uses() {
    let work = tempfile::tempdir().expect("temp dir");
    let (store, _writer) = open_writer(&work.path().join("knowledge_graph.sqlite"));
    store
        .with_read_conn(|conn| {
            let sql: String = conn.query_row(
                "SELECT sql FROM sqlite_master WHERE type='table' AND name='conversation_messages'",
                [],
                |row| row.get(0),
            )?;
            assert!(
                sql.contains("message_hash TEXT NOT NULL UNIQUE"),
                "the writer unique key must be present: {sql}"
            );
            assert!(sql.contains("workspace_id TEXT"), "{sql}");
            assert!(sql.contains("organization_id TEXT"), "{sql}");
            let indexes: i64 = conn.query_row(
                "SELECT COUNT(*) FROM sqlite_master \
                 WHERE type='index' AND tbl_name='conversation_messages' \
                   AND name LIKE 'idx_conv_messages_%'",
                [],
                |row| row.get(0),
            )?;
            assert_eq!(indexes, 4, "conv/time/user/workspace indexes");
            conn.execute_batch("SELECT 1 FROM conversation_messages")?;
            Ok(())
        })
        .expect("conversation_messages must exist after bootstrap");
}

#[test]
fn opening_a_python_built_brain_migrates_nothing() {
    std::env::set_var("LATTICEAI_EMBED_DIM", "1024");
    let work = tempfile::tempdir().expect("temp dir");
    let path = work.path().join("knowledge_graph.sqlite");
    std::fs::copy(fixture("parity_store.sqlite"), &path).expect("copy the fixture store");

    let before = {
        let store = Store::open(&path).expect("open the store");
        (schema_master(&store), row_counts(&store))
    };
    let (store, writer) = open_writer(&path);
    let after = (schema_master(&store), row_counts(&store));
    assert_eq!(
        after.0["objects"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|o| spatial_object(o["name"].as_str().unwrap()))
            .count(),
        17
    );
    let mut before = before;
    before
        .1
        .iter_mut()
        .find(|(table, _)| table == "kg_meta")
        .unwrap()
        .1 += 2;
    assert_eq!(before.0["user_version"], serde_json::json!(4));
    before.0["user_version"] = serde_json::json!(5);

    assert_eq!(
        without_additive_objects(&after.0),
        before.0,
        "opening a Python-built Brain changed the schema beyond the additive schema"
    );
    assert_eq!(same_document_indexes(&after.0), SAME_DOCUMENT_INDEXES);
    assert_eq!(
        after.1, before.1,
        "opening a Python-built Brain changed the data"
    );

    let outcome = writer
        .set_node_sensitivity("dec:fusion-alpha", true, Some("a Rust write"))
        .expect("set_node_sensitivity");
    assert_eq!(outcome["ok"], Value::Bool(true));
    assert_eq!(
        without_additive_objects(&schema_master(&store)).get("objects"),
        before.0.get("objects"),
        "a Rust write changed the schema"
    );
}

fn row_counts(store: &Store) -> Vec<(String, i64)> {
    store
        .with_read_conn(|conn| {
            let mut counts = Vec::new();
            for table in [
                "nodes",
                "edges",
                "chunks",
                "nodes_v2",
                "edges_v2",
                "vector_embeddings",
                "ingestion_provenance",
                "graph_meta",
                "kg_meta",
            ] {
                let count: i64 = conn
                    .query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |row| {
                        row.get(0)
                    })
                    .unwrap_or(-1);
                counts.push((table.to_string(), count));
            }
            Ok(counts)
        })
        .expect("count rows")
}

#[test]
fn delete_node_cascades_part_of_edges_across_v1_and_v2() {
    use lattice_store_api::graph::{EdgeSpec, NodeSpec};
    use serde_json::Map;

    let work = tempfile::tempdir().expect("temp dir");
    let path = work.path().join("knowledge_graph.sqlite");
    let (store, writer) = open_writer(&path);

    let root = NodeSpec {
        id: "self:root".into(),
        node_type: "Self".into(),
        title: "Root".into(),
        summary: "Root".into(),
        metadata: Map::new(),
        raw: Map::new(),
        owner: None,
        workspace_id: None,
        visibility: None,
    };
    let fact = NodeSpec {
        id: "self:preference:1".into(),
        node_type: "Preference".into(),
        title: "Dark mode".into(),
        summary: "Dark mode".into(),
        metadata: Map::new(),
        raw: Map::new(),
        owner: None,
        workspace_id: None,
        visibility: None,
    };
    writer.upsert_nodes(&[root, fact]).expect("upsert nodes");
    writer
        .upsert_edges(&[EdgeSpec {
            from_node: "self:preference:1".into(),
            to_node: "self:root".into(),
            edge_type: "PART_OF".into(),
            weight: 1.0,
            metadata: Map::new(),
            legacy_label: None,
        }])
        .expect("upsert PART_OF edge");

    assert!(writer
        .delete_node("self:preference:1")
        .expect("delete_node"));

    store
        .with_read_conn(|conn| {
            let v1_edges: i64 = conn.query_row(
                "SELECT COUNT(*) FROM edges WHERE from_node='self:preference:1' OR to_node='self:preference:1'",
                [],
                |r| r.get(0),
            )?;
            let v2_edges: i64 = conn.query_row(
                "SELECT COUNT(*) FROM edges_v2 WHERE source='self:preference:1' OR target='self:preference:1'",
                [],
                |r| r.get(0),
            )?;
            assert_eq!(v1_edges, 0, "PART_OF edge must be deleted from edges");
            assert_eq!(v2_edges, 0, "PART_OF edge must be deleted from edges_v2");
            Ok(())
        })
        .expect("verify PART_OF cascade");
}

#[test]
fn local_only_is_projected_reversibly_and_repaired_on_open() {
    let work = tempfile::tempdir().unwrap();
    let path = work.path().join("knowledge_graph.sqlite");
    let (store, writer) = open_writer(&path);
    writer
        .upsert_nodes(&[lattice_store_api::graph::NodeSpec {
            id: "sensitive".into(),
            node_type: "Document".into(),
            title: "Policy".into(),
            summary: "policy details".into(),
            ..Default::default()
        }])
        .unwrap();
    let check = |store: &Store, marked: bool| {
        store
            .with_read_conn(|conn| {
                for sql in [
                    "SELECT metadata_json FROM nodes WHERE id='sensitive'",
                    "SELECT attrs FROM nodes_v2 WHERE id='sensitive'",
                    "SELECT metadata_json FROM vector_embeddings WHERE item_id='sensitive'",
                ] {
                    let raw: String = conn.query_row(sql, [], |r| r.get(0))?;
                    let meta: Value = serde_json::from_str(&raw).unwrap();
                    assert_eq!(
                        meta.get("local_only"),
                        marked.then_some(&Value::Bool(true)),
                        "{sql}"
                    );
                    assert_eq!(
                        meta["local_only_reason"].as_str(),
                        marked.then_some("restricted"),
                        "{sql}"
                    );
                }
                Ok(())
            })
            .unwrap();
    };
    writer
        .set_node_sensitivity("sensitive", true, Some("restricted"))
        .unwrap();
    check(&store, true);
    writer
        .set_node_sensitivity("sensitive", false, None)
        .unwrap();
    check(&store, false);
    writer.write_txn(|txn| {
        txn.execute("UPDATE nodes SET metadata_json=json_set(metadata_json,'$.local_only',json('true'),'$.local_only_reason','restricted') WHERE id='sensitive'", [])?;
        Ok(())
    }).unwrap();
    drop(writer);
    drop(store);
    let (reopened, writer) = open_writer(&path);
    check(&reopened, true);
    writer.bootstrap().unwrap();
    check(&reopened, true);
}

use std::sync::Arc;

use lattice_base::store::Store;
use lattice_graph_store::graph_write::GraphWriter;
use lattice_graph_store::{read_epoch, read_outbox};
use lattice_store_api::graph::{EdgeSpec, NodeSpec};
use lattice_store_api::lifecycle::{KnowledgeLifecycleState, KnowledgeLifecycleUpdate};
use lattice_store_api::mutation::{GraphMutation, GraphWritePort, MutationBatch, StoreError};
use rusqlite::Connection;

fn node(id: &str) -> NodeSpec {
    NodeSpec {
        id: id.into(),
        node_type: "Concept".into(),
        title: id.into(),
        workspace_id: Some("w1".into()),
        ..NodeSpec::default()
    }
}

fn edge(from: &str, to: &str) -> EdgeSpec {
    EdgeSpec {
        from_node: from.into(),
        to_node: to.into(),
        edge_type: "RELATED_TO".into(),
        weight: 1.0,
        metadata: serde_json::Map::new(),
        legacy_label: None,
    }
}

fn open(dir: &std::path::Path) -> (GraphWriter, Connection) {
    let path = dir.join("knowledge_graph.sqlite");
    let store = Arc::new(Store::open(&path).expect("store"));
    let writer = GraphWriter::open(store, dir.join("blobs")).expect("writer");
    (writer, Connection::open(path).expect("reader"))
}

fn count(conn: &Connection, table: &str) -> i64 {
    conn.query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |row| {
        row.get(0)
    })
    .expect("count")
}

#[test]
fn a_batch_is_one_commit_whose_receipt_every_reader_can_wait_for() {
    let dir = tempfile::tempdir().expect("dir");
    let (writer, reader) = open(dir.path());
    let port: &dyn GraphWritePort = &writer;
    let before = read_epoch(&reader).expect("epoch").expect("sealed");

    let receipt = port
        .commit(&MutationBatch::overlay(
            [node("a"), node("b")],
            [edge("a", "b")],
        ))
        .expect("commit");

    let after = read_epoch(&reader).expect("epoch").expect("sealed");
    assert_eq!(receipt.epoch, after);
    assert_eq!(after.seq, before.seq + 1, "one batch is one commit");
    assert_eq!(receipt.applied.len(), 3);
    assert!(receipt.fence("w1").is_satisfied_by(&after));
    assert!(!receipt.fence("w1").is_satisfied_by(&before));
    let entry = read_outbox(&reader, before.seq, 10).expect("outbox");
    assert!(entry[0].affects("w1"));
}

#[test]
fn a_batch_that_fails_halfway_leaves_nothing_behind() {
    let dir = tempfile::tempdir().expect("dir");
    let (writer, reader) = open(dir.path());
    let before = read_epoch(&reader).expect("epoch");
    let mut batch = MutationBatch::overlay([node("a")], []);
    batch.mutations.push(GraphMutation::DeleteNode {
        node_id: "  ".into(),
    });

    let error = writer.commit(&batch).expect_err("refused");

    assert!(matches!(error, StoreError::Rejected(_)), "{error}");
    assert_eq!(count(&reader, "nodes"), 0);
    assert_eq!(count(&reader, "nodes_v2"), 0);
    assert_eq!(read_epoch(&reader).expect("epoch"), before);
}

#[test]
fn deletes_and_lifecycle_changes_say_whether_they_changed_anything() {
    let dir = tempfile::tempdir().expect("dir");
    let (writer, reader) = open(dir.path());
    writer
        .commit(&MutationBatch::overlay([node("a"), node("b")], []))
        .expect("seed");
    let retire = |id: &str| GraphMutation::UpdateLifecycle {
        node_id: id.into(),
        update: KnowledgeLifecycleUpdate {
            state: Some(KnowledgeLifecycleState::Deprecated),
            ..KnowledgeLifecycleUpdate::default()
        },
    };
    let delete = |id: &str| GraphMutation::DeleteNode { node_id: id.into() };

    let receipt = writer
        .commit(&MutationBatch {
            mutations: vec![retire("a"), retire("gone"), delete("b"), delete("b")],
        })
        .expect("commit");

    let changed: Vec<bool> = receipt.applied.iter().map(|one| one.changed).collect();
    assert_eq!(changed, [true, false, true, false]);
    assert_eq!(count(&reader, "nodes"), 1);
}

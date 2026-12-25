//! The word index only chooses which rows are read. Every search answers the same as when it
//! reads them all, which it does while the index misses even one row.

use std::sync::Arc;

use lattice_base::store::Store;
use lattice_graph_store::graph_write::GraphWriter;
use lattice_search::graph_reads::{relationship_search, RelationshipQuery};
use lattice_search::keyword::search;
use lattice_store_api::graph::{EdgeSpec, NodeSpec};
use serde_json::{json, Map, Value};

const UNRELATED: &str = "unrelated";

const TEXTS: [(&str, &str, &str); 8] = [
    (
        "Budget_2026 plan",
        "The 100% share of the budget",
        "quarter",
    ),
    ("BUDGET review", "Notes on \"quoted words\" here", "meeting"),
    ("출장비 정산 절차", "영수증을 첨부해 제출합니다", "총무팀"),
    ("회의록", "출장비 이야기를 나눔", "인사팀"),
    ("Straße und Café", "naïve façade", "ÉTÉ"),
    ("C:\\path\\file", "back\\slash and 'single'", "a*b AND c"),
    ("budgetX2026", "one wildcard away from the first", "none"),
    ("", "", "budget only in the details"),
];

const WORDS: [&str; 22] = [
    "budget",
    "Budget_2026",
    "100%",
    "%",
    "\"quoted",
    "quoted words",
    "출장비",
    "출장",
    "정산 절차",
    "총무팀",
    "straße",
    "CAFÉ",
    "été",
    "back\\slash",
    "'single'",
    "a*b AND",
    "wildcard",
    "details",
    "nothing like it",
    "note",
    "RELATES",
    "se",
];

fn map(value: Value) -> Map<String, Value> {
    value.as_object().cloned().unwrap_or_default()
}

fn library(indexed: bool) -> (tempfile::TempDir, Arc<Store>) {
    let dir = tempfile::tempdir().unwrap();
    let store = Arc::new(Store::open(&dir.path().join("graph.sqlite")).unwrap());
    let graph = GraphWriter::open(Arc::clone(&store), dir.path().join("blobs")).unwrap();
    let mut nodes: Vec<NodeSpec> = TEXTS
        .iter()
        .enumerate()
        .map(|(at, (title, summary, detail))| NodeSpec {
            id: format!("n{at}"),
            node_type: if at % 2 == 0 { "Document" } else { "Concept" }.into(),
            title: (*title).into(),
            summary: (*summary).into(),
            metadata: map(json!({ "detail": detail })),
            workspace_id: (at % 3 == 0).then(|| "acme".to_string()),
            ..NodeSpec::default()
        })
        .collect();
    nodes.push(NodeSpec {
        id: UNRELATED.into(),
        node_type: "Concept".into(),
        title: "zzz".into(),
        ..NodeSpec::default()
    });
    graph.upsert_nodes(&nodes).unwrap();
    let edges: Vec<EdgeSpec> = (0..TEXTS.len())
        .map(|at| EdgeSpec {
            from_node: format!("n{at}"),
            to_node: format!("n{}", (at + 3) % TEXTS.len()),
            edge_type: "RELATES_TO".into(),
            weight: 1.0 - at as f64 / 100.0,
            metadata: map(json!({ "why": format!("note {at}") })),
            legacy_label: None,
        })
        .collect();
    graph.upsert_edges(&edges).unwrap();
    graph
        .write_txn(|txn| {
            txn.execute_batch(
                "UPDATE nodes_v2 SET updated_at='2026-01-01T00:00:00', created_at='2026-01-01T00:00:00';
                 UPDATE nodes SET updated_at='2026-01-01T00:00:00';",
            )?;
            if !indexed {
                assert_eq!(
                    txn.execute("DELETE FROM node_fts WHERE node_id=?1", [UNRELATED])?,
                    1
                );
            }
            Ok(())
        })
        .unwrap();
    (dir, store)
}

fn found(payload: &Value, key: &str, fields: &[&str]) -> Vec<Vec<String>> {
    payload[key]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| fields.iter().map(|field| row[field].to_string()).collect())
        .collect()
}

#[test]
fn a_complete_index_changes_no_answer() {
    let (_indexed_dir, indexed) = library(true);
    let (_whole_dir, whole) = library(false);
    let team = Some(["acme".to_string()].into_iter().collect());
    let mut answers = 0;
    for word in WORDS {
        for scope in [None, team.clone()] {
            let words = |store: &Store| {
                store
                    .with_read_conn(|conn| search(conn, word, 30, scope.as_ref(), false))
                    .map(|out| found(&out, "matches", &["id"]))
                    .unwrap()
            };
            let links = |store: &Store| {
                let query = RelationshipQuery {
                    query: word.into(),
                    limit: 30,
                    allowed_workspaces: scope.clone(),
                    ..RelationshipQuery::default()
                };
                store
                    .with_read_conn(|conn| relationship_search(conn, &query))
                    .map(|out| found(&out, "relationships", &["type", "weight"]))
                    .unwrap()
            };
            let (few, all) = (words(&indexed), words(&whole));
            assert_eq!(few, all, "{word} {scope:?}");
            let (few_links, all_links) = (links(&indexed), links(&whole));
            assert_eq!(few_links, all_links, "{word} {scope:?}");
            answers += few.len() + few_links.len();
        }
    }
    assert!(answers > 60, "{answers}");
}

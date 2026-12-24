use std::time::Instant;

use super::*;

fn graph(nodes: usize, links_per_node: usize) -> Connection {
    let mut conn = Connection::open_in_memory().expect("open");
    conn.execute_batch(
        "CREATE TABLE nodes(id TEXT PRIMARY KEY, type TEXT, title TEXT, summary TEXT,
                            metadata_json TEXT, created_at TEXT, updated_at TEXT);
         CREATE TABLE edges(id TEXT PRIMARY KEY, from_node TEXT, to_node TEXT, type TEXT,
                            weight REAL, metadata_json TEXT, created_at TEXT);
         CREATE TABLE nodes_v2(id TEXT PRIMARY KEY, workspace_id TEXT, type TEXT);",
    )
    .expect("schema");
    let txn = conn.transaction().expect("transaction");
    for node in 0..nodes {
        let kind = ["Document", "Concept", "Task"][node % 3];
        txn.execute(
            "INSERT INTO nodes VALUES(?1, ?2, ?3, '', '{}', '', ?4)",
            rusqlite::params![
                format!("n{node:06}"),
                kind,
                format!("노드 {node}"),
                format!("2026-01-{:02}T00:00:00", 1 + node % 28),
            ],
        )
        .expect("node");
        for link in 1..=links_per_node {
            let near = (node / 50) * 50 + (node * 7 + link * 13) % 50;
            let to = if link == 3 {
                (node * 31 + 7) % nodes
            } else {
                near % nodes
            };
            txn.execute(
                "INSERT INTO edges VALUES(?1, ?2, ?3, 'mentions', ?4, '{}', '')",
                rusqlite::params![
                    format!("e{node}-{link}"),
                    format!("n{node:06}"),
                    format!("n{to:06}"),
                    1.0 / link as f64,
                ],
            )
            .expect("edge");
        }
    }
    txn.commit().expect("commit");
    conn
}

fn everything() -> Scope {
    Scope {
        allowed_workspaces: None,
        include_legacy_global: true,
    }
}

#[test]
fn every_column_describes_the_same_nodes_and_the_same_graph_has_the_same_places() {
    let conn = graph(600, 3);
    let whole = spatial_graph(&conn, &everything(), 5_000).expect("graph");
    assert_eq!(whole.ids.len(), 600);
    assert!(!whole.truncated);
    for length in [
        whole.labels.len(),
        whole.node_types.len(),
        whole.updated_at.len(),
        whole.communities.len(),
        whole.importance.len(),
        whole.positions.len() / 3,
    ] {
        assert_eq!(length, 600);
    }
    assert!(whole.positions.iter().all(|value| value.is_finite()));
    assert!(whole.links.iter().all(|node| *node < 600));
    assert!(whole.community_hulls.len() > 1);
    assert_eq!(whole.types.len(), 3);
    assert_eq!(
        whole,
        spatial_graph(&conn, &everything(), 5_000).expect("graph")
    );
    let part = spatial_graph(&conn, &everything(), 100).expect("graph");
    assert_eq!((part.ids.len(), part.truncated), (100, true));
    assert_ne!(part.snapshot_id, whole.snapshot_id);
}

#[test]
fn a_viewer_sees_only_the_nodes_of_the_workspace() {
    let conn = graph(30, 2);
    conn.execute_batch(
        "INSERT INTO nodes_v2 SELECT id, CASE WHEN id < 'n000010' THEN 'w1' ELSE 'w2' END, type
         FROM nodes;",
    )
    .expect("workspaces");
    let seen = spatial_graph(&conn, &Scope::for_workspace("w1"), 1_000).expect("graph");
    assert_eq!(seen.ids.len(), 10);
    assert!(seen.ids.iter().all(|id| id.as_str() < "n000010"));
}

#[test]
fn an_empty_graph_has_no_places() {
    let seen = spatial_graph(&graph(0, 0), &everything(), 10).expect("graph");
    assert!(seen.ids.is_empty() && seen.positions.is_empty() && seen.links.is_empty());
}

#[test]
#[ignore = "measures the largest graph in a release build"]
fn the_largest_graph_is_measured() {
    let conn = graph(100_000, 3);
    let start = Instant::now();
    let whole = spatial_graph(&conn, &everything(), MAX_SPATIAL_NODES).expect("graph");
    let took = start.elapsed();
    let bytes = serde_json::to_vec(&whole).expect("json").len();
    println!(
        "{} nodes, {} links, {} communities, {took:?}, {bytes} bytes",
        whole.ids.len(),
        whole.links.len() / 2,
        whole.community_hulls.len(),
    );
    assert_eq!(whole.ids.len(), 100_000);
}

use std::sync::Arc;

use super::*;
use crate::entity_resolution::{
    apply_entity_consolidation, resolve_entities_in_conn, EntityAliasBook,
};
use crate::graph_write::GraphWriter;
use lattice_base::store::Store;
use lattice_store_api::graph::{EdgeSpec, NodeSpec};

const TABLES: [&str; 6] = [
    "nodes",
    "nodes_v2",
    "edges",
    "edges_v2",
    "edge_occurrences",
    "entity_aliases",
];

struct Graph {
    writer: GraphWriter,
    _dir: tempfile::TempDir,
}

impl Graph {
    fn new(titles: &[&str]) -> Self {
        let dir = tempfile::tempdir().expect("dir");
        let store = Arc::new(Store::open(&dir.path().join("graph.sqlite")).expect("store"));
        let writer = GraphWriter::open(store, dir.path().join("blobs")).expect("writer");
        let graph = Self { writer, _dir: dir };
        let mut nodes: Vec<NodeSpec> = titles
            .iter()
            .enumerate()
            .map(|(at, title)| node(&format!("n{at}"), "Organization", title))
            .collect();
        nodes.extend((0..4).map(|at| node(&format!("doc{at}"), "Document", "보고서")));
        graph.writer.upsert_nodes(&nodes).expect("nodes");
        graph
    }

    fn link(&self, from: &str, to: &str, kind: &str) {
        self.writer
            .write_txn(|txn| {
                self.writer.upsert_edge(
                    txn,
                    &EdgeSpec {
                        from_node: from.into(),
                        to_node: to.into(),
                        edge_type: kind.into(),
                        weight: 1.0,
                        metadata: serde_json::Map::new(),
                        legacy_label: None,
                    },
                )
            })
            .expect("edge");
    }

    fn run<T>(
        &self,
        act: impl FnOnce(&mut Connection) -> Result<T, CoreError>,
    ) -> Result<T, CoreError> {
        self.writer.store().with_write_conn(act)
    }

    fn merge(&self, canonical: &str, duplicate: &str) -> Result<EntityMergeAuditRecord, CoreError> {
        self.run(|conn| {
            execute_audited_entity_merge(
                conn,
                "personal",
                canonical,
                duplicate,
                "me",
                "",
                json!({}),
            )
        })
    }

    fn undo(&self, merge: &EntityMergeAuditRecord, reject: bool) -> Result<(), CoreError> {
        self.run(|conn| {
            rollback_entity_merge_in_workspace(conn, "personal", &merge.merge_id, reject)
                .map(|_| ())
        })
    }

    fn rows(&self) -> Vec<String> {
        self.run(|conn| {
            ensure_entity_resolution_tables(conn)?;
            let mut rows = Vec::new();
            for table in TABLES {
                let mut all = conn.prepare(&format!("SELECT * FROM {table}"))?;
                let width = all.column_count();
                let mut found = all.query([])?;
                while let Some(row) = found.next()? {
                    let cells: Vec<String> = (0..width)
                        .map(|at| row.get_ref(at).map(|cell| format!("{cell:?}")))
                        .collect::<Result<_, _>>()?;
                    rows.push(format!("{table}|{}", cells.join("|")));
                }
            }
            rows.sort();
            Ok(rows)
        })
        .expect("rows")
    }

    fn proposed(&self) -> Vec<(String, String)> {
        self.run(|conn| evaluate_merge_candidates(conn, "personal"))
            .expect("candidates")
            .into_iter()
            .map(|pair| (pair.canonical_id, pair.duplicate_id))
            .collect()
    }

    fn clusters(&self) -> Vec<Vec<String>> {
        self.run(|conn| resolve_entities_in_conn(conn, None, &EntityAliasBook::new()))
            .expect("clusters")
            .into_iter()
            .map(|cluster| cluster.member_node_ids)
            .collect()
    }

    fn consolidate(&self) {
        self.writer
            .write_txn(|txn| {
                apply_entity_consolidation(txn, None, &EntityAliasBook::new(), "2026-12-24")
            })
            .expect("consolidate");
    }
}

fn node(id: &str, kind: &str, title: &str) -> NodeSpec {
    NodeSpec {
        id: id.into(),
        node_type: kind.into(),
        title: title.into(),
        workspace_id: Some("personal".into()),
        ..NodeSpec::default()
    }
}

fn reason<T: std::fmt::Debug>(result: Result<T, CoreError>) -> String {
    match result {
        Err(CoreError::InvalidRequest(reason)) => reason,
        other => panic!("expected a refusal, got {other:?}"),
    }
}

/// A fixed sequence of pseudo-random numbers, so that a failure repeats.
struct Dice(u64);

impl Dice {
    fn roll(&mut self, sides: usize) -> usize {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        usize::try_from(self.0 >> 33).expect("small") % sides
    }
}

#[test]
fn any_chain_of_merges_undone_in_reverse_gives_back_every_row() {
    let kinds = ["MENTIONS", "RELATED_TO", "DEPENDS_ON", "관련됨"];
    for seed in 0..25 {
        let mut dice = Dice(seed);
        let graph = Graph::new(&[
            "한빛번역",
            "한빛 번역",
            "㈜한빛번역",
            "새길",
            "새길번역",
            "가람",
        ]);
        for _ in 0..24 {
            let ends = [
                "n0", "n1", "n2", "n3", "n4", "n5", "doc0", "doc1", "doc2", "doc3",
            ];
            let (from, to) = (ends[dice.roll(10)], ends[dice.roll(10)]);
            if from != to {
                graph.link(from, to, kinds[dice.roll(4)]);
            }
        }
        if seed % 2 == 0 {
            graph.consolidate();
        }
        let mut states = vec![graph.rows()];
        let mut merges = Vec::new();
        for _ in 0..8 {
            let (keep, give) = (format!("n{}", dice.roll(6)), format!("n{}", dice.roll(6)));
            if let Ok(merge) = graph.merge(&keep, &give) {
                merges.push(merge);
                states.push(graph.rows());
            }
        }
        assert!(merges.len() > 1, "seed {seed}");
        while let Some(merge) = merges.pop() {
            assert_ne!(
                states.pop().as_ref(),
                states.last(),
                "a merge changes something"
            );
            graph.undo(&merge, false).expect("undo");
            assert_eq!(Some(&graph.rows()), states.last(), "seed {seed}");
        }
    }
}

#[test]
fn a_document_read_again_after_a_merge_does_not_fail_and_can_still_be_undone() {
    let graph = Graph::new(&["한빛번역", "한빛 번역"]);
    graph.link("doc0", "n1", "MENTIONS");
    let ends = |graph: &Graph| {
        graph
            .run(|conn| {
                let mut found = Vec::new();
                for sql in [
                    "SELECT to_node FROM edges WHERE from_node = 'doc0'",
                    "SELECT target FROM edges_v2 WHERE source = 'doc0'",
                ] {
                    let mut statement = conn.prepare(sql)?;
                    for row in statement.query_map([], |row| row.get::<_, String>(0))? {
                        found.push(row?);
                    }
                }
                Ok(found)
            })
            .expect("ends")
    };
    let merge = graph.merge("n0", "n1").expect("merge");
    assert_eq!(ends(&graph), ["n0", "n0"]);
    graph.link("doc0", "n1", "MENTIONS");
    assert_eq!(
        ends(&graph),
        ["n0", "n0"],
        "it stays with the merged entity"
    );
    graph.undo(&merge, true).expect("undo");
    assert_eq!(ends(&graph), ["n1", "n1"]);
}

#[test]
fn merges_that_build_on_each_other_are_undone_from_the_last() {
    let graph = Graph::new(&["한빛번역", "한빛 번역", "한빛번역㈜"]);
    graph.link("doc0", "n2", "MENTIONS");
    let first = graph.merge("n1", "n2").expect("first");
    let second = graph.merge("n0", "n1").expect("second");
    assert_eq!(reason(graph.undo(&first, false)), "entity.later_merge");
    assert_eq!(reason(graph.merge("n1", "n0")), "entity.merged_already");
    graph.undo(&second, false).expect("second back");
    graph.undo(&first, false).expect("first back");
    assert_eq!(reason(graph.undo(&first, false)), "entity.undone_already");
}

#[test]
fn a_rejected_pair_is_never_proposed_linked_or_merged_again() {
    let graph = Graph::new(&["한빛번역", "한빛 번역", "한빛-번역"]);
    graph.consolidate();
    assert_eq!(graph.clusters().iter().map(Vec::len).max(), Some(3));
    graph
        .run(|conn| reject_entity_pair(conn, "personal", "n1", "n0", "다른 회사"))
        .expect("reject");
    for _ in 0..2 {
        assert!(!graph.proposed().contains(&("n0".into(), "n1".into())));
        for cluster in graph.clusters() {
            assert!(!(cluster.contains(&"n0".into()) && cluster.contains(&"n1".into())));
        }
        assert_eq!(reason(graph.merge("n0", "n1")), "entity.rejected_before");
        graph.consolidate();
    }

    let through = graph.merge("n2", "n1").expect("merge the third");
    assert!(graph.proposed().is_empty(), "n2 now stands for n1");
    assert_eq!(reason(graph.merge("n0", "n2")), "entity.rejected_before");
    graph.undo(&through, false).expect("undo");
    assert!(graph.proposed().contains(&("n0".into(), "n2".into())));

    graph
        .run(|conn| withdraw_entity_rejection(conn, "personal", "n0", "n1"))
        .expect("withdraw");
    assert!(graph.proposed().contains(&("n0".into(), "n1".into())));
}

#[test]
fn only_two_entities_of_the_workspace_can_be_merged() {
    let graph = Graph::new(&["한빛번역", "새길"]);
    for (keep, give, expected) in [
        ("n0", "n0", "entity.same_entity"),
        ("n0", "doc0", "entity.not_an_entity"),
        ("n0", "없음", "entity.not_found"),
    ] {
        assert_eq!(reason(graph.merge(keep, give)), expected);
    }
}

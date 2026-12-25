//! The word search and the relationship search read few rows. On random stores they answer as
//! statements that read every row do.

use std::sync::Arc;

use lattice_base::store::Store;
use lattice_graph_store::graph_write::GraphWriter;
use lattice_store_api::graph::{EdgeSpec, NodeSpec};
use serde_json::json;

use super::*;
use crate::graph_reads::{relationships, RelationshipQuery};

const WORDS: [&str; 12] = [
    "budget",
    "plan",
    "review",
    "예산",
    "회의",
    "계약서",
    "ledger",
    "orbit",
    "초안",
    "note",
    "ab",
    "검토",
];
const KINDS: [&str; 5] = [
    "MENTIONS",
    "RELATES_TO",
    "SUPERSEDES",
    "예산 근거",
    "note of",
];

struct Dice(u64);

impl Dice {
    fn below(&mut self, limit: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 20) as usize % limit
    }

    fn words(&mut self, count: usize) -> String {
        (0..count)
            .map(|_| WORDS[self.below(WORDS.len())])
            .collect::<Vec<_>>()
            .join(" ")
    }
}

fn library(dice: &mut Dice) -> (tempfile::TempDir, Arc<Store>) {
    let dir = tempfile::tempdir().unwrap();
    let store = Arc::new(Store::open(&dir.path().join("graph.sqlite")).unwrap());
    let graph = GraphWriter::open(Arc::clone(&store), dir.path().join("blobs")).unwrap();
    let count = 15 + dice.below(60);
    let nodes: Vec<NodeSpec> = (0..count)
        .map(|at| {
            let (title, summary) = (1 + dice.below(3), dice.below(3));
            NodeSpec {
                id: format!("n{at}"),
                node_type: ["Document", "Concept"][dice.below(2)].into(),
                title: dice.words(title),
                summary: dice.words(summary),
                workspace_id: (dice.below(3) == 0).then(|| "acme".to_string()),
                ..NodeSpec::default()
            }
        })
        .collect();
    graph.upsert_nodes(&nodes).unwrap();
    let edges: Vec<EdgeSpec> = (0..count * 2)
        .map(|_| EdgeSpec {
            from_node: format!("n{}", dice.below(count)),
            to_node: format!("n{}", dice.below(count)),
            edge_type: KINDS[dice.below(KINDS.len())].into(),
            weight: [1.0, 0.5, 0.25][dice.below(3)],
            metadata: match dice.below(3) {
                0 => json!({ "why": dice.words(1) })
                    .as_object()
                    .cloned()
                    .unwrap(),
                _ => Map::new(),
            },
            legacy_label: None,
        })
        .collect();
    graph.upsert_edges(&edges).unwrap();
    let days = 1 + dice.below(4);
    graph
        .write_txn(|txn| {
            txn.execute(
                "UPDATE nodes_v2 SET updated_at='2026-01-0' || (1 + rowid % ?1)",
                [days as i64],
            )?;
            txn.execute(
                "UPDATE edges_v2 SET created_at='2026-01-0' || (1 + rowid % ?1)",
                [days as i64],
            )?;
            Ok(())
        })
        .unwrap();
    (dir, store)
}

fn linked_in_full(conn: &Connection, request: &RelationshipQuery) -> Vec<String> {
    let like = format!("%{}%", request.query);
    let mut statement = conn
        .prepare(
            "SELECT e.id FROM kgv2_edges e
             JOIN kgv2_nodes src ON src.id=e.from_node JOIN kgv2_nodes dst ON dst.id=e.to_node
             WHERE e.type LIKE ?2 AND (e.type LIKE ?1 OR e.metadata_json LIKE ?1
               OR src.title LIKE ?1 OR dst.title LIKE ?1
               OR src.summary LIKE ?1 OR dst.summary LIKE ?1)
             ORDER BY +e.weight DESC, e.created_at DESC, e.id LIMIT ?3",
        )
        .unwrap();
    let rows = statement
        .query_map(
            rusqlite::params![
                like,
                format!("%{}%", request.relationship_type),
                request.limit
            ],
            |row| row.get(0),
        )
        .unwrap();
    rows.map(Result::unwrap).collect()
}

fn worded_in_full(
    conn: &Connection,
    query: &str,
    source: &NodeSource<'_>,
    limit: i64,
) -> Vec<String> {
    let Some(expression) = node_terms::expression(query) else {
        return Vec::new();
    };
    let within = match source.condition {
        "" => String::new(),
        condition => format!(" AND ({condition})"),
    };
    let sql = format!(
        "SELECT {NODE_COLUMNS_N} FROM node_terms
         JOIN node_term_docs d ON d.doc = node_terms.rowid
         JOIN {} n ON n.id = d.node_id {}
         WHERE node_terms MATCH ?{within}
         ORDER BY bm25(node_terms, {TITLE_WEIGHT:?}, {TAGS_WEIGHT:?}, {SUMMARY_WEIGHT:?}),
                  n.updated_at DESC, n.id ASC LIMIT ?",
        source.table, source.join
    );
    let bound = std::iter::once(SqlValue::Text(expression))
        .chain(source.params.iter().cloned())
        .chain(std::iter::once(SqlValue::Integer(limit)))
        .collect();
    let rows = query_nodes(conn, &sql, bound).unwrap();
    rows.into_iter().map(|row| row.id).collect()
}

#[test]
fn searches_that_read_less_answer_the_same() {
    let mut dice = Dice(0x51DE);
    let (mut linked, mut worded) = (0, 0);
    for round in 0..40 {
        let (_dir, store) = library(&mut dice);
        for _ in 0..12 {
            let words = 1 + dice.below(2);
            let query = match dice.below(8) {
                0 => "MENTIONS".to_string(),
                1 => "why".to_string(),
                2 => "{}".to_string(),
                3 => "bud_et%".to_string(),
                4 => "absent words".to_string(),
                _ => dice.words(words),
            };
            let limit = [1, 3, 10, 200][dice.below(4)];
            let request = RelationshipQuery {
                query: query.clone(),
                relationship_type: ["", "", "", "relates"][dice.below(4)].into(),
                limit,
                ..RelationshipQuery::default()
            };
            let scope = Scope {
                allowed_workspaces: (dice.below(2) == 0)
                    .then(|| BTreeSet::from(["acme".to_string()])),
                include_legacy_global: dice.below(3) == 0,
            };
            store
                .with_read_conn(|conn| {
                    let expected = linked_in_full(conn, &request);
                    let absent = find(
                        conn,
                        &query,
                        10,
                        None,
                        false,
                        KeywordRanking::Legacy,
                        &SharedWords::default(),
                    )?
                    .absent;
                    for few in [0, 1, 3, 12, 400] {
                        let answer = relationships(conn, &request, absent, few)?;
                        let ids: Vec<&str> = answer["relationships"]
                            .as_array()
                            .unwrap()
                            .iter()
                            .map(|edge| edge["id"].as_str().unwrap())
                            .collect();
                        assert_eq!(ids, expected, "{round} few={few} {request:?}");
                    }
                    linked += expected.len();

                    let schema = detect_nodes_v2_schema(conn)?;
                    let parts = build_node_scope_sql(schema, "n", &scope, true);
                    let source = NodeSource {
                        table: "kgv2_nodes",
                        join: parts.join_clause,
                        condition: parts.where_clause.strip_prefix("WHERE ").unwrap_or(""),
                        params: &parts.params,
                    };
                    if !query.is_ascii() {
                        let rows = {
                            let scored = Scores::default().all(conn, &query)?;
                            worded_nodes(conn, &scored, &source, limit)?
                        };
                        let ids: Vec<String> = rows.into_iter().map(|row| row.id).collect();
                        let expected = worded_in_full(conn, &query, &source, limit);
                        assert_eq!(ids, expected, "{round} {query} {scope:?} {limit}");
                        worded += ids.len();
                    }
                    Ok(())
                })
                .unwrap();
        }
    }
    assert!(linked > 1_000 && worded > 300, "{linked} {worded}");
}

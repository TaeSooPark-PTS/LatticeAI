//! A graph search reads the text of a node only when it shows the node. Its answer is the same as
//! that of a search which reads every neighbour in full.

use std::collections::{BTreeSet, HashMap};

use lattice_base::pytext::round6;
use lattice_search::graph_reads::{
    relationship_search, traverse, RelationshipQuery, TraverseOptions,
};
use lattice_search::keyword::{search_ranked, KeywordRanking};
use lattice_search::service::{clean, graph_search, scope_matches, GraphSearchOptions, Scope};
use rusqlite::Connection;
use serde_json::{json, Value};

struct Dice(u64);

impl Dice {
    fn below(&mut self, limit: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 20) as usize % limit
    }
}

const WORDS: [&str; 10] = [
    "budget", "plan", "garden", "review", "예산", "회의", "ledger", "orbit", "계약", "note",
];

fn store(dice: &mut Dice) -> Connection {
    let conn = Connection::open_in_memory().unwrap();
    conn.execute_batch(
        "CREATE TABLE nodes(id TEXT PRIMARY KEY, type TEXT, title TEXT, summary TEXT,
                            metadata_json TEXT, updated_at TEXT);
         CREATE TABLE edges(id TEXT PRIMARY KEY, from_node TEXT, to_node TEXT, type TEXT,
                            weight REAL, metadata_json TEXT, created_at TEXT);
         CREATE TABLE nodes_v2(id TEXT PRIMARY KEY, workspace_id TEXT);",
    )
    .unwrap();
    let nodes = 20 + dice.below(120);
    for n in 0..nodes {
        let title = format!("{} {}", WORDS[dice.below(10)], WORDS[dice.below(10)]);
        let summary = (dice.below(4) > 0).then(|| format!("about {}", WORDS[dice.below(10)]));
        let metadata = ["{}", "{\"k\":1}", "{\"tags\":[\"plan\"]}"][dice.below(3)];
        let changed = (dice.below(9) > 0).then(|| format!("2026-01-{:02}", 1 + dice.below(6)));
        conn.execute(
            "INSERT INTO nodes VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            rusqlite::params![
                format!("n{n}"),
                ["Document", "Concept", "Task"][dice.below(3)],
                title,
                summary,
                metadata,
                changed
            ],
        )
        .unwrap();
        if dice.below(12) > 0 {
            let workspace = [Some("w1"), Some("w1"), Some("w2"), None][dice.below(4)];
            conn.execute(
                "INSERT INTO nodes_v2 VALUES (?1, ?2)",
                rusqlite::params![format!("n{n}"), workspace],
            )
            .unwrap();
        }
    }
    for n in 0..nodes * 4 {
        let hub = dice.below(3) == 0;
        let from = if hub {
            dice.below(3)
        } else {
            dice.below(nodes)
        };
        conn.execute(
            "INSERT INTO edges VALUES (?1, ?2, ?3, ?4, ?5, ?6, '2026-02-01')",
            rusqlite::params![
                format!("e{n}"),
                format!("n{from}"),
                format!("n{}", dice.below(nodes + 2)),
                ["mentions", "plan_of", "CONTAINS"][dice.below(3)],
                dice.below(4) as f64 / 2.0,
                ["{}", "{\"note\":\"budget\"}"][usize::from(dice.below(10) == 0)],
            ],
        )
        .unwrap();
    }
    conn
}

/// The same search, with each neighbourhood read in full.
fn in_full(conn: &Connection, query: &str, options: &GraphSearchOptions) -> Value {
    let scope = &options.scope;
    let direct = search_ranked(
        conn,
        query,
        options.limit.max(10),
        scope.allowed_workspaces.as_ref(),
        scope.include_legacy_global,
        options.keyword_ranking,
    )
    .unwrap();
    let mut order: Vec<(Value, f64, Vec<Value>)> = Vec::new();
    let mut places: HashMap<String, usize> = HashMap::new();
    let mut add = |node: &Value, score: f64, context: Value| {
        let id = node["id"].as_str().unwrap().to_string();
        let place = *places.entry(id).or_insert_with(|| {
            order.push((node.clone(), 0.0, Vec::new()));
            order.len() - 1
        });
        order[place].1 = order[place].1.max(score);
        order[place].2.push(context);
    };
    for (index, item) in direct["matches"].as_array().unwrap().iter().enumerate() {
        let rank = index as f64 + 1.0;
        add(item, 1.0 / rank, json!({ "reason": "direct_match" }));
        let start = item["id"].as_str().unwrap();
        let walk = TraverseOptions {
            depth: options.expand_depth,
            limit: options.limit * 3,
            allowed_workspaces: scope.allowed_workspaces.clone(),
            include_legacy_global: scope.include_legacy_global,
        };
        let around = traverse(conn, start, &walk).unwrap();
        for node in around["nodes"].as_array().unwrap() {
            if node["id"] == start {
                continue;
            }
            let link = around["edges"].as_array().unwrap().iter().find(|edge| {
                let ends = [&edge["from"], &edge["to"]];
                ends.contains(&&json!(start)) && ends.contains(&&node["id"])
            });
            let mut context = json!({ "reason": "neighbor_expansion" });
            if let Some(link) = link {
                let mut link = link.clone();
                link.as_object_mut().unwrap().remove("metadata");
                context["relationship"] = link;
            }
            add(node, 0.45 / rank, context);
        }
    }
    let related = RelationshipQuery {
        query: query.into(),
        limit: options.limit,
        allowed_workspaces: scope.allowed_workspaces.clone(),
        include_legacy_global: scope.include_legacy_global,
        ..RelationshipQuery::default()
    };
    let related = relationship_search(conn, &related).unwrap();
    for (index, link) in related["relationships"]
        .as_array()
        .unwrap()
        .iter()
        .enumerate()
    {
        for side in ["source", "target"] {
            let context = json!({
                "reason": "relationship_match",
                "relationship": {
                    "id": link["id"], "type": link["type"], "weight": link["weight"],
                    "from": link["source"]["id"], "to": link["target"]["id"],
                },
            });
            add(&link[side], 0.75 / (index as f64 + 1.0), context);
        }
    }
    order.sort_by(|a, b| b.1.total_cmp(&a.1));
    order.truncate(options.limit as usize);
    let matches = order
        .into_iter()
        .enumerate()
        .map(|(index, (node, score, context))| {
            json!({
                "id": node["id"], "node_id": node["id"], "item_type": "node",
                "type": node["type"], "title": node["title"],
                "summary": clean(node.get("summary")),
                "score": round6(score), "sources": ["graph"],
                "source_scores": { "graph": round6(score) },
                "metadata": node["metadata"], "updated_at": node["updated_at"],
                "graph_context": context, "rank": index + 1,
            })
        })
        .collect();
    json!({
        "query": query, "mode": "graph", "expand_depth": options.expand_depth,
        "matches": scope_matches(conn, matches, scope).unwrap(),
    })
}

#[test]
fn a_search_that_reads_less_answers_the_same() {
    let mut dice = Dice(0x5EED);
    let mut with_neighbours = 0;
    for round in 0..150 {
        let conn = store(&mut dice);
        let scope = match dice.below(4) {
            0 => Scope::default(),
            1 => Scope::for_workspace("w2"),
            2 => Scope {
                allowed_workspaces: Some(BTreeSet::from(["w1".to_string()])),
                include_legacy_global: true,
            },
            _ => Scope::for_workspace("w1"),
        };
        let options = GraphSearchOptions {
            limit: [3, 10, 30][dice.below(3)],
            expand_depth: 1 + dice.below(3) as i64,
            scope,
            keyword_ranking: [KeywordRanking::Legacy, KeywordRanking::Relevance][dice.below(2)],
        };
        let query = [WORDS[dice.below(10)], WORDS[dice.below(10)]][..1 + dice.below(2)].join(" ");
        let found = graph_search(&conn, &query, &options).unwrap();
        assert_eq!(found, in_full(&conn, &query, &options), "{round}: {query}");
        with_neighbours += usize::from(found.to_string().contains("neighbor_expansion"));
    }
    assert!(with_neighbours > 100, "{with_neighbours}");
}

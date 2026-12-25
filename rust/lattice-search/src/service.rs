use std::collections::{BTreeSet, HashMap};
use std::rc::Rc;

use lattice_base::embeddings::LocalEmbeddingModel;
use lattice_base::pytext::{clean_text, round6, truncate_chars};
use lattice_base::store::CoreError;
use lattice_graph_store::read::filter_scoped_nodes;
use rusqlite::Connection;
use serde_json::{Map, Value};

use crate::graph_reads::{relationships, RelationshipQuery};
use crate::keyword::{KeywordRanking, SharedWords, Words};
use crate::linked;
use crate::neighbours::{node_texts, Link, Neighbourhoods};
use crate::shape::{py_str, truthy};

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Scope {
    pub allowed_workspaces: Option<BTreeSet<String>>,
    pub include_legacy_global: bool,
}

impl Scope {
    pub fn for_workspace(workspace_id: impl Into<String>) -> Self {
        let mut allowed = BTreeSet::new();
        allowed.insert(workspace_id.into());
        Self {
            allowed_workspaces: Some(allowed),
            include_legacy_global: false,
        }
    }

    pub(crate) fn allowed(&self) -> Option<&BTreeSet<String>> {
        self.allowed_workspaces.as_ref()
    }
}

pub fn clean(value: Option<&Value>) -> String {
    let text = match value {
        Some(Value::String(text)) => text.clone(),
        Some(other) if truthy(other) => py_str(other),
        _ => String::new(),
    };
    truncate_chars(&clean_text(&text), 1000)
}

fn metadata_of(item: &Value) -> Value {
    match item.get("metadata") {
        Some(value) if truthy(value) => value.clone(),
        _ => Value::Object(Map::new()),
    }
}

fn field(item: &Value, key: &str) -> Value {
    item.get(key).cloned().unwrap_or(Value::Null)
}

/// Keeps the matches whose node the scope may read. A chunk is as visible as its document.
pub fn scope_matches(
    conn: &Connection,
    matches: Vec<Value>,
    scope: &Scope,
) -> Result<Vec<Value>, CoreError> {
    filter_scoped_nodes(
        conn,
        matches,
        scope.allowed(),
        scope.include_legacy_global,
        |item| {
            let text = |key: &str| item.get(key).and_then(Value::as_str).unwrap_or_default();
            match text("node_id") {
                document if text("item_type") == "chunk" && !document.is_empty() => document,
                _ => text("id"),
            }
            .to_string()
        },
    )
}

pub fn keyword_search(
    conn: &Connection,
    query: &str,
    limit: i64,
    scope: &Scope,
) -> Result<Value, CoreError> {
    keyword_search_ranked(conn, query, limit, scope, KeywordRanking::Legacy)
}

pub fn keyword_search_ranked(
    conn: &Connection,
    query: &str,
    limit: i64,
    scope: &Scope,
    ranking: KeywordRanking,
) -> Result<Value, CoreError> {
    let words = word_matches(conn, query, limit, scope, ranking, &SharedWords::default())?;
    keyword_answer(conn, query, &words.found, scope)
}

/// The nodes that match the words of `query`, before they are shaped for one channel.
pub(crate) fn word_matches(
    conn: &Connection,
    query: &str,
    limit: i64,
    scope: &Scope,
    ranking: KeywordRanking,
    shared: &SharedWords,
) -> Result<Words, CoreError> {
    crate::keyword::find(
        conn,
        query,
        limit,
        scope.allowed(),
        scope.include_legacy_global,
        ranking,
        shared,
    )
}

pub(crate) fn keyword_answer(
    conn: &Connection,
    query: &str,
    words: &Value,
    scope: &Scope,
) -> Result<Value, CoreError> {
    let mut matches = Vec::new();
    for (index, item) in words["matches"]
        .as_array()
        .into_iter()
        .flatten()
        .enumerate()
    {
        let rank = index + 1;
        let score = round6(1.0 / rank as f64);
        let mut out = Map::new();
        out.insert("id".into(), field(item, "id"));
        out.insert("node_id".into(), field(item, "id"));
        out.insert("item_type".into(), Value::String("node".into()));
        out.insert("type".into(), field(item, "type"));
        out.insert("title".into(), field(item, "title"));
        out.insert("summary".into(), Value::String(clean(item.get("summary"))));
        out.insert("score".into(), Value::from(score));
        out.insert("rank".into(), Value::from(rank));
        out.insert("sources".into(), Value::Array(vec!["keyword".into()]));
        let mut source_scores = Map::new();
        source_scores.insert("keyword".into(), Value::from(score));
        out.insert("source_scores".into(), Value::Object(source_scores));
        out.insert("metadata".into(), metadata_of(item));
        out.insert("updated_at".into(), field(item, "updated_at"));
        matches.push(Value::Object(out));
    }
    let mut result = Map::new();
    result.insert("query".into(), Value::String(query.to_string()));
    result.insert("mode".into(), Value::String("keyword".into()));
    result.insert(
        "matches".into(),
        Value::Array(scope_matches(conn, matches, scope)?),
    );
    Ok(Value::Object(result))
}

fn format_vector_service_payload(
    conn: &Connection,
    query: &str,
    payload: &Value,
    scope: &Scope,
) -> Result<Value, CoreError> {
    let mut matches = Vec::new();
    for (index, item) in payload["matches"]
        .as_array()
        .into_iter()
        .flatten()
        .enumerate()
    {
        let raw = item.get("score").and_then(Value::as_f64).unwrap_or(0.0);
        let score = round6(raw);
        let mut out = Map::new();
        out.insert("id".into(), field(item, "id"));
        out.insert("node_id".into(), field(item, "node_id"));
        out.insert("item_type".into(), field(item, "item_type"));
        out.insert("type".into(), field(item, "type"));
        out.insert("title".into(), field(item, "title"));
        out.insert("summary".into(), Value::String(clean(item.get("summary"))));
        out.insert("score".into(), Value::from(score));
        out.insert("rank".into(), Value::from(index + 1));
        out.insert("sources".into(), Value::Array(vec!["vector".into()]));
        let mut source_scores = Map::new();
        source_scores.insert("vector".into(), Value::from(score));
        out.insert("source_scores".into(), Value::Object(source_scores));
        out.insert("metadata".into(), metadata_of(item));
        out.insert("updated_at".into(), field(item, "updated_at"));
        matches.push(Value::Object(out));
    }
    let mut result = Map::new();
    result.insert("query".into(), Value::String(query.to_string()));
    result.insert("mode".into(), Value::String("vector".into()));
    result.insert("embedding_model".into(), field(payload, "embedding_model"));
    result.insert("embedding_dim".into(), field(payload, "embedding_dim"));
    if let Some(status) = payload.get("provider_status").filter(|v| v.is_string()) {
        result.insert("provider_status".into(), status.clone());
    }
    if let Some(reindex) = payload.get("reindex_required").filter(|v| v.is_boolean()) {
        result.insert("reindex_required".into(), reindex.clone());
    }
    if let Some(models) = payload.get("stored_models").filter(|v| v.is_array()) {
        result.insert("stored_models".into(), models.clone());
    }
    if let Some(note) = payload.get("alignment_note").filter(|v| v.is_string()) {
        result.insert("alignment_note".into(), note.clone());
    }
    result.insert(
        "matches".into(),
        Value::Array(scope_matches(conn, matches, scope)?),
    );
    if let Some(recall) = payload.get("recall").filter(|value| value.is_object()) {
        result.insert("recall".into(), recall.clone());
    }
    if let Some(freshness) = payload.get("freshness") {
        result.insert("freshness".into(), freshness.clone());
    }
    Ok(Value::Object(result))
}

pub fn vector_search(
    conn: &Connection,
    model: &LocalEmbeddingModel,
    query: &str,
    limit: i64,
    min_score: f64,
    scope: &Scope,
    include_historical: bool,
) -> Result<Value, CoreError> {
    vector_search_aligned_service(
        conn,
        crate::vector::VectorQueryInput::Model(model),
        query,
        limit,
        min_score,
        scope,
        include_historical,
    )
}

pub fn vector_search_aligned_service(
    conn: &Connection,
    query_input: crate::vector::VectorQueryInput<'_>,
    query: &str,
    limit: i64,
    min_score: f64,
    scope: &Scope,
    include_historical: bool,
) -> Result<Value, CoreError> {
    let options = crate::vector::VectorSearchOptions {
        limit,
        min_score,
        scope: Some(scope),
        include_historical,
    };
    let payload = crate::vector::vector_search_aligned(conn, query_input, query, &options)?;
    format_vector_service_payload(conn, query, &payload, scope)
}

#[derive(Debug, Clone)]
pub struct GraphSearchOptions {
    pub limit: i64,
    pub expand_depth: i64,
    pub scope: Scope,
    pub keyword_ranking: KeywordRanking,
}

impl GraphSearchOptions {
    fn shown(&self) -> i64 {
        if self.limit == 0 { 30 } else { self.limit }.clamp(1, 100)
    }

    /// How many word matches the search starts from.
    pub(crate) fn word_limit(&self) -> i64 {
        self.shown().max(10)
    }
}

impl Default for GraphSearchOptions {
    fn default() -> Self {
        Self {
            limit: 30,
            expand_depth: 1,
            scope: Scope::default(),
            keyword_ranking: KeywordRanking::Legacy,
        }
    }
}

/// What a search result says about a node.
struct NodeText {
    node_type: Value,
    title: Value,
    summary: String,
    metadata: Value,
    updated_at: Value,
}

impl NodeText {
    fn of(node: &Value) -> Self {
        Self {
            node_type: field(node, "type"),
            title: field(node, "title"),
            summary: clean(node.get("summary")),
            metadata: metadata_of(node),
            updated_at: field(node, "updated_at"),
        }
    }
}

struct Candidate {
    id: String,
    /// `None` until the node is known to be shown.
    text: Option<NodeText>,
    score: f64,
    reasons: Vec<(&'static str, Option<Rc<Link>>)>,
}

impl Candidate {
    fn context(&self) -> Vec<Value> {
        self.reasons
            .iter()
            .map(|(reason, link)| match link {
                None => serde_json::json!({ "reason": reason }),
                Some(link) => serde_json::json!({
                    "reason": reason,
                    "relationship": {
                        "id": link.id,
                        "type": link.link_type,
                        "weight": link.weight,
                        "from": link.from,
                        "to": link.to,
                    },
                }),
            })
            .collect()
    }
}

#[derive(Default)]
struct Accumulator {
    order: Vec<Candidate>,
    index: HashMap<String, usize>,
}

impl Accumulator {
    fn add(
        &mut self,
        id: &str,
        text: impl FnOnce() -> Option<NodeText>,
        score: f64,
        reason: &'static str,
        link: Option<Rc<Link>>,
    ) {
        if id.is_empty() {
            return;
        }
        let position = match self.index.get(id) {
            Some(position) => *position,
            None => {
                self.order.push(Candidate {
                    id: id.to_string(),
                    text: text(),
                    score: 0.0,
                    reasons: Vec::new(),
                });
                self.index.insert(id.to_string(), self.order.len() - 1);
                self.order.len() - 1
            }
        };
        let candidate = &mut self.order[position];
        candidate.score = candidate.score.max(score);
        candidate.reasons.push((reason, link));
    }

    /// The best `limit` candidates, with their texts.
    fn best(self, conn: &Connection, limit: usize) -> Result<Vec<Candidate>, CoreError> {
        let mut best = self.order;
        best.sort_by(|a, b| {
            b.score
                .partial_cmp(&a.score)
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        best.truncate(limit);
        let unread: Vec<&str> = best
            .iter()
            .filter(|candidate| candidate.text.is_none())
            .map(|candidate| candidate.id.as_str())
            .collect();
        let texts = node_texts(conn, &unread)?;
        for candidate in &mut best {
            if candidate.text.is_none() {
                candidate.text = texts.get(&candidate.id).map(NodeText::of);
            }
        }
        best.retain(|candidate| candidate.text.is_some());
        Ok(best)
    }
}

fn node_id(node: &Value) -> String {
    node.get("id")
        .filter(|value| truthy(value))
        .map(py_str)
        .unwrap_or_default()
}

pub fn graph_search(
    conn: &Connection,
    query: &str,
    options: &GraphSearchOptions,
) -> Result<Value, CoreError> {
    let words = word_matches(
        conn,
        query,
        options.word_limit(),
        &options.scope,
        options.keyword_ranking,
        &SharedWords::default(),
    )?;
    graph_answer(conn, query, options, &words)
}

/// Follows the graph from the nodes that match the words of the question.
pub(crate) fn graph_answer(
    conn: &Connection,
    query: &str,
    options: &GraphSearchOptions,
    direct: &Words,
) -> Result<Value, CoreError> {
    let limit = options.shown();
    let expand_depth = if options.expand_depth == 0 {
        1
    } else {
        options.expand_depth
    }
    .clamp(0, 3);
    let scope = &options.scope;

    let absent = direct.absent && direct.found["query"] == query.trim();
    let relationships = relationships(
        conn,
        &RelationshipQuery {
            query: query.to_string(),
            limit,
            allowed_workspaces: scope.allowed_workspaces.clone(),
            include_legacy_global: scope.include_legacy_global,
            ..RelationshipQuery::default()
        },
        absent,
        linked::FEW,
    )?;

    let mut found = Accumulator::default();
    let depth = expand_depth;
    let mut around = Neighbourhoods::new(conn, scope, depth, (limit * 3) as usize);
    for (index, item) in direct.found["matches"]
        .as_array()
        .into_iter()
        .flatten()
        .enumerate()
    {
        let rank = index as f64 + 1.0;
        let start = node_id(item);
        let text = || Some(NodeText::of(item));
        found.add(&start, text, 1.0 / rank, "direct_match", None);
        if depth <= 0 {
            continue;
        }
        for near in around.around(&start).unwrap_or_default() {
            found.add(
                &near.id,
                || None,
                0.45 / rank,
                "neighbor_expansion",
                near.link,
            );
        }
    }
    for (index, relationship) in relationships["relationships"]
        .as_array()
        .into_iter()
        .flatten()
        .enumerate()
    {
        let score = 0.75 / (index as f64 + 1.0);
        let [from, to] = ["source", "target"].map(|side| field(relationship, side));
        let link = Rc::new(Link {
            id: field(relationship, "id"),
            link_type: field(relationship, "type"),
            weight: field(relationship, "weight"),
            from: node_id(&from),
            to: node_id(&to),
        });
        for node in [&from, &to] {
            let text = || Some(NodeText::of(node));
            let link = Some(Rc::clone(&link));
            found.add(&node_id(node), text, score, "relationship_match", link);
        }
    }

    let matches: Vec<Value> = found
        .best(conn, limit as usize)?
        .into_iter()
        .enumerate()
        .filter_map(|(index, candidate)| {
            let score = round6(candidate.score);
            let context = candidate.context();
            let text = candidate.text?;
            Some(serde_json::json!({
                "id": candidate.id,
                "node_id": candidate.id,
                "item_type": "node",
                "type": text.node_type,
                "title": text.title,
                "summary": text.summary,
                "score": score,
                "sources": ["graph"],
                "source_scores": { "graph": score },
                "metadata": text.metadata,
                "updated_at": text.updated_at,
                "graph_context": context,
                "rank": index + 1,
            }))
        })
        .collect();

    let mut result = Map::new();
    result.insert("query".into(), Value::String(query.to_string()));
    result.insert("mode".into(), Value::String("graph".into()));
    result.insert("expand_depth".into(), Value::from(expand_depth));
    result.insert(
        "matches".into(),
        Value::Array(scope_matches(conn, matches, scope)?),
    );
    Ok(Value::Object(result))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn graph() -> (tempfile::TempDir, Connection) {
        let dir = tempfile::tempdir().unwrap();
        let conn = Connection::open(dir.path().join("g.sqlite")).unwrap();
        conn.execute_batch(
            "CREATE TABLE nodes(id TEXT PRIMARY KEY, type TEXT, title TEXT, summary TEXT,
                                metadata_json TEXT, updated_at TEXT);
             CREATE TABLE edges(id TEXT PRIMARY KEY, from_node TEXT, to_node TEXT, type TEXT,
                                weight REAL, metadata_json TEXT, created_at TEXT);
             CREATE TABLE nodes_v2(id TEXT PRIMARY KEY, workspace_id TEXT);
             INSERT INTO nodes VALUES
               ('a','Decision','Alpha ranking','  about   ranking  ','{}','2026-01-02T00:00:00'),
               ('b','Concept','Beta ranking',NULL,'{\"k\":1}','2026-01-03T00:00:00'),
               ('c','Concept','Gamma','unrelated','{}','2026-01-01T00:00:00');
             INSERT INTO nodes_v2 VALUES ('a','w1'),('b','w1'),('c','w2');
             INSERT INTO edges VALUES
               ('e1','a','b','MENTIONS',0.9,'{}','2026-02-01T00:00:00');",
        )
        .unwrap();
        (dir, conn)
    }

    #[test]
    fn clean_collapses_and_truncates_like_python() {
        assert_eq!(clean(Some(&json!("  a \n b  "))), "a b");
        assert_eq!(clean(None), "");
        assert_eq!(clean(Some(&Value::Null)), "");
        assert_eq!(clean(Some(&json!(""))), "");
        assert_eq!(clean(Some(&json!(0))), "", "0 is falsy in Python's `or`");
        assert_eq!(clean(Some(&json!(7))), "7");
        let long = "가".repeat(1200);
        assert_eq!(clean(Some(&json!(long))).chars().count(), 1000);
    }

    #[test]
    fn the_single_lanes_wear_the_service_contract() {
        let (_dir, conn) = graph();
        let out = keyword_search(&conn, "ranking", 30, &Scope::default()).unwrap();
        assert_eq!(out["mode"], "keyword");
        let first = &out["matches"][0];
        assert_eq!(first["item_type"], "node");
        assert_eq!(first["score"], json!(1.0));
        assert_eq!(first["rank"], json!(1));
        assert_eq!(first["sources"], json!(["keyword"]));
        assert_eq!(first["source_scores"]["keyword"], json!(1.0));
        assert_eq!(first["node_id"], first["id"]);
        assert_eq!(first["summary"], "about ranking");
        assert_eq!(out["matches"][1]["score"], json!(0.5));
        assert_eq!(out["matches"][1]["summary"], "");
        let w2: BTreeSet<String> = ["w2".to_string()].into_iter().collect();
        let scoped = keyword_search(
            &conn,
            "ranking",
            30,
            &Scope {
                allowed_workspaces: Some(w2),
                include_legacy_global: false,
            },
        )
        .unwrap();
        assert!(scoped["matches"].as_array().unwrap().is_empty());
    }

    #[test]
    fn graph_search_scores_by_how_a_node_was_reached() {
        let (_dir, conn) = graph();
        let out = graph_search(&conn, "ranking", &GraphSearchOptions::default()).unwrap();
        assert_eq!(out["mode"], "graph");
        assert_eq!(out["expand_depth"], 1);
        let first = &out["matches"][0];
        assert_eq!(first["score"], json!(1.0));
        assert_eq!(first["source_scores"]["graph"], json!(1.0));
        assert_eq!(first["graph_context"][0]["reason"], "direct_match");
        let reasons: Vec<&str> = out["matches"]
            .as_array()
            .unwrap()
            .iter()
            .flat_map(|item| item["graph_context"].as_array().unwrap())
            .map(|context| context["reason"].as_str().unwrap())
            .collect();
        assert!(reasons.contains(&"neighbor_expansion"));
        assert!(reasons.contains(&"relationship_match"));
    }

    #[test]
    fn expansion_depth_and_limits_clamp_rather_than_fail() {
        let (_dir, conn) = graph();
        let flat = graph_search(
            &conn,
            "ranking",
            &GraphSearchOptions {
                expand_depth: -1,
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(flat["expand_depth"], 0);
        let reasons: BTreeSet<&str> = flat["matches"]
            .as_array()
            .unwrap()
            .iter()
            .flat_map(|item| item["graph_context"].as_array().unwrap())
            .map(|context| context["reason"].as_str().unwrap())
            .collect();
        assert!(!reasons.contains("neighbor_expansion"));
        for (asked, expect) in [(9, 3), (-1, 0), (0, 1)] {
            let out = graph_search(
                &conn,
                "ranking",
                &GraphSearchOptions {
                    expand_depth: asked,
                    ..Default::default()
                },
            )
            .unwrap();
            assert_eq!(out["expand_depth"], expect);
        }
        let one = graph_search(
            &conn,
            "ranking",
            &GraphSearchOptions {
                limit: 1,
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(one["matches"].as_array().unwrap().len(), 1);
        let defaulted = graph_search(
            &conn,
            "ranking",
            &GraphSearchOptions {
                limit: 0,
                ..Default::default()
            },
        )
        .unwrap();
        assert!(!defaulted["matches"].as_array().unwrap().is_empty());
        assert!(format!("{:?}", GraphSearchOptions::default()).contains("expand_depth"));
        assert_eq!(Scope::default(), Scope::default().clone());
    }

    #[test]
    fn a_blank_id_never_becomes_a_candidate() {
        let mut accumulator = Accumulator::default();
        accumulator.add("", || None, 1.0, "direct_match", None);
        assert!(accumulator.order.is_empty());
        accumulator.add("x", || None, 0.4, "direct_match", None);
        accumulator.add("x", || None, 0.9, "relationship_match", None);
        assert_eq!(accumulator.order.len(), 1);
        assert_eq!(accumulator.order[0].score, 0.9);
        assert_eq!(accumulator.order[0].reasons.len(), 2);
        accumulator.add("x", || None, 0.1, "neighbor_expansion", None);
        assert_eq!(accumulator.order[0].score, 0.9);
    }

    #[test]
    fn the_vector_lane_passes_recall_through() {
        let (_dir, conn) = graph();
        conn.execute_batch(
            "CREATE TABLE chunks(id TEXT PRIMARY KEY, source_node TEXT, text TEXT,
                                 metadata_json TEXT);
             CREATE TABLE vector_embeddings(item_id TEXT PRIMARY KEY, item_type TEXT,
               source_node TEXT, embedding BLOB, embedding_dim INT, embedding_model TEXT,
               metadata_json TEXT, indexed_at TEXT);",
        )
        .unwrap();
        let model = LocalEmbeddingModel::new(384);
        conn.execute(
            "INSERT INTO vector_embeddings VALUES ('a','node','a',?,384,?,'{}','2026-03-01')",
            rusqlite::params![
                model.encode(&model.embed("alpha ranking")),
                model.model_id()
            ],
        )
        .unwrap();
        let out =
            vector_search(&conn, &model, "ranking", 10, 0.0, &Scope::default(), true).unwrap();
        assert_eq!(out["mode"], "vector");
        assert_eq!(out["embedding_dim"], 384);
        assert!(out["recall"].is_object());
        assert_eq!(out["matches"][0]["sources"], json!(["vector"]));
        assert_eq!(out["matches"][0]["rank"], json!(1));
    }
}

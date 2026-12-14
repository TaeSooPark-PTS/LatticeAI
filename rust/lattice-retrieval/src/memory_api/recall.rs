use std::collections::{BTreeSet, HashMap};

use lattice_pycompat::pyjson::OrderedMap;
use lattice_store::CoreError;
use rusqlite::Connection;
use serde_json::Value;

use super::service::{text_or, MAX_RECALL_THUMBNAIL_CHARS};
use super::wsos;
use lattice_retrieval_engine::temporal::external::{candidate, slot_of};
use lattice_retrieval_engine::temporal::{rank_candidates, TemporalRanking};

type Row = OrderedMap;

fn json(map: &OrderedMap) -> Value {
    serde_json::to_value(map).unwrap_or(Value::Null)
}

fn query_tokens(query: &str) -> Vec<String> {
    query
        .to_lowercase()
        .split_whitespace()
        .map(str::to_string)
        .collect()
}

fn matched_terms(tokens: &[String], texts: &[&str]) -> Vec<String> {
    let haystack = texts.join(" ").to_lowercase();
    tokens
        .iter()
        .filter(|token| haystack.contains(token.as_str()))
        .cloned()
        .collect()
}

fn lexical_score(tokens: &[String], matched: &[String]) -> f64 {
    if tokens.is_empty() {
        return 0.0;
    }
    lattice_base::pytext::round4(matched.len() as f64 / tokens.len() as f64)
}

fn visual_fields(hit: &Value, row: &mut Row) {
    let Some(metadata) = hit.get("metadata").and_then(Value::as_object) else {
        return;
    };
    let caption = lattice_base::pytext::strip(
        metadata
            .get("caption")
            .and_then(Value::as_str)
            .unwrap_or_default(),
    );
    if !caption.is_empty() {
        row.insert(
            "caption",
            Value::String(lattice_base::pytext::truncate_chars(&caption, 400)),
        );
    }
    let thumbnail = metadata
        .get("thumbnail")
        .and_then(Value::as_str)
        .unwrap_or_default();
    if thumbnail.starts_with("data:image/")
        && thumbnail.chars().count() <= MAX_RECALL_THUMBNAIL_CHARS
    {
        row.insert("thumbnail", Value::String(thumbnail.to_string()));
    }
}

fn snippet(text: &str) -> Value {
    Value::String(lattice_base::pytext::truncate_chars(text, 240))
}

fn terms(matched: &[String]) -> Value {
    Value::Array(matched.iter().map(|t| Value::String(t.clone())).collect())
}

struct Failure {
    source: &'static str,
    detail: String,
}

pub fn recall(
    conn: &Connection,
    state: &Value,
    graph_enabled: bool,
    query: &str,
    user_email: &str,
    workspace_id: Option<&str>,
    limit: i64,
) -> Result<OrderedMap, CoreError> {
    recall_with_query_vector(
        conn,
        state,
        graph_enabled,
        query,
        user_email,
        workspace_id,
        None,
        limit,
        None,
        None,
    )
}

#[allow(clippy::too_many_arguments)]
pub fn recall_with_query_vector(
    conn: &Connection,
    state: &Value,
    graph_enabled: bool,
    query: &str,
    user_email: &str,
    workspace_id: Option<&str>,
    viewer: Option<&str>,
    limit: i64,
    query_embedding: Option<&lattice_retrieval_engine::bm25::QueryVectorOverride>,
    semantic_degraded: Option<&str>,
) -> Result<OrderedMap, CoreError> {
    let q = lattice_base::pytext::strip(query);
    let now_secs = lattice_retrieval_engine::clock::naive_local_now();
    let ranking = TemporalRanking::from_env();
    let search_q = lattice_retrieval_engine::temporal::search_text_for(&q, now_secs, &ranking);
    let tokens = query_tokens(&search_q);
    let mut results: Vec<Row> = Vec::new();
    let mut errors: Vec<Failure> = Vec::new();

    let user = Some(user_email).filter(|value| !value.is_empty());
    for memory in wsos::search_memories(state, &search_q, user, limit, workspace_id) {
        let tags = wsos::tag_text(&memory);
        let matched = matched_terms(
            &tokens,
            &[
                text_or(&memory, "content", ""),
                &tags,
                text_or(&memory, "kind", ""),
            ],
        );
        let mut row = Row::new();
        row.insert("source", Value::String("workspace".to_string()));
        row.insert("id", memory.get("id").cloned().unwrap_or(Value::Null));
        row.insert(
            "title",
            Value::String(super::service::nonempty_or(&memory, "kind", "memory")),
        );
        row.insert("snippet", snippet(text_or(&memory, "content", "")));
        row.insert("kind", memory.get("kind").cloned().unwrap_or(Value::Null));
        row.insert("score", Value::from(lexical_score(&tokens, &matched)));
        row.insert("matched_terms", terms(&matched));
        stamp(
            &mut row,
            [memory.get("updated_at"), memory.get("created_at")],
        );
        row.insert(
            "tags",
            match memory.get("tags") {
                Some(Value::Array(tags)) => Value::Array(tags.clone()),
                _ => Value::Array(Vec::new()),
            },
        );
        results.push(row);
    }

    let allowed: Option<BTreeSet<String>> = match workspace_id {
        Some(workspace) => lattice_core::workspace_scope(Some(workspace), viewer),
        None => viewer.map(|v| {
            lattice_core::with_viewer(
                BTreeSet::from([lattice_core::DEFAULT_WORKSPACE_ID.to_string()]),
                Some(v),
            )
        }),
    };
    if graph_enabled && !q.is_empty() {
        match lattice_retrieval_engine::keyword::search(
            conn,
            &search_q,
            limit,
            allowed.as_ref(),
            false,
        ) {
            Ok(payload) => {
                let hits = payload
                    .get("matches")
                    .and_then(Value::as_array)
                    .cloned()
                    .unwrap_or_default();
                for hit in hits.iter().take(limit.max(0) as usize) {
                    let matched = matched_terms(
                        &tokens,
                        &[
                            text_or(hit, "title", ""),
                            text_or(hit, "name", ""),
                            text_or(hit, "summary", ""),
                            text_or(hit, "content", ""),
                        ],
                    );
                    let mut row = Row::new();
                    row.insert("source", Value::String("graph".to_string()));
                    row.insert(
                        "id",
                        hit.get("id")
                            .cloned()
                            .filter(|value| !value.is_null())
                            .or_else(|| hit.get("node_id").cloned())
                            .unwrap_or(Value::Null),
                    );
                    row.insert(
                        "title",
                        Value::String(first_nonempty(hit, &["title", "name"], "node")),
                    );
                    row.insert(
                        "snippet",
                        snippet(&first_nonempty(hit, &["summary", "content"], "")),
                    );
                    row.insert(
                        "kind",
                        Value::String(super::service::nonempty_or(hit, "type", "node")),
                    );
                    row.insert("score", Value::from(lexical_score(&tokens, &matched)));
                    row.insert("matched_terms", terms(&matched));
                    stamp(&mut row, [hit.get("updated_at"), None]);
                    visual_fields(hit, &mut row);
                    results.push(row);
                }
            }
            Err(error) => errors.push(Failure {
                source: "graph",
                detail: error.to_string(),
            }),
        }
    }

    let mut vector_used = false;
    if graph_enabled && !q.is_empty() {
        let model = lattice_core::LocalEmbeddingModel::from_env();
        let vector_result = if let Some(reason) = semantic_degraded {
            Err(CoreError::InvalidRequest(reason.to_string()))
        } else {
            let query_input = match query_embedding {
                Some(ovr) => lattice_retrieval_engine::vector::VectorQueryInput::Precomputed {
                    model_id: &ovr.model_id,
                    vector: &ovr.vector,
                    is_hash_fallback: ovr.is_hash_fallback,
                },
                None => lattice_retrieval_engine::vector::VectorQueryInput::Model(&model),
            };
            let vector_scope = lattice_retrieval_engine::service::Scope {
                allowed_workspaces: allowed.clone(),
                include_legacy_global: false,
            };
            lattice_retrieval_engine::vector::vector_search_aligned(
                conn,
                query_input,
                &search_q,
                &lattice_retrieval_engine::vector::VectorSearchOptions {
                    limit,
                    min_score: 0.0,
                    scope: Some(&vector_scope),
                    include_historical: false,
                },
            )
        };
        let hits = match vector_result {
            Ok(payload) => {
                vector_used = true;
                let matches = payload
                    .get("matches")
                    .and_then(Value::as_array)
                    .cloned()
                    .unwrap_or_default();
                if allowed.is_some() && !matches.is_empty() {
                    lattice_core::filter_scoped_nodes(
                        conn,
                        matches,
                        allowed.as_ref(),
                        false,
                        |hit| text_or(hit, "node_id", "").to_string(),
                    )?
                } else {
                    matches
                }
            }
            Err(error) => {
                errors.push(Failure {
                    source: "vector",
                    detail: error.to_string(),
                });
                Vec::new()
            }
        };
        let mut by_node_id: HashMap<String, usize> = HashMap::new();
        for (index, row) in results.iter().enumerate() {
            if row.get("source") == Some(&Value::String("graph".to_string())) {
                by_node_id.insert(
                    lattice_retrieval_engine::shape::py_str(row.get("id").unwrap_or(&Value::Null)),
                    index,
                );
            }
        }
        for hit in &hits {
            let node_id = {
                let raw = text_or(hit, "node_id", "");
                if raw.is_empty() {
                    lattice_retrieval_engine::shape::py_str(hit.get("id").unwrap_or(&Value::Null))
                } else {
                    raw.to_string()
                }
            };
            let node_id = if node_id == "None" {
                String::new()
            } else {
                node_id
            };
            let similarity = lattice_base::pytext::round4(
                hit.get("score").and_then(Value::as_f64).unwrap_or(0.0),
            );
            if similarity <= 0.0 {
                continue;
            }
            let locator = hit
                .get("metadata")
                .and_then(Value::as_object)
                .and_then(|metadata| metadata.get("locator"))
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string();
            match by_node_id.get(&node_id).copied() {
                Some(index) => {
                    let existing = &mut results[index];
                    let previous_vector = existing
                        .get("vector_score")
                        .and_then(Value::as_f64)
                        .unwrap_or(0.0);
                    existing.insert("vector_score", Value::from(previous_vector.max(similarity)));
                    let previous = existing.get("score").and_then(Value::as_f64).unwrap_or(0.0);
                    let blended = previous.max(0.4 * previous + 0.6 * similarity);
                    existing.insert("score", Value::from(lattice_base::pytext::round4(blended)));
                    if !locator.is_empty()
                        && existing
                            .get("locator")
                            .and_then(Value::as_str)
                            .unwrap_or_default()
                            .is_empty()
                    {
                        existing.insert("locator", Value::String(locator));
                    }
                }
                None => {
                    let matched = matched_terms(
                        &tokens,
                        &[text_or(hit, "title", ""), text_or(hit, "summary", "")],
                    );
                    let mut row = Row::new();
                    row.insert("source", Value::String("graph".to_string()));
                    row.insert(
                        "id",
                        if node_id.is_empty() {
                            hit.get("id").cloned().unwrap_or(Value::Null)
                        } else {
                            Value::String(node_id.clone())
                        },
                    );
                    row.insert(
                        "title",
                        Value::String(super::service::nonempty_or(hit, "title", "node")),
                    );
                    row.insert("snippet", snippet(text_or(hit, "summary", "")));
                    row.insert(
                        "kind",
                        Value::String(super::service::nonempty_or(hit, "type", "node")),
                    );
                    row.insert(
                        "score",
                        Value::from(lattice_base::pytext::round4(
                            lexical_score(&tokens, &matched).max(0.6 * similarity),
                        )),
                    );
                    row.insert("matched_terms", terms(&matched));
                    row.insert("vector_score", Value::from(similarity));
                    if !locator.is_empty() {
                        row.insert("locator", Value::String(locator));
                    }
                    stamp(&mut row, [hit.get("updated_at"), None]);
                    visual_fields(hit, &mut row);
                    results.push(row);
                    if !node_id.is_empty() {
                        by_node_id.insert(node_id, results.len() - 1);
                    }
                }
            }
        }
    }

    let candidates = results.len() as i64;
    let scored = |row: &Row| row.get("score").and_then(Value::as_f64).unwrap_or(0.0);
    if !tokens.is_empty() && results.iter().any(|row| scored(row) > 0.0) {
        results.retain(|row| scored(row) > 0.0);
    }
    for row in results.iter_mut() {
        let score = row.get("score").and_then(Value::as_f64).unwrap_or(0.0);
        row.insert(
            "confidence",
            Value::String(
                if score >= 0.65 {
                    "high"
                } else if score >= 0.3 {
                    "medium"
                } else {
                    "low"
                }
                .to_string(),
            ),
        );
        let mut evidence: Vec<Value> = Vec::new();
        if row
            .get("matched_terms")
            .and_then(Value::as_array)
            .is_some_and(|terms| !terms.is_empty())
        {
            evidence.push(Value::String("lexical".to_string()));
        }
        if row
            .get("vector_score")
            .and_then(Value::as_f64)
            .unwrap_or(0.0)
            != 0.0
        {
            evidence.push(Value::String("semantic".to_string()));
        }
        row.insert("evidence_kinds", Value::Array(evidence));
    }
    results.sort_by(|left, right| {
        scored(right)
            .partial_cmp(&scored(left))
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    let cap = limit.clamp(1, 100) as usize;
    let ranking = ranking.with_scope(lattice_retrieval_engine::service::Scope {
        allowed_workspaces: allowed,
        include_legacy_global: false,
    });
    let (results, temporal) = temporal_order(conn, &q, now_secs, &ranking, results, cap)?;
    let passed = results.len() as i64;

    let mut gate = OrderedMap::new();
    gate.insert("candidates", Value::from(candidates));
    gate.insert("passed", Value::from(passed));
    gate.insert("filtered", Value::from(candidates - passed));
    gate.insert(
        "gate",
        Value::String(
            if vector_used {
                "hybrid-evidence/v2"
            } else {
                "lexical-evidence/v1"
            }
            .to_string(),
        ),
    );

    let mut out = OrderedMap::new();
    out.insert("query", Value::String(q));
    out.insert(
        "results",
        Value::Array(results.iter().take(cap).map(json).collect()),
    );
    out.insert("count", Value::from(passed));
    out.insert("source", Value::String("live".to_string()));
    out.insert(
        "status",
        Value::String(if errors.is_empty() { "ok" } else { "degraded" }.to_string()),
    );
    out.insert(
        "errors",
        Value::Array(
            errors
                .iter()
                .map(|failure| {
                    let mut row = OrderedMap::new();
                    row.insert("source", Value::String(failure.source.to_string()));
                    row.insert("detail", Value::String(failure.detail.clone()));
                    json(&row)
                })
                .collect(),
        ),
    );
    out.insert("quality_gate", json(&gate));
    out.insert("temporal", temporal);
    Ok(out)
}

fn stamp(row: &mut Row, sources: [Option<&Value>; 2]) {
    let updated = sources
        .into_iter()
        .flatten()
        .find(|value| value.as_str().is_some_and(|text| !text.is_empty()))
        .cloned()
        .unwrap_or(Value::Null);
    row.insert("updated_at", updated);
}

fn temporal_order(
    conn: &Connection,
    query: &str,
    now_secs: f64,
    ranking: &TemporalRanking,
    rows: Vec<Row>,
    cap: usize,
) -> Result<(Vec<Row>, Value), CoreError> {
    if rows.is_empty() {
        return Ok((rows, Value::Null));
    }
    let candidates: Vec<Value> = rows
        .iter()
        .enumerate()
        .map(|(slot, row)| {
            let id = lattice_retrieval_engine::shape::py_str(row.get("id").unwrap_or(&Value::Null));
            candidate(
                slot,
                &id,
                row.get("score").and_then(Value::as_f64).unwrap_or(0.0),
                row.get("updated_at").and_then(Value::as_str),
            )
        })
        .collect();
    let total = candidates.len();
    let mut ranked = rank_candidates(Some(conn), query, now_secs, ranking, candidates, total)?;
    if ranked.sort == lattice_retrieval_engine::temporal::SortBy::Newest {
        ranked.matches.truncate(cap);
    }
    let mut slots: Vec<Option<Row>> = rows.into_iter().map(Some).collect();
    let ordered = ranked
        .matches
        .iter()
        .filter_map(|item| {
            let mut row = slots.get_mut(slot_of(item)?)?.take()?;
            row.insert("status", item.get("status").cloned().unwrap_or(Value::Null));
            Some(row)
        })
        .collect();
    Ok((ordered, ranked.report))
}

fn first_nonempty(hit: &Value, keys: &[&str], fallback: &str) -> String {
    for key in keys {
        if let Some(text) = hit
            .get(*key)
            .and_then(Value::as_str)
            .filter(|value| !value.is_empty())
        {
            return text.to_string();
        }
    }
    fallback.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_lexical_scorer_is_the_fraction_of_query_tokens_present() {
        let tokens = query_tokens("Retrieval  Fusion");
        assert_eq!(tokens, vec!["retrieval", "fusion"]);
        let matched = matched_terms(&tokens, &["Hybrid retrieval decision", ""]);
        assert_eq!(matched, vec!["retrieval"]);
        assert_eq!(lexical_score(&tokens, &matched), 0.5);
        assert_eq!(lexical_score(&[], &[]), 0.0, "no query means no score");
        let all = matched_terms(&tokens, &["retrieval fusion"]);
        assert_eq!(lexical_score(&tokens, &all), 1.0);
    }

    #[test]
    fn visual_fields_only_carry_a_real_caption_and_a_real_thumbnail() {
        let mut row = Row::new();
        visual_fields(
            &serde_json::json!({"metadata": {"caption": "  a photo  ", "thumbnail": "data:image/png;base64,x"}}),
            &mut row,
        );
        assert_eq!(row.get("caption"), Some(&Value::String("a photo".into())));
        assert!(row.contains_key("thumbnail"));
        let mut bare = Row::new();
        visual_fields(
            &serde_json::json!({"metadata": {"caption": "  ", "thumbnail": "http://x"}}),
            &mut bare,
        );
        assert!(
            bare.is_empty(),
            "an empty caption and a non-data thumbnail add nothing"
        );
        let mut none = Row::new();
        visual_fields(&serde_json::json!({"metadata": 3}), &mut none);
        assert!(none.is_empty());
    }

    #[test]
    fn a_first_nonempty_read_falls_all_the_way_through() {
        let hit = serde_json::json!({"title": "", "name": "Named"});
        assert_eq!(first_nonempty(&hit, &["title", "name"], "node"), "Named");
        assert_eq!(first_nonempty(&hit, &["summary"], "node"), "node");
    }
}

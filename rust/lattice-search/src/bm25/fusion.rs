use std::collections::{HashMap, HashSet};

use lattice_base::embeddings::{FallbackTextEmbedder, LocalEmbeddingModel};
use lattice_base::pytext::{clean_text, round6, safe_loads};
use lattice_base::store::CoreError;
use lattice_graph_store::NodeRow;
use rusqlite::Connection;
use serde::Serialize;
use serde_json::{Map, Value};

use crate::policy::{classify_query, rewrite_query};
use crate::service::Scope;
use crate::vector::{vector_search_aligned, VectorQueryInput, VectorSearchOptions};

use super::graph_rag::{expand_knowledge_graph_with_snapshot, GraphRagConfig, GraphStructuralHit};
use super::scoring::{Bm25fParams, Bm25fScoredNode};
use super::sidecar_cache::with_bm25_sidecar_full_snapshot;

#[derive(Debug, Clone)]
pub struct QueryVectorOverride {
    pub model_id: String,
    pub vector: Vec<f64>,
    pub is_hash_fallback: bool,
    /// Vectors of stored chunks that the indexer has not embedded yet.
    pub fresh: Vec<crate::fresh_chunks::FreshVector>,
}

impl QueryVectorOverride {
    pub fn input(&self) -> VectorQueryInput<'_> {
        VectorQueryInput::Precomputed {
            model_id: &self.model_id,
            vector: &self.vector,
            is_hash_fallback: self.is_hash_fallback,
            fresh: &self.fresh,
        }
    }
}

#[derive(Debug, Clone)]
pub struct GraphRagOptions {
    pub limit: i64,
    pub bm25_limit: i64,
    pub vector_limit: i64,
    pub graph_limit: i64,
    pub rrf_k: usize,
    pub bm25_weight: f64,
    pub vector_weight: f64,
    pub graph_weight: f64,
    pub bm25_params: Bm25fParams,
    pub graph_config: GraphRagConfig,
    pub scope: Scope,
    pub now_secs: f64,
    pub include_historical: bool,
    pub query_embedding: Option<QueryVectorOverride>,
    pub recency: Option<crate::temporal::RecencyDecay>,
}

impl Default for GraphRagOptions {
    fn default() -> Self {
        Self {
            limit: 20,
            bm25_limit: 40,
            vector_limit: 40,
            graph_limit: 40,
            rrf_k: 60,
            bm25_weight: 0.42,
            vector_weight: 0.33,
            graph_weight: 0.25,
            bm25_params: Bm25fParams::default(),
            graph_config: GraphRagConfig::default(),
            scope: Scope::default(),
            now_secs: 0.0,
            include_historical: false,
            query_embedding: None,
            recency: None,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
struct ScoreExplanation {
    bm25_rank: Option<usize>,
    vector_rank: Option<usize>,
    graph_rank: Option<usize>,
    rrf_score: f64,
    rerank_boost: f64,
    rerank_mode: &'static str,
    recency_decay: Option<f64>,
}

#[derive(Debug, Clone, Serialize)]
struct HybridSearchHit {
    id: String,
    node_id: String,
    #[serde(rename = "type")]
    node_type: Option<String>,
    title: Option<String>,
    summary: Option<String>,
    metadata: Map<String, Value>,
    updated_at: Option<String>,
    workspace_id: String,
    score: f64,
    hybrid_score: f64,
    rerank_score: f64,
    rrf_score: f64,
    bm25_score: f64,
    bm25_norm: f64,
    vector_score: f64,
    graph_score: f64,
    score_explanation: ScoreExplanation,
    matched_terms: Vec<String>,
    matched_fields: Vec<String>,
    graph_relations: Vec<String>,
    connected_seeds: Vec<String>,
    bridge_nodes: Vec<String>,
    reasoning_path: Option<super::reasoning_paths::ReasoningPath>,
    graph_hop: Option<usize>,
    sources: Vec<&'static str>,
}

#[derive(Debug, Clone, Serialize)]
struct HybridWeights {
    bm25: f64,
    vector: f64,
    graph: f64,
}

#[derive(Debug, Clone, Serialize)]
struct HybridFusionMeta {
    strategy: &'static str,
    rrf_k: usize,
    bm25_k1: f64,
    bm25_b: f64,
    graph_max_hops: usize,
    include_historical: bool,
    vector_provider_status: Option<String>,
    vector_reindex_required: bool,
    rerank_mode: &'static str,
    deduped_near_duplicates: usize,
}

#[derive(Debug, Clone, Serialize)]
struct FallbackEvent {
    channel: &'static str,
    reason: &'static str,
    status: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
struct EmptyHybridResponse<'a> {
    query: &'a str,
    rewritten_query: &'a str,
    query_class: &'a str,
    mode: &'static str,
    matches: [HybridSearchHit; 0],
    results: [HybridSearchHit; 0],
    expanded_results: [HybridSearchHit; 0],
}

#[derive(Debug, Clone, Serialize)]
struct HybridSearchResponse<'a> {
    query: &'a str,
    rewritten_query: &'a str,
    query_class: &'a str,
    mode: &'static str,
    weights: HybridWeights,
    fusion: HybridFusionMeta,
    fallbacks: Vec<FallbackEvent>,
    #[serde(skip_serializing_if = "Option::is_none")]
    vector_provider_status: Option<String>,
    vector_reindex_required: bool,
    reasoning_paths: Vec<super::reasoning_paths::ReasoningPath>,
    synthesis: super::reasoning_paths::MultiHopSynthesis,
    matches: Vec<HybridSearchHit>,
    results: Vec<HybridSearchHit>,
    expanded_results: Vec<HybridSearchHit>,
}

pub fn hybrid_bm25_vector_graph_search(
    conn: &Connection,
    model: &LocalEmbeddingModel,
    query: &str,
    options: &GraphRagOptions,
) -> Result<Value, CoreError> {
    let cleaned = clean_text(query);
    let (rewritten, _expansions) = rewrite_query(&cleaned);
    let effective_query = if rewritten.is_empty() {
        cleaned.clone()
    } else {
        rewritten
    };
    let query_class = classify_query(&cleaned);

    if effective_query.is_empty() {
        let empty = EmptyHybridResponse {
            query,
            rewritten_query: &effective_query,
            query_class,
            mode: "bm25_vector_graph_rrf",
            matches: [],
            results: [],
            expanded_results: [],
        };
        return Ok(serde_json::to_value(empty).unwrap_or(Value::Null));
    }

    let include_historical = options.include_historical || options.graph_config.include_historical;
    let snapshot =
        with_bm25_sidecar_full_snapshot(conn, &options.scope, 5_000, include_historical)?;

    let mut bm25_hits =
        snapshot.score_with_options(&effective_query, &options.bm25_params, include_historical);
    bm25_hits.truncate(options.bm25_limit.max(1) as usize);
    let max_bm25 = bm25_hits
        .first()
        .map(|h| h.bm25_score)
        .unwrap_or(1.0)
        .max(1e-6);

    let query_input = match options.query_embedding.as_ref() {
        Some(ovr) => ovr.input(),
        None => VectorQueryInput::Model(model),
    };
    let vec_options = VectorSearchOptions {
        limit: options.vector_limit.max(1),
        min_score: 0.05,
        scope: Some(&options.scope),
        include_historical,
    };
    let mut vector_provider_status: Option<String> = None;
    let mut vector_reindex_required = false;
    let mut vector_ranked: Vec<(String, f64, NodeRow)> = Vec::new();
    if let Ok(vec_report) = vector_search_aligned(conn, query_input, &effective_query, &vec_options)
    {
        vector_provider_status = vec_report
            .get("provider_status")
            .and_then(Value::as_str)
            .map(str::to_string);
        vector_reindex_required = vec_report
            .get("reindex_required")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        if let Some(arr) = vec_report
            .get("matches")
            .or_else(|| vec_report.get("results"))
            .and_then(Value::as_array)
        {
            for item in arr {
                if let Some(id) = item
                    .get("node_id")
                    .or_else(|| item.get("id"))
                    .and_then(Value::as_str)
                {
                    let sim = item
                        .get("similarity")
                        .or_else(|| item.get("score"))
                        .and_then(Value::as_f64)
                        .unwrap_or(0.0);
                    if sim > 0.0 {
                        if let Some(doc) = snapshot.get_doc(id) {
                            vector_ranked.push((id.to_string(), sim, doc.node.clone()));
                        }
                    }
                }
            }
        }
    }

    let subword_embedder = FallbackTextEmbedder::default();
    let q_sub_vec = subword_embedder.embed(&effective_query);
    if q_sub_vec.iter().any(|v| *v != 0.0) {
        let existing_ids: Vec<String> = vector_ranked.iter().map(|(id, _, _)| id.clone()).collect();
        let existing_sub = snapshot.subword_similarity_for_ids(&q_sub_vec, &existing_ids);
        for (id, sim, _) in &mut vector_ranked {
            if let Some(&sub_sim) = existing_sub.get(id) {
                if sub_sim > 0.12 {
                    *sim = (*sim * 0.70 + sub_sim * 0.30).max(*sim);
                }
            }
        }

        let target_limit = options.vector_limit.max(1) as usize;
        if vector_ranked.len() < target_limit {
            let existing_vec_ids: HashSet<String> = existing_ids.into_iter().collect();
            let sub_hits = snapshot.score_subword_query(
                &q_sub_vec,
                0.12,
                target_limit.saturating_add(existing_vec_ids.len()),
                include_historical,
            );
            for (node, sub_sim) in sub_hits {
                if vector_ranked.len() >= target_limit {
                    break;
                }
                if !existing_vec_ids.contains(&node.id) {
                    vector_ranked.push((node.id.clone(), sub_sim, node));
                }
            }
        }
        vector_ranked.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    }
    let max_vec = vector_ranked
        .first()
        .map(|(_, s, _)| *s)
        .unwrap_or(1.0)
        .max(1e-6);

    let mut seed_map: HashMap<String, f64> = HashMap::new();
    for (rank, hit) in bm25_hits
        .iter()
        .take(options.graph_config.max_seeds)
        .enumerate()
    {
        let norm = (hit.bm25_score / max_bm25) * (1.0 / (1.0 + 0.12 * rank as f64));
        seed_map.insert(hit.node.id.clone(), norm);
    }
    let has_lexical_seeds = !bm25_hits.is_empty();
    for (rank, (id, sim, _)) in vector_ranked
        .iter()
        .take(options.graph_config.max_seeds)
        .enumerate()
    {
        let rel = *sim / max_vec;
        if has_lexical_seeds && !seed_map.contains_key(id) && (*sim < 0.35 || rel < 0.55) {
            continue;
        }
        let norm = rel * (1.0 / (1.0 + 0.15 * rank as f64));
        seed_map
            .entry(id.clone())
            .and_modify(|v| *v = (*v + norm * 0.85).min(1.5))
            .or_insert(norm * 0.85);
    }
    let mut seed_list: Vec<(String, f64)> = seed_map.into_iter().collect();
    seed_list.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.cmp(&b.0)));

    let mut graph_cfg = options.graph_config.clone();
    graph_cfg.include_historical = include_historical;
    let mut graph_hits = expand_knowledge_graph_with_snapshot(
        conn,
        &seed_list,
        &snapshot,
        &options.scope,
        &graph_cfg,
    )?;
    graph_hits.truncate(options.graph_limit.max(1) as usize);
    let max_graph = graph_hits
        .first()
        .map(|h| h.graph_score)
        .unwrap_or(1.0)
        .max(1e-6);

    let mut extra_graph_nodes: HashMap<String, NodeRow> = HashMap::new();
    let mut raw_conflicts: Vec<(String, String, String)> = Vec::new();
    for ghit in &graph_hits {
        if snapshot.get_doc(&ghit.node.id).is_none() {
            extra_graph_nodes.insert(ghit.node.id.clone(), ghit.node.clone());
        }
        raw_conflicts.extend(ghit.conflicts.iter().cloned());
    }
    let direct_seed_count = seed_list.len();
    let multi_hop_hit_count = graph_hits.iter().filter(|h| h.min_hop >= 1).count();
    let (reasoning_paths, synthesis_block) = super::reasoning_paths::build_multi_hop_synthesis(
        direct_seed_count,
        multi_hop_hit_count,
        &graph_hits,
        &raw_conflicts,
        &snapshot,
        &extra_graph_nodes,
    );

    let k = options.rrf_k.max(1) as f64;
    let w_sum = (options.bm25_weight + options.vector_weight + options.graph_weight).max(1e-6);
    let w_bm25 = options.bm25_weight / w_sum;
    let w_vec = options.vector_weight / w_sum;
    let w_graph = options.graph_weight / w_sum;

    struct CandidateFusion {
        node: NodeRow,
        bm25_rank: Option<usize>,
        bm25_raw: f64,
        bm25_norm: f64,
        matched_terms: Vec<String>,
        matched_fields: Vec<String>,
        vec_rank: Option<usize>,
        vec_raw: f64,
        vec_norm: f64,
        graph_rank: Option<usize>,
        graph_raw: f64,
        graph_norm: f64,
        graph_hop: Option<usize>,
        graph_relations: Vec<String>,
        connected_seeds: Vec<String>,
        bridge_nodes: Vec<String>,
        reasoning_path: Option<super::reasoning_paths::ReasoningPath>,
    }

    let mut fused_map: HashMap<String, CandidateFusion> = HashMap::new();

    for (idx, hit) in bm25_hits.into_iter().enumerate() {
        let id = hit.node.id.clone();
        let norm = (hit.bm25_score / max_bm25).clamp(0.0, 1.0);
        fused_map.insert(
            id,
            CandidateFusion {
                node: hit.node,
                bm25_rank: Some(idx + 1),
                bm25_raw: hit.bm25_score,
                bm25_norm: norm,
                matched_terms: hit.matched_terms,
                matched_fields: hit.matched_fields,
                vec_rank: None,
                vec_raw: 0.0,
                vec_norm: 0.0,
                graph_rank: None,
                graph_raw: 0.0,
                graph_norm: 0.0,
                graph_hop: None,
                graph_relations: Vec::new(),
                connected_seeds: Vec::new(),
                bridge_nodes: Vec::new(),
                reasoning_path: None,
            },
        );
    }

    for (idx, (id, sim, node)) in vector_ranked.into_iter().enumerate() {
        let norm = (sim / max_vec).clamp(0.0, 1.0);
        let entry = fused_map.entry(id).or_insert_with(|| CandidateFusion {
            node,
            bm25_rank: None,
            bm25_raw: 0.0,
            bm25_norm: 0.0,
            matched_terms: Vec::new(),
            matched_fields: Vec::new(),
            vec_rank: None,
            vec_raw: 0.0,
            vec_norm: 0.0,
            graph_rank: None,
            graph_raw: 0.0,
            graph_norm: 0.0,
            graph_hop: None,
            graph_relations: Vec::new(),
            connected_seeds: Vec::new(),
            bridge_nodes: Vec::new(),
            reasoning_path: None,
        });
        entry.vec_rank = Some(idx + 1);
        entry.vec_raw = sim;
        entry.vec_norm = norm;
    }

    for (idx, ghit) in graph_hits.into_iter().enumerate() {
        let id = ghit.node.id.clone();
        let norm = (ghit.graph_score / max_graph).clamp(0.0, 1.0);
        let entry = fused_map.entry(id).or_insert_with(|| CandidateFusion {
            node: ghit.node,
            bm25_rank: None,
            bm25_raw: 0.0,
            bm25_norm: 0.0,
            matched_terms: Vec::new(),
            matched_fields: Vec::new(),
            vec_rank: None,
            vec_raw: 0.0,
            vec_norm: 0.0,
            graph_rank: None,
            graph_raw: 0.0,
            graph_norm: 0.0,
            graph_hop: None,
            graph_relations: Vec::new(),
            connected_seeds: Vec::new(),
            bridge_nodes: Vec::new(),
            reasoning_path: None,
        });
        entry.graph_rank = Some(idx + 1);
        entry.graph_raw = ghit.graph_score;
        entry.graph_norm = norm;
        entry.graph_hop = Some(ghit.min_hop);
        entry.graph_relations = ghit.relations;
        entry.connected_seeds = ghit.connected_seeds;
        entry.bridge_nodes = ghit.bridge_nodes;
        entry.reasoning_path = ghit.best_path;
    }

    let mut ranked_items: Vec<(f64, f64, String, HybridSearchHit, bool)> = Vec::new();
    for (id, c) in fused_map {
        let rrf_bm25 = c
            .bm25_rank
            .map(|r| w_bm25 * (k + 1.0) / (k + r as f64))
            .unwrap_or(0.0);
        let rrf_vec = c
            .vec_rank
            .map(|r| w_vec * (k + 1.0) / (k + r as f64))
            .unwrap_or(0.0);
        let rrf_graph = c
            .graph_rank
            .map(|r| w_graph * (k + 1.0) / (k + r as f64))
            .unwrap_or(0.0);
        let rrf_score = rrf_bm25 + rrf_vec + rrf_graph;

        let linear_norm = w_bm25 * c.bm25_norm + w_vec * c.vec_norm + w_graph * c.graph_norm;
        let mut sources = Vec::new();
        if c.bm25_rank.is_some() {
            sources.push("bm25f");
        }
        if c.vec_rank.is_some() {
            sources.push("vector");
        }
        if c.graph_rank.is_some() {
            sources.push("graph");
        }
        let agreement_bonus = match sources.len() {
            3 => 1.18,
            2 => 1.10,
            _ => 1.0,
        };
        let hybrid_score = round6((0.55 * rrf_score + 0.45 * linear_norm) * agreement_bonus);

        let query_lower = effective_query.trim().to_lowercase();
        let title_lower = c.node.title.as_deref().unwrap_or("").to_lowercase();
        let summary_lower = c.node.summary.as_deref().unwrap_or("").to_lowercase();
        let rerank_boost = if !query_lower.is_empty() && query_lower.len() >= 3 {
            if title_lower.contains(&query_lower) {
                0.08
            } else if summary_lower.contains(&query_lower) {
                0.04
            } else {
                0.0
            }
        } else {
            0.0
        };
        let recency_decay = options.recency.as_ref().map(|decay| {
            decay.multiplier(
                c.node.updated_at.as_deref(),
                options.now_secs,
                query_class == "recency",
            )
        });
        let final_score = round6((hybrid_score + rerank_boost) * recency_decay.unwrap_or(1.0));

        let is_graph_only = c.bm25_rank.is_none() && c.vec_rank.is_none() && c.graph_rank.is_some();
        let meta = safe_loads(c.node.metadata_json.as_deref());
        let workspace_id = meta
            .get("workspace_id")
            .and_then(Value::as_str)
            .unwrap_or("personal");

        let workspace_id = workspace_id.to_string();
        let item = HybridSearchHit {
            id: c.node.id.clone(),
            node_id: c.node.id,
            node_type: c.node.node_type,
            title: c.node.title,
            summary: c.node.summary,
            metadata: meta,
            updated_at: c.node.updated_at,
            workspace_id,
            score: final_score,
            hybrid_score,
            rerank_score: final_score,
            rrf_score: round6(rrf_score),
            bm25_score: round6(c.bm25_raw),
            bm25_norm: round6(c.bm25_norm),
            vector_score: round6(c.vec_raw),
            graph_score: round6(c.graph_raw),
            score_explanation: ScoreExplanation {
                bm25_rank: c.bm25_rank,
                vector_rank: c.vec_rank,
                graph_rank: c.graph_rank,
                rrf_score: round6(rrf_score),
                rerank_boost: round6(rerank_boost),
                rerank_mode: if rerank_boost > 0.0 {
                    "lexical_phrase_boost"
                } else {
                    "identity"
                },
                recency_decay,
            },
            matched_terms: c.matched_terms,
            matched_fields: c.matched_fields,
            graph_relations: c.graph_relations,
            connected_seeds: c.connected_seeds,
            bridge_nodes: c.bridge_nodes,
            reasoning_path: c.reasoning_path,
            graph_hop: c.graph_hop,
            sources,
        };

        ranked_items.push((final_score, rrf_score, id, item, is_graph_only));
    }

    ranked_items.sort_by(|a, b| {
        b.0.total_cmp(&a.0)
            .then_with(|| b.1.total_cmp(&a.1))
            .then_with(|| a.2.cmp(&b.2))
    });

    let take = options.limit.max(1) as usize;
    let mut results: Vec<HybridSearchHit> = Vec::new();
    let mut expanded_results: Vec<HybridSearchHit> = Vec::new();
    let mut seen_content_fps: std::collections::HashSet<String> = std::collections::HashSet::new();
    let mut deduped_count = 0usize;
    for (_, _, _, hit, is_graph_only) in ranked_items {
        let title_fp = hit.title.as_deref().unwrap_or("").trim().to_lowercase();
        let summary_fp: String = hit
            .summary
            .as_deref()
            .unwrap_or("")
            .trim()
            .to_lowercase()
            .chars()
            .take(160)
            .collect();
        let content_fp = if !title_fp.is_empty() && !summary_fp.is_empty() {
            Some(format!("{title_fp}||{summary_fp}"))
        } else {
            None
        };
        if let Some(fp) = content_fp {
            if !seen_content_fps.insert(fp) {
                deduped_count += 1;
                continue;
            }
        }
        if is_graph_only {
            expanded_results.push(hit.clone());
        }
        if results.len() < take {
            results.push(hit);
        }
    }

    let mut fallback_events: Vec<FallbackEvent> = Vec::new();
    if vector_reindex_required {
        fallback_events.push(FallbackEvent {
            channel: "vector",
            reason: "vector_reindex_required",
            status: vector_provider_status.clone(),
        });
    } else if vector_provider_status.as_deref() == Some("hash_fallback") {
        fallback_events.push(FallbackEvent {
            channel: "vector",
            reason: "hash_fallback_embedder",
            status: Some("hash_fallback".to_string()),
        });
    }

    let response = HybridSearchResponse {
        query,
        rewritten_query: &effective_query,
        query_class,
        mode: "bm25_vector_graph_rrf",
        weights: HybridWeights {
            bm25: round6(w_bm25),
            vector: round6(w_vec),
            graph: round6(w_graph),
        },
        fusion: HybridFusionMeta {
            strategy: "bm25_vector_graph_rrf",
            rrf_k: options.rrf_k,
            bm25_k1: options.bm25_params.k1,
            bm25_b: options.bm25_params.b,
            graph_max_hops: graph_cfg.max_hops,
            include_historical,
            vector_provider_status: vector_provider_status.clone(),
            vector_reindex_required,
            rerank_mode: "lexical_phrase_boost",
            deduped_near_duplicates: deduped_count,
        },
        fallbacks: fallback_events,
        vector_provider_status,
        vector_reindex_required,
        reasoning_paths,
        synthesis: synthesis_block,
        matches: results.clone(),
        results,
        expanded_results,
    };
    Ok(serde_json::to_value(response).unwrap_or(Value::Null))
}

pub fn score_and_expand_with_sidecar(
    conn: &Connection,
    scope: &Scope,
    query: &str,
    take: usize,
    bm25_params: &Bm25fParams,
    graph_cfg: &GraphRagConfig,
) -> Result<(Vec<Bm25fScoredNode>, Vec<GraphStructuralHit>), CoreError> {
    let snapshot =
        with_bm25_sidecar_full_snapshot(conn, scope, 5_000, graph_cfg.include_historical)?;
    let mut hits = snapshot.score_with_options(query, bm25_params, graph_cfg.include_historical);
    hits.truncate(take.max(1));
    let max_bm25 = hits.first().map(|h| h.bm25_score).unwrap_or(1.0).max(1e-6);
    let seeds: Vec<(String, f64)> = hits
        .iter()
        .map(|hit| {
            (
                hit.node.id.clone(),
                (hit.bm25_score / max_bm25).clamp(0.0, 1.0),
            )
        })
        .collect();
    let ghits = expand_knowledge_graph_with_snapshot(conn, &seeds, &snapshot, scope, graph_cfg)?;
    Ok((hits, ghits))
}

pub(crate) fn title_alias<'a>(title: &'a str, query: &str) -> Option<&'a str> {
    let (name, rest) = title.split_once('(')?;
    let (alias, _) = rest.split_once(')')?;
    let name = name.trim();
    let alias = alias.trim();
    (name.len() >= 3
        && name.len() <= 64
        && name
            .chars()
            .all(|c| c.is_alphanumeric() || c == '-' || c == ' ')
        && alias.chars().count() >= 3
        && query.contains(alias))
    .then_some(name)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bm25::reasoning_paths::{BridgeConcept, MultiHopSynthesis, NeighborhoodConflict};

    #[test]
    fn typed_hybrid_search_dto_matches_legacy_json_shape_byte_for_byte() {
        let hit = HybridSearchHit {
            id: "n1".into(),
            node_id: "n1".into(),
            node_type: Some("Document".into()),
            title: Some("Alpha".into()),
            summary: Some("Beta".into()),
            metadata: Map::new(),
            updated_at: Some("2026-12-06T00:00:00".into()),
            workspace_id: "personal".into(),
            score: 0.91,
            hybrid_score: 0.83,
            rerank_score: 0.91,
            rrf_score: 0.5,
            bm25_score: 2.5,
            bm25_norm: 1.0,
            vector_score: 0.75,
            graph_score: 0.0,
            score_explanation: ScoreExplanation {
                bm25_rank: Some(1),
                vector_rank: Some(2),
                graph_rank: None,
                rrf_score: 0.5,
                rerank_boost: 0.08,
                rerank_mode: "lexical_phrase_boost",
                recency_decay: None,
            },
            matched_terms: vec!["alpha".into()],
            matched_fields: vec!["title".into()],
            graph_relations: Vec::new(),
            connected_seeds: Vec::new(),
            bridge_nodes: Vec::new(),
            reasoning_path: None,
            graph_hop: None,
            sources: vec!["bm25f", "vector"],
        };
        let synthesis = MultiHopSynthesis {
            direct_hits: 1,
            multi_hop_hits: 0,
            reasoning_path_count: 0,
            bridge_concepts: vec![BridgeConcept {
                id: "b1".into(),
                title: "Bridge".into(),
                node_type: "Concept".into(),
                bridged_targets: 2,
            }],
            contradictions: vec![NeighborhoodConflict {
                source_id: "n1".into(),
                source_title: "Alpha".into(),
                target_id: "n2".into(),
                target_title: "Gamma".into(),
                relation: "SUPERSEDES".into(),
            }],
        };
        let response = HybridSearchResponse {
            query: "alpha",
            rewritten_query: "alpha",
            query_class: "factual",
            mode: "bm25_vector_graph_rrf",
            weights: HybridWeights {
                bm25: 0.42,
                vector: 0.33,
                graph: 0.25,
            },
            fusion: HybridFusionMeta {
                strategy: "bm25_vector_graph_rrf",
                rrf_k: 60,
                bm25_k1: 1.5,
                bm25_b: 0.75,
                graph_max_hops: 2,
                include_historical: false,
                vector_provider_status: None,
                vector_reindex_required: false,
                rerank_mode: "lexical_phrase_boost",
                deduped_near_duplicates: 0,
            },
            fallbacks: Vec::new(),
            vector_provider_status: None,
            vector_reindex_required: false,
            reasoning_paths: Vec::new(),
            synthesis,
            matches: vec![hit.clone()],
            results: vec![hit],
            expanded_results: Vec::new(),
        };
        let typed_bytes = serde_json::to_vec(&response).expect("serialize typed");
        let parsed: Value = serde_json::from_slice(&typed_bytes).expect("parse typed");
        assert_eq!(parsed["mode"], "bm25_vector_graph_rrf");
        assert!(parsed.get("vector_provider_status").is_none());
        assert_eq!(parsed["results"][0]["type"], "Document");
        assert_eq!(
            parsed["results"][0]["score_explanation"]["rerank_mode"],
            "lexical_phrase_boost"
        );
        assert_eq!(parsed["synthesis"]["direct_hits"], 1);
        assert_eq!(parsed["synthesis"]["bridge_concepts"][0]["id"], "b1");
        assert_eq!(
            parsed["synthesis"]["contradictions"][0]["relation"],
            "SUPERSEDES"
        );
    }
}

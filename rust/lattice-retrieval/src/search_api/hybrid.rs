use axum::body::Bytes;
use axum::extract::{RawQuery, State};
use axum::http::HeaderMap;
use axum::response::Response;
use lattice_core::LocalEmbeddingModel;
use serde_json::{json, Map, Value};
use std::sync::Arc;

use super::temporal_params::{
    include_historical_field, ranking_from_model, ranking_from_query, since_field, sort_by_field,
    until_field,
};
use super::{ok, optional, required, FieldSpec, Kind, Model, Query, RetrievalApiState};
use lattice_retrieval_engine::service::Scope;
use lattice_retrieval_engine::service::{keyword_search, vector_search_aligned_service};
use lattice_retrieval_engine::service_hybrid::{
    service_hybrid_search, ServiceHybridOptions, DEFAULT_HYBRID_WEIGHTS,
};
use lattice_retrieval_engine::temporal::{
    prepare_ranked, ranked_search, search_text_for, TemporalPlan, TemporalRanking,
};

use super::graph::image_report;
use super::run;

pub(crate) const SEARCH_REQUEST: &[FieldSpec] = &[
    required("query", Kind::Str(1)),
    optional("limit", Kind::Int),
    optional("mode", Kind::OptStr),
    optional("bm25f", Kind::Bool),
    sort_by_field(),
    include_historical_field(),
    since_field(),
    until_field(),
];

pub(crate) const HYBRID_REQUEST: &[FieldSpec] = &[
    required("query", Kind::Str(1)),
    optional("limit", Kind::Int),
    optional("keyword_limit", Kind::Int),
    optional("vector_limit", Kind::Int),
    optional("graph_limit", Kind::Int),
    optional("weights", Kind::Object),
    optional("image_fusion", Kind::Bool),
    optional("mode", Kind::OptStr),
    optional("fusion_strategy", Kind::OptStr),
    optional("bm25f", Kind::Bool),
    optional("expand_depth", Kind::Int),
    sort_by_field(),
    include_historical_field(),
    since_field(),
    until_field(),
];

pub(super) const VECTOR_REQUEST: &[FieldSpec] = &[
    required("query", Kind::Str(1)),
    optional("limit", Kind::Int),
    optional("min_score", Kind::Float),
    sort_by_field(),
    include_historical_field(),
    since_field(),
    until_field(),
];

pub(crate) struct HybridRequest {
    pub(crate) query: String,
    pub(crate) limit: i64,
    pub(crate) keyword_limit: i64,
    pub(crate) vector_limit: i64,
    pub(crate) graph_limit: i64,
    pub(crate) expand_depth: i64,
    pub(crate) weights: Option<Map<String, Value>>,
    pub(crate) image_fusion: bool,
    pub(crate) ranking: TemporalRanking,
}

pub(super) fn wants_graphrag(bm25f: bool, mode: &str) -> bool {
    bm25f
        || matches!(
            mode.trim().to_ascii_lowercase().as_str(),
            "graphrag" | "bm25_graph_rrf" | "bm25_vector_graph_rrf" | "bm25f"
        )
}

pub(super) async fn hybrid_get(
    State(state): State<Arc<RetrievalApiState>>,
    headers: HeaderMap,
    RawQuery(raw): RawQuery,
) -> Response {
    let query = Query::parse(raw.as_deref());
    let (q, limit, image_fusion) = match (
        query.require_str("q"),
        query.int_or("limit", 30),
        query.bool_or("image_fusion", false),
    ) {
        (Ok(q), Ok(limit), Ok(fusion)) => (q, limit, fusion),
        (Err(refusal), _, _) | (_, Err(refusal), _) | (_, _, Err(refusal)) => return refusal,
    };
    let ranking = match ranking_from_query(&query) {
        Ok(ranking) => ranking,
        Err(refusal) => return refusal,
    };
    let mode = query.str_or("mode", "");
    let bm25f = query.bool_or("bm25f", false).unwrap_or(false);
    let (_identity, scope) = match state.guard(&headers) {
        Ok(pair) => pair,
        Err(refusal) => return refusal,
    };
    let graphrag = wants_graphrag(bm25f, &mode);
    let request = HybridRequest {
        query: q,
        limit,
        keyword_limit: 30,
        vector_limit: 30,
        graph_limit: 30,
        expand_depth: 2,
        weights: None,
        image_fusion,
        ranking,
    };
    match hybrid_report(&state, scope, request, graphrag).await {
        Ok(report) => ok(&report),
        Err(refusal) => refusal,
    }
}

pub(super) async fn hybrid_post(
    State(state): State<Arc<RetrievalApiState>>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let model = match Model::parse(&body, HYBRID_REQUEST) {
        Ok(model) => model,
        Err(refusal) => return refusal,
    };
    let ranking = match ranking_from_model(&model) {
        Ok(ranking) => ranking,
        Err(refusal) => return refusal,
    };
    let (_identity, scope) = match state.guard(&headers) {
        Ok(pair) => pair,
        Err(refusal) => return refusal,
    };
    let mode = model
        .opt_str("mode")
        .or_else(|| model.opt_str("fusion_strategy"))
        .unwrap_or_default();
    let graphrag = wants_graphrag(model.bool("bm25f", false), mode);
    let request = HybridRequest {
        query: model.str("query").to_string(),
        limit: model.int("limit", 30),
        keyword_limit: model.int("keyword_limit", 30),
        vector_limit: model.int("vector_limit", 30),
        graph_limit: model.int("graph_limit", 30),
        expand_depth: model.int("expand_depth", 2),
        weights: (!graphrag).then(|| pinned_weights(model.get("weights"))),
        image_fusion: model.bool("image_fusion", false),
        ranking,
    };
    match hybrid_report(&state, scope, request, graphrag).await {
        Ok(report) => ok(&report),
        Err(refusal) => refusal,
    }
}

pub(super) async fn finish_ranked(
    state: &RetrievalApiState,
    outcome: Result<(Value, TemporalPlan), Response>,
    limit: i64,
    image_fusion: bool,
) -> Result<Value, Response> {
    let (mut report, mut plan) = outcome?;
    lattice_retrieval_engine::rerank::rerank_report(
        state.text_models(),
        plan.search_query(),
        &mut report,
        &lattice_retrieval_engine::rerank::RerankConfig::from_env(),
    )
    .await;
    plan.apply_finalize(&mut report, limit.clamp(1, 100) as usize);
    if image_fusion {
        if let Some(object) = report.as_object_mut() {
            object.insert(
                "multimodal".into(),
                json!({ "image_fusion": image_report() }),
            );
        }
    }
    Ok(report)
}

pub(crate) async fn hybrid_report(
    state: &RetrievalApiState,
    scope: Scope,
    request: HybridRequest,
    graphrag: bool,
) -> Result<Value, Response> {
    if graphrag {
        hybrid_graphrag(state, scope, request).await
    } else {
        hybrid(state, scope, request).await
    }
}

pub(super) async fn hybrid_graphrag(
    state: &RetrievalApiState,
    scope: Scope,
    request: HybridRequest,
) -> Result<Value, Response> {
    let store = Arc::clone(state.require_graph()?);
    let now = crate::routes::naive_local_now();
    let search_text = search_text_for(&request.query, now, &request.ranking);
    let effective = lattice_retrieval_engine::query_embed::effective_graphrag_query(&search_text);
    let resolution = lattice_retrieval_engine::query_embed::resolve_query_embedding(
        &store,
        state.text_models(),
        &effective,
    )
    .await;
    let graph_config = lattice_retrieval_engine::bm25::GraphRagConfig {
        max_hops: request.expand_depth.clamp(1, 2) as usize,
        ..Default::default()
    };
    let HybridRequest {
        query,
        limit,
        keyword_limit,
        vector_limit,
        graph_limit,
        image_fusion,
        ranking,
        ..
    } = request;
    let degraded = resolution.degraded_reason;
    let query_vector = resolution.query_vector;
    let outcome = run(state, move |conn| {
        prepare_ranked(
            conn,
            &query,
            now,
            &ranking.clone().with_scope(scope.clone()),
            limit,
            true,
            |call| {
                let options = lattice_retrieval_engine::bm25::GraphRagOptions {
                    limit: call.fetch_limit,
                    bm25_limit: keyword_limit.max(call.fetch_limit),
                    vector_limit: vector_limit.max(call.fetch_limit),
                    graph_limit: graph_limit.max(call.fetch_limit),
                    graph_config,
                    scope,
                    now_secs: now,
                    include_historical: call.include_historical,
                    query_embedding: query_vector,
                    recency: Some(call.decay),
                    ..lattice_retrieval_engine::bm25::GraphRagOptions::default()
                };
                let model = LocalEmbeddingModel::from_env();
                let mut out = lattice_retrieval_engine::bm25::hybrid_bm25_vector_graph_search(
                    conn,
                    &model,
                    &call.search_query,
                    &options,
                )?;
                if let (Some(reason), Some(object)) = (degraded.as_ref(), out.as_object_mut()) {
                    object.insert("vector_provider_status".into(), json!("degraded"));
                    object.insert("vector_degraded_reason".into(), json!(reason));
                }
                Ok(out)
            },
        )
    })
    .await;
    finish_ranked(state, outcome, limit, image_fusion).await
}

pub(crate) fn pinned_weights(supplied: Option<&Value>) -> Map<String, Value> {
    match supplied.and_then(Value::as_object) {
        Some(object) if !object.is_empty() => object.clone(),
        _ => DEFAULT_HYBRID_WEIGHTS
            .iter()
            .map(|(channel, weight)| ((*channel).to_string(), json!(weight)))
            .collect(),
    }
}

pub(super) async fn hybrid(
    state: &RetrievalApiState,
    scope: Scope,
    request: HybridRequest,
) -> Result<Value, Response> {
    let store = Arc::clone(state.require_graph()?);
    let now = crate::routes::naive_local_now();
    let search_text = search_text_for(&request.query, now, &request.ranking);
    let effective = lattice_retrieval_engine::query_embed::effective_hybrid_query(
        &search_text,
        request.weights.is_some(),
    );
    let resolution = lattice_retrieval_engine::query_embed::resolve_query_embedding(
        &store,
        state.text_models(),
        &effective,
    )
    .await;
    let HybridRequest {
        query,
        limit,
        keyword_limit,
        vector_limit,
        graph_limit,
        weights,
        image_fusion,
        ranking,
        ..
    } = request;
    let outcome = run(state, move |conn| {
        prepare_ranked(
            conn,
            &query,
            now,
            &ranking.clone().with_scope(scope.clone()),
            limit,
            true,
            |call| {
                let widen = |requested: i64| requested.max(call.fetch_limit).clamp(1, 100);
                let options = ServiceHybridOptions {
                    limit: call.fetch_limit,
                    keyword_limit: widen(keyword_limit),
                    vector_limit: widen(vector_limit),
                    graph_limit: widen(graph_limit),
                    weights,
                    scope,
                    now_secs: now,
                    query_embedding: resolution.query_vector,
                    semantic_degraded: resolution.degraded_reason,
                    recency: Some(call.decay),
                    include_historical: call.include_historical,
                    ..ServiceHybridOptions::default()
                };
                let model = LocalEmbeddingModel::from_env();
                service_hybrid_search(conn, &model, &call.search_query, &options)
            },
        )
    })
    .await;
    finish_ranked(state, outcome, limit, image_fusion).await
}

pub(super) async fn keyword_get(
    State(state): State<Arc<RetrievalApiState>>,
    headers: HeaderMap,
    RawQuery(raw): RawQuery,
) -> Response {
    let query = Query::parse(raw.as_deref());
    let (q, limit) = match (query.require_str("q"), query.int_or("limit", 30)) {
        (Ok(q), Ok(limit)) => (q, limit),
        (Err(refusal), _) | (_, Err(refusal)) => return refusal,
    };
    let ranking = match ranking_from_query(&query) {
        Ok(ranking) => ranking,
        Err(refusal) => return refusal,
    };
    let (_identity, scope) = match state.guard(&headers) {
        Ok(pair) => pair,
        Err(refusal) => return refusal,
    };
    keyword(&state, scope, q, limit, ranking).await
}

pub(super) async fn keyword_post(
    State(state): State<Arc<RetrievalApiState>>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let model = match Model::parse(&body, SEARCH_REQUEST) {
        Ok(model) => model,
        Err(refusal) => return refusal,
    };
    let ranking = match ranking_from_model(&model) {
        Ok(ranking) => ranking,
        Err(refusal) => return refusal,
    };
    let (_identity, scope) = match state.guard(&headers) {
        Ok(pair) => pair,
        Err(refusal) => return refusal,
    };
    keyword(
        &state,
        scope,
        model.str("query").to_string(),
        model.int("limit", 30),
        ranking,
    )
    .await
}

pub(super) async fn keyword(
    state: &RetrievalApiState,
    scope: Scope,
    query: String,
    limit: i64,
    ranking: TemporalRanking,
) -> Response {
    let now = crate::routes::naive_local_now();
    match run(state, move |conn| {
        ranked_search(
            conn,
            &query,
            now,
            &ranking.clone().with_scope(scope.clone()),
            limit,
            false,
            |call| keyword_search(conn, &call.search_query, call.fetch_limit, &scope),
        )
    })
    .await
    {
        Ok(value) => ok(&value),
        Err(refusal) => refusal,
    }
}

pub(super) async fn vector_get(
    State(state): State<Arc<RetrievalApiState>>,
    headers: HeaderMap,
    RawQuery(raw): RawQuery,
) -> Response {
    let (_identity, scope) = match state.guard(&headers) {
        Ok(pair) => pair,
        Err(refusal) => return refusal,
    };
    let query = Query::parse(raw.as_deref());
    let (q, limit, min_score) = match (
        query.require_str("q"),
        query.int_or("limit", 30),
        query.float_or("min_score", 0.0),
    ) {
        (Ok(q), Ok(limit), Ok(min_score)) => (q, limit, min_score),
        (Err(refusal), _, _) | (_, Err(refusal), _) | (_, _, Err(refusal)) => return refusal,
    };
    let ranking = match ranking_from_query(&query) {
        Ok(ranking) => ranking,
        Err(refusal) => return refusal,
    };
    vector(&state, scope, q, limit, min_score, ranking).await
}

pub(super) async fn vector_post(
    State(state): State<Arc<RetrievalApiState>>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let (_identity, scope) = match state.guard(&headers) {
        Ok(pair) => pair,
        Err(refusal) => return refusal,
    };
    let model = match Model::parse(&body, VECTOR_REQUEST) {
        Ok(model) => model,
        Err(refusal) => return refusal,
    };
    let ranking = match ranking_from_model(&model) {
        Ok(ranking) => ranking,
        Err(refusal) => return refusal,
    };
    vector(
        &state,
        scope,
        model.str("query").to_string(),
        model.int("limit", 30),
        model.float("min_score", 0.0),
        ranking,
    )
    .await
}

pub(super) async fn vector(
    state: &RetrievalApiState,
    scope: Scope,
    query: String,
    limit: i64,
    min_score: f64,
    ranking: TemporalRanking,
) -> Response {
    let store = match state.require_graph() {
        Ok(store) => Arc::clone(store),
        Err(refusal) => return refusal,
    };
    let now = crate::routes::naive_local_now();
    let search_text = search_text_for(&query, now, &ranking);
    let resolution = lattice_retrieval_engine::query_embed::resolve_query_embedding(
        &store,
        state.text_models(),
        &search_text,
    )
    .await;
    match run(state, move |conn| {
        if let Some(reason) = resolution.degraded_reason.as_ref() {
            return Ok(json!({
                "query": query,
                "mode": "vector",
                "provider_status": "degraded",
                "degraded_reason": reason,
                "matches": [],
            }));
        }
        ranked_search(
            conn,
            &query,
            now,
            &ranking.clone().with_scope(scope.clone()),
            limit,
            false,
            |call| {
                let model = LocalEmbeddingModel::from_env();
                let query_input = match resolution.query_vector.as_ref() {
                    Some(ovr) => lattice_retrieval_engine::vector::VectorQueryInput::Precomputed {
                        model_id: &ovr.model_id,
                        vector: &ovr.vector,
                        is_hash_fallback: ovr.is_hash_fallback,
                    },
                    None => lattice_retrieval_engine::vector::VectorQueryInput::Model(&model),
                };
                vector_search_aligned_service(
                    conn,
                    query_input,
                    &call.search_query,
                    call.fetch_limit,
                    min_score,
                    &scope,
                    call.include_historical,
                )
            },
        )
    })
    .await
    {
        Ok(value) => ok(&value),
        Err(refusal) => refusal,
    }
}

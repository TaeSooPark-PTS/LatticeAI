use axum::body::Bytes;
use axum::extract::{RawQuery, State};
use axum::http::HeaderMap;
use axum::response::Response;
use lattice_pycompat::pyjson::OrderedMap;
use serde_json::{json, Value};
use std::sync::Arc;

use super::temporal_params::{
    include_historical_field, ranking_from_model, since_field, sort_by_field, until_field,
};
use super::{
    ok, optional, required, FieldSpec, Kind, Model, Query, RetrievalApiState,
    IMAGE_FUSION_GATE_DETAIL, IMAGE_FUSION_UNAVAILABLE, TEXT_IMAGE_FUSION_ENV,
};
use lattice_retrieval_engine::service::Scope;
use lattice_retrieval_engine::service::{graph_search, GraphSearchOptions};
use lattice_retrieval_engine::temporal::ranked_search;

use super::run;
use super::{DEFAULT_IMAGE_FUSION_WEIGHT, IMAGE_FUSION_DISABLED};

pub(super) const GRAPH_SEARCH_REQUEST: &[FieldSpec] = &[
    required("query", Kind::Str(1)),
    optional("limit", Kind::Int),
    optional("expand_depth", Kind::Int),
    sort_by_field(),
    include_historical_field(),
    since_field(),
    until_field(),
];

pub(super) const GRAPH_NODE_REQUEST: &[FieldSpec] = &[
    required("node_id", Kind::Str(1)),
    optional("include_neighbors", Kind::Bool),
    optional("include_reasoning", Kind::Bool),
    optional("depth", Kind::Int),
    optional("limit", Kind::Int),
];

pub(crate) const RELATIONSHIP_REQUEST: &[FieldSpec] = &[
    optional("query", Kind::OptStr),
    optional("node_id", Kind::OptStr),
    optional("relationship_type", Kind::OptStr),
    optional("limit", Kind::Int),
];

pub(super) async fn graph_search_post(
    State(state): State<Arc<RetrievalApiState>>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let (_identity, scope) = match state.guard(&headers) {
        Ok(pair) => pair,
        Err(refusal) => return refusal,
    };
    let model = match Model::parse(&body, GRAPH_SEARCH_REQUEST) {
        Ok(model) => model,
        Err(refusal) => return refusal,
    };
    let ranking = match ranking_from_model(&model) {
        Ok(ranking) => ranking,
        Err(refusal) => return refusal,
    };
    let query = model.str("query").to_string();
    let limit = model.int("limit", 30);
    let expand_depth = model.int("expand_depth", 1);
    let now = crate::routes::naive_local_now();
    match run(&state, move |conn| {
        ranked_search(
            conn,
            &query,
            now,
            &ranking.clone().with_scope(scope.clone()),
            limit,
            false,
            |call| {
                let options = GraphSearchOptions {
                    limit: call.fetch_limit,
                    expand_depth,
                    scope,
                    ..GraphSearchOptions::default()
                };
                graph_search(conn, &call.search_query, &options)
            },
        )
    })
    .await
    {
        Ok(value) => ok(&value),
        Err(refusal) => refusal,
    }
}

pub(super) async fn image_query(
    State(state): State<Arc<RetrievalApiState>>,
    headers: HeaderMap,
) -> Response {
    if let Err(refusal) = state.auth.require_user(&headers) {
        return refusal;
    }
    let enabled = matches!(
        std::env::var(TEXT_IMAGE_FUSION_ENV)
            .unwrap_or_default()
            .trim()
            .to_ascii_lowercase()
            .as_str(),
        "1" | "true" | "yes" | "on"
    );
    let mut gate = OrderedMap::new();
    gate.insert("name", json!("text_image_fusion"));
    gate.insert("flag", json!(TEXT_IMAGE_FUSION_ENV));
    gate.insert("enabled", json!(enabled));
    gate.insert("default", json!(false));
    gate.insert("source", json!(if enabled { "env" } else { "default" }));
    gate.insert("detail", json!(IMAGE_FUSION_GATE_DETAIL));

    let mut payload = OrderedMap::new();
    payload.insert("available", json!(false));
    payload.insert("gate", serde_json::to_value(gate).unwrap_or(Value::Null));
    payload.insert("detail", json!(IMAGE_FUSION_UNAVAILABLE));
    ok(&serde_json::to_value(payload).unwrap_or(Value::Null))
}

pub(super) async fn graph_view(
    State(state): State<Arc<RetrievalApiState>>,
    headers: HeaderMap,
    RawQuery(raw): RawQuery,
) -> Response {
    let (_identity, scope) = match state.guard(&headers) {
        Ok(pair) => pair,
        Err(refusal) => return refusal,
    };
    let query = Query::parse(raw.as_deref());
    let limit = match query.int_or("limit", 300) {
        Ok(limit) => limit,
        Err(refusal) => return refusal,
    };
    let now = crate::routes::naive_local_now();
    match run(state.as_ref(), move |conn| {
        crate::knowledge_graph_api::graph_view(conn, limit, &scope, now)
    })
    .await
    {
        Ok(value) => ok(&value),
        Err(refusal) => refusal,
    }
}

pub(super) async fn node_get(
    State(state): State<Arc<RetrievalApiState>>,
    headers: HeaderMap,
    RawQuery(raw): RawQuery,
) -> Response {
    let (_identity, scope) = match state.guard(&headers) {
        Ok(pair) => pair,
        Err(refusal) => return refusal,
    };
    let query = Query::parse(raw.as_deref());
    let (node_id, include_neighbors, include_reasoning, depth, limit) = match (
        query.require_str("node_id"),
        query.bool_or("include_neighbors", true),
        query.bool_or("include_reasoning", false),
        query.int_or("depth", 1),
        query.int_or("limit", 100),
    ) {
        (Ok(node_id), Ok(neighbors), Ok(reasoning), Ok(depth), Ok(limit)) => {
            (node_id, neighbors, reasoning, depth, limit)
        }
        (Err(refusal), _, _, _, _)
        | (_, Err(refusal), _, _, _)
        | (_, _, Err(refusal), _, _)
        | (_, _, _, Err(refusal), _)
        | (_, _, _, _, Err(refusal)) => return refusal,
    };
    node(
        &state,
        scope,
        node_id,
        include_neighbors,
        include_reasoning,
        depth,
        limit,
    )
    .await
}

pub(super) async fn node_post(
    State(state): State<Arc<RetrievalApiState>>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let (_identity, scope) = match state.guard(&headers) {
        Ok(pair) => pair,
        Err(refusal) => return refusal,
    };
    let model = match Model::parse(&body, GRAPH_NODE_REQUEST) {
        Ok(model) => model,
        Err(refusal) => return refusal,
    };
    node(
        &state,
        scope,
        model.str("node_id").to_string(),
        model.bool("include_neighbors", true),
        model.bool("include_reasoning", false),
        model.int("depth", 1),
        model.int("limit", 100),
    )
    .await
}

pub(super) async fn node(
    state: &RetrievalApiState,
    scope: Scope,
    node_id: String,
    include_neighbors: bool,
    include_reasoning: bool,
    depth: i64,
    limit: i64,
) -> Response {
    match run(state, move |conn| {
        let node = crate::knowledge_graph_api::get_node(conn, &node_id, &scope)?;
        let mut payload = OrderedMap::new();
        payload.insert("node", node);
        if include_neighbors || include_reasoning {
            let effective_depth = if include_reasoning {
                depth.max(2)
            } else {
                depth
            };
            let neighborhood = lattice_retrieval_engine::graph_reads::traverse(
                conn,
                &node_id,
                &lattice_retrieval_engine::graph_reads::TraverseOptions {
                    depth: effective_depth,
                    limit,
                    allowed_workspaces: scope.allowed_workspaces.clone(),
                    include_legacy_global: scope.include_legacy_global,
                },
            )?;
            if include_reasoning {
                let reasoning =
                    lattice_retrieval_engine::neighborhood_synthesis::synthesize_neighborhood(
                        &node_id,
                        &neighborhood,
                    );
                payload.insert("reasoning", reasoning);
            }
            if include_neighbors {
                payload.insert("neighborhood", neighborhood);
            }
        }
        Ok(serde_json::to_value(payload).unwrap_or(Value::Null))
    })
    .await
    {
        Ok(value) => ok(&value),
        Err(refusal) => refusal,
    }
}

pub(super) async fn relationship_get(
    State(state): State<Arc<RetrievalApiState>>,
    headers: HeaderMap,
    RawQuery(raw): RawQuery,
) -> Response {
    let (_identity, scope) = match state.guard(&headers) {
        Ok(pair) => pair,
        Err(refusal) => return refusal,
    };
    let query = Query::parse(raw.as_deref());
    let limit = match query.int_or("limit", 30) {
        Ok(limit) => limit,
        Err(refusal) => return refusal,
    };
    relationships(
        &state,
        scope,
        query.str_or("q", ""),
        query.str_or("node_id", ""),
        query.str_or("relationship_type", ""),
        limit,
    )
    .await
}

pub(super) async fn relationship_post(
    State(state): State<Arc<RetrievalApiState>>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let (_identity, scope) = match state.guard(&headers) {
        Ok(pair) => pair,
        Err(refusal) => return refusal,
    };
    let model = match Model::parse(&body, RELATIONSHIP_REQUEST) {
        Ok(model) => model,
        Err(refusal) => return refusal,
    };
    relationships(
        &state,
        scope,
        model.str("query").to_string(),
        model.str("node_id").to_string(),
        model.str("relationship_type").to_string(),
        model.int("limit", 30),
    )
    .await
}

pub(super) async fn relationships(
    state: &RetrievalApiState,
    scope: Scope,
    query: String,
    node_id: String,
    relationship_type: String,
    limit: i64,
) -> Response {
    let request = lattice_retrieval_engine::graph_reads::RelationshipQuery {
        query,
        node_id,
        relationship_type,
        limit,
        allowed_workspaces: scope.allowed_workspaces,
        include_legacy_global: scope.include_legacy_global,
    };
    match run(state, move |conn| {
        lattice_retrieval_engine::graph_reads::relationship_search(conn, &request)
    })
    .await
    {
        Ok(value) => ok(&value),
        Err(refusal) => refusal,
    }
}

pub(crate) fn image_report() -> Value {
    let enabled = matches!(
        std::env::var(TEXT_IMAGE_FUSION_ENV)
            .unwrap_or_default()
            .trim()
            .to_ascii_lowercase()
            .as_str(),
        "1" | "true" | "yes" | "on"
    );
    let mut report = OrderedMap::new();
    report.insert("requested", json!(true));
    report.insert("applied", json!(false));
    report.insert("weight", json!(DEFAULT_IMAGE_FUSION_WEIGHT));
    report.insert("candidates", json!(0));
    report.insert("fused", json!(0));
    report.insert(
        "detail",
        json!(if enabled {
            IMAGE_FUSION_UNAVAILABLE
        } else {
            IMAGE_FUSION_DISABLED
        }),
    );
    serde_json::to_value(report).unwrap_or(Value::Null)
}

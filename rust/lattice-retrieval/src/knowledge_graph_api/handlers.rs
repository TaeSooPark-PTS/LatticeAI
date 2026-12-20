use super::view::graph_view_with_layout;
use std::sync::Arc;

use axum::extract::{Path as AxumPath, RawQuery, State};
use axum::http::HeaderMap;
use axum::response::Response;
use lattice_base::pyjson::OrderedMap;

use serde_json::{json, Value};

use super::read;
use super::{
    context_for_query, filter_scoped, list_documents, neighbors, pending_promotions,
    pipeline_payload, provenance_coverage, scoped_documents, stats,
};
use crate::search_api::{http_error, language, ok, Query, RetrievalApiState};

pub(crate) async fn promotions(
    State(state): State<Arc<RetrievalApiState>>,
    headers: HeaderMap,
) -> Response {
    if let Err(refusal) = state.guard_admin(&headers) {
        return refusal;
    }
    match read(&state, pending_promotions).await {
        Ok(pending) => {
            let total = pending.len();
            let mut payload = OrderedMap::new();
            payload.insert("pending", Value::Array(pending));
            payload.insert("total", json!(total));
            ok(&serde_json::to_value(payload).unwrap_or(Value::Null))
        }
        Err(refusal) => refusal,
    }
}

pub(crate) async fn provenance_coverage_route(
    State(state): State<Arc<RetrievalApiState>>,
    headers: HeaderMap,
) -> Response {
    if let Err(refusal) = state.auth().require_user(&headers) {
        return refusal;
    }
    match read(&state, provenance_coverage).await {
        Ok(value) => ok(&value),
        Err(refusal) => refusal,
    }
}

pub(crate) async fn stats_route(
    State(state): State<Arc<RetrievalApiState>>,
    headers: HeaderMap,
) -> Response {
    let (_identity, scope) = match state.guard(&headers) {
        Ok(pair) => pair,
        Err(refusal) => return refusal,
    };
    match read(&state, move |conn| stats(conn, &scope)).await {
        Ok(value) => ok(&value),
        Err(refusal) => refusal,
    }
}

pub(crate) async fn schema_route(
    State(state): State<Arc<RetrievalApiState>>,
    headers: HeaderMap,
) -> Response {
    let (_identity, scope) = match state.guard(&headers) {
        Ok(pair) => pair,
        Err(refusal) => return refusal,
    };
    match read(&state, move |conn| stats(conn, &scope)).await {
        Ok(value) => {
            let mut payload = OrderedMap::new();
            payload.insert(
                "legacy_schema_version",
                value.get("schema_version").cloned().unwrap_or(Value::Null),
            );
            payload.insert(
                "v2_schema_available",
                value
                    .get("v2_schema_available")
                    .cloned()
                    .unwrap_or(Value::Null),
            );
            payload.insert("v2", value.get("v2").cloned().unwrap_or(Value::Null));
            ok(&serde_json::to_value(payload).unwrap_or(Value::Null))
        }
        Err(refusal) => refusal,
    }
}

pub(crate) async fn graph_route(
    State(state): State<Arc<RetrievalApiState>>,
    headers: HeaderMap,
    RawQuery(raw): RawQuery,
) -> Response {
    let query = Query::parse(raw.as_deref());
    let dim = lattice_search::graph_layout::LayoutDim::from_query(query.raw("dim"));
    let access = if dim == lattice_search::graph_layout::LayoutDim::Spatial {
        state
            .spatial_scope(
                &headers,
                raw.as_deref(),
                query
                    .raw("scope")
                    .filter(|s| !matches!(*s, "all" | "workspace")),
            )
            .map(|(user, scope, _)| (user, scope))
    } else {
        state.guard(&headers)
    };
    let (_identity, scope) = match access {
        Ok(pair) => pair,
        Err(refusal) => return refusal,
    };

    let limit = match query.int_or("limit", 300) {
        Ok(limit) => limit,
        Err(refusal) => return refusal,
    };
    let now = crate::routes::naive_local_now();
    let layout = (query.raw("layout") == Some("precomputed")).then(|| state.graph_layout.clone());

    match read(&state, move |conn| {
        graph_view_with_layout(conn, limit, &scope, now, layout.as_deref(), dim)
    })
    .await
    {
        Ok(value) => ok(&value),
        Err(refusal) => refusal,
    }
}

pub(crate) async fn documents_route(
    State(state): State<Arc<RetrievalApiState>>,
    headers: HeaderMap,
    RawQuery(raw): RawQuery,
) -> Response {
    let (_identity, scope) = match state.guard(&headers) {
        Ok(pair) => pair,
        Err(refusal) => return refusal,
    };
    let limit = match Query::parse(raw.as_deref()).int_or("limit", 200) {
        Ok(limit) => limit,
        Err(refusal) => return refusal,
    };
    match read(&state, move |conn| {
        let payload = list_documents(conn, limit)?;
        scoped_documents(conn, payload, &scope)
    })
    .await
    {
        Ok(value) => ok(&value),
        Err(refusal) => refusal,
    }
}

pub(crate) async fn search_route(
    State(state): State<Arc<RetrievalApiState>>,
    headers: HeaderMap,
    RawQuery(raw): RawQuery,
) -> Response {
    let (_identity, scope) = match state.guard(&headers) {
        Ok(pair) => pair,
        Err(refusal) => return refusal,
    };
    let query = Query::parse(raw.as_deref());
    let (q, limit) = match (query.require_str("q"), query.int_or("limit", 30)) {
        (Ok(q), Ok(limit)) => (q, limit),
        (Err(refusal), _) | (_, Err(refusal)) => return refusal,
    };
    if q.trim().is_empty() {
        let mut payload = OrderedMap::new();
        payload.insert("query", json!(q));
        payload.insert("matches", json!([]));
        return ok(&serde_json::to_value(payload).unwrap_or(Value::Null));
    }
    match read(&state, move |conn| {
        let mut payload = lattice_search::keyword::search(
            conn,
            &q,
            limit,
            scope.allowed_workspaces.as_ref(),
            scope.include_legacy_global,
        )?;
        if scope.allowed_workspaces.is_some() {
            let matches = payload
                .get("matches")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            let kept = filter_scoped(conn, matches, &scope)?;
            if let Some(object) = payload.as_object_mut() {
                object.insert("matches".into(), Value::Array(kept));
            }
        }
        Ok(payload)
    })
    .await
    {
        Ok(value) => ok(&value),
        Err(refusal) => refusal,
    }
}

pub(crate) async fn context_route(
    State(state): State<Arc<RetrievalApiState>>,
    headers: HeaderMap,
    RawQuery(raw): RawQuery,
) -> Response {
    let (_identity, scope) = match state.guard(&headers) {
        Ok(pair) => pair,
        Err(refusal) => return refusal,
    };
    let query = Query::parse(raw.as_deref());
    let (q, limit) = match (query.require_str("q"), query.int_or("limit", 6)) {
        (Ok(q), Ok(limit)) => (q, limit),
        (Err(refusal), _) | (_, Err(refusal)) => return refusal,
    };
    let echoed = q.clone();
    match read(&state, move |conn| {
        context_for_query(conn, &q, limit, &scope)
    })
    .await
    {
        Ok(context) => {
            let mut payload = OrderedMap::new();
            payload.insert("query", json!(echoed));
            payload.insert("context", json!(context));
            ok(&serde_json::to_value(payload).unwrap_or(Value::Null))
        }
        Err(refusal) => refusal,
    }
}

pub(crate) async fn neighbors_route(
    State(state): State<Arc<RetrievalApiState>>,
    headers: HeaderMap,
    AxumPath(node_id): AxumPath<String>,
) -> Response {
    let (_identity, scope) = match state.guard(&headers) {
        Ok(pair) => pair,
        Err(refusal) => return refusal,
    };
    let lang = language(&headers);
    if node_id.is_empty() {
        return http_error(400, "graph.node_id_required", lang);
    }
    let scoped = scope.allowed_workspaces.is_some();
    let seed = node_id.clone();
    match read(&state, move |conn| {
        if scoped {
            let visible = filter_scoped(conn, vec![json!({ "id": seed })], &scope)?;
            if visible.is_empty() {
                return Ok(None);
            }
        }
        let mut payload = neighbors(conn, &seed)?;
        if scoped {
            let kept_nodes = filter_scoped(
                conn,
                payload
                    .get("neighbors")
                    .and_then(Value::as_array)
                    .cloned()
                    .unwrap_or_default(),
                &scope,
            )?;
            let kept: Vec<String> = kept_nodes
                .iter()
                .filter_map(|node| node.get("id").and_then(Value::as_str))
                .map(str::to_string)
                .collect();
            let edges: Vec<Value> = payload
                .get("edges")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default()
                .into_iter()
                .filter(|edge| {
                    let endpoint = |key: &str| {
                        edge.get(key)
                            .and_then(Value::as_str)
                            .map(str::to_string)
                            .unwrap_or_default()
                    };
                    let from = endpoint("from");
                    let to = endpoint("to");
                    (from == seed || kept.contains(&from)) && (to == seed || kept.contains(&to))
                })
                .collect();
            if let Some(object) = payload.as_object_mut() {
                object.insert("neighbors".into(), Value::Array(kept_nodes));
                object.insert("edges".into(), Value::Array(edges));
            }
        }
        Ok(Some(payload))
    })
    .await
    {
        Ok(Some(value)) => ok(&value),
        Ok(None) => http_error(404, "graph.node_not_found", lang),
        Err(refusal) => refusal,
    }
}

pub(crate) async fn pipeline_status(
    State(state): State<Arc<RetrievalApiState>>,
    headers: HeaderMap,
) -> Response {
    let (_identity, scope) = match state.guard(&headers) {
        Ok(pair) => pair,
        Err(refusal) => return refusal,
    };
    let now = crate::routes::naive_local_now();
    match read(&state, move |conn| pipeline_payload(conn, &scope, now)).await {
        Ok(value) => ok(&value),
        Err(refusal) => refusal,
    }
}

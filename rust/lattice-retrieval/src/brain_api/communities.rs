use std::sync::Arc;

use axum::extract::{Request, State};
use axum::response::Response;
use serde_json::{json, Value};

use super::auth_scope;
use lattice_retrieval_engine::communities::{
    communities_for, communities_payload, persist_communities, CommunityResult, PersistOutcome,
};
use lattice_retrieval_state::shared::{detail_response, now_iso, ok_json, BrainState, Query};

pub const DEFAULT_LIMIT: usize = 64;
pub const MAX_LIMIT: usize = 512;

fn flag(query: &Query, name: &str) -> bool {
    query
        .get(name)
        .is_some_and(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "1" | "true" | "yes"))
}

fn level_of(query: &Query) -> Result<usize, Response> {
    match query.get("level").map(str::trim).filter(|v| !v.is_empty()) {
        None => Ok(0),
        Some(raw) => match raw.parse::<usize>() {
            Ok(level) if level <= 2 => Ok(level),
            _ => Err(detail_response(400, "level must be 0, 1, or 2")),
        },
    }
}

fn limit_of(query: &Query) -> Result<usize, Response> {
    match query.get("limit").map(str::trim).filter(|v| !v.is_empty()) {
        None => Ok(DEFAULT_LIMIT),
        Some(raw) => raw
            .parse::<usize>()
            .map(|limit| limit.clamp(1, MAX_LIMIT))
            .map_err(|_| detail_response(400, "limit must be a positive integer")),
    }
}

pub(super) async fn load_communities(
    state: &BrainState,
    email: &str,
    workspace_id: &str,
    recompute: bool,
) -> Result<(Arc<CommunityResult>, Option<PersistOutcome>), Response> {
    let viewer = state.graph_viewer(email);
    let ws = workspace_id.to_string();
    let (result, fresh) = state
        .read(move |conn| communities_for(conn, &ws, viewer.as_deref(), recompute, now_iso))
        .await?;
    if !fresh {
        return Ok((result, None));
    }
    let stored = result.clone();
    let outcome = state
        .store()
        .write(move |txn| persist_communities(txn, &stored))
        .await
        .map_err(|err| detail_response(500, &err.to_string()))?;
    Ok((result, Some(outcome)))
}

pub(super) async fn brain_communities(State(state): State<BrainState>, req: Request) -> Response {
    let (email, ws) = match auth_scope(&state, &req, false) {
        Ok(v) => v,
        Err(r) => return r,
    };
    let query = Query::from_uri(req.uri());
    let (level, limit) = match (level_of(&query), limit_of(&query)) {
        (Ok(level), Ok(limit)) => (level, limit),
        (Err(r), _) | (_, Err(r)) => return r,
    };
    let recompute = flag(&query, "recompute");
    match load_communities(&state, &email, &ws, recompute).await {
        Ok((result, outcome)) => {
            let mut payload = communities_payload(&result, level, limit);
            payload["persisted"] = json!(outcome);
            ok_json(&payload)
        }
        Err(response) => response,
    }
}

pub(super) async fn brain_topic_clusters(
    State(state): State<BrainState>,
    req: Request,
) -> Response {
    let (email, ws) = match auth_scope(&state, &req, false) {
        Ok(v) => v,
        Err(r) => return r,
    };
    let query = Query::from_uri(req.uri());
    let level = match level_of(&query) {
        Ok(level) => level,
        Err(r) => return r,
    };
    let (result, _) = match load_communities(&state, &email, &ws, false).await {
        Ok(pair) => pair,
        Err(response) => return response,
    };
    let nodes: std::collections::HashMap<
        &str,
        &lattice_retrieval_engine::communities::CommunityNode,
    > = result
        .input
        .nodes
        .iter()
        .map(|n| (n.id.as_str(), n))
        .collect();
    let mut chosen: Vec<_> = result
        .at_level(level)
        .filter(|s| s.member_count >= 2)
        .collect();
    chosen.sort_by(|a, b| {
        b.member_count
            .cmp(&a.member_count)
            .then_with(|| a.community_id.cmp(&b.community_id))
    });
    let clusters: Vec<Value> = chosen
        .into_iter()
        .map(|summary| {
            let members: Vec<Value> = summary
                .member_ids
                .iter()
                .filter_map(|id| nodes.get(id.as_str()))
                .map(|n| json!({"id": n.id, "title": n.title, "type": n.node_type}))
                .collect();
            json!({
                "cluster_id": summary.community_id,
                "size": summary.member_count,
                "title": summary.title,
                "summary": summary.summary,
                "level": summary.level,
                "parent_id": summary.parent_id,
                "members": members,
            })
        })
        .collect();
    ok_json(&json!({
        "workspace_id": ws,
        "clusters": clusters,
        "algorithm": "leiden",
        "level": level,
        "modularity": result.modularity_at(level),
    }))
}

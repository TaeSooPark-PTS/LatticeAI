use std::sync::Arc;

use axum::body::Bytes;
use axum::extract::State;
use axum::http::HeaderMap;
use axum::response::Response;

use super::{detail, ok, optional, required, run, FieldSpec, Kind, Model, RetrievalApiState};
use lattice_search::communities::global_search::{DEFAULT_MAX_COMMUNITIES, MAX_COMMUNITIES_CAP};
use lattice_search::communities::{communities_for, global_search, GlobalSearchRequest};
use lattice_search::state::shared::now_iso;

pub(crate) const GLOBAL_REQUEST: &[FieldSpec] = &[
    required("query", Kind::Str(1)),
    optional("level", Kind::Int),
    optional("max_communities", Kind::Int),
    optional("workspace_id", Kind::OptStr),
];

pub(super) async fn global_post(
    State(state): State<Arc<RetrievalApiState>>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let model = match Model::parse(&body, GLOBAL_REQUEST) {
        Ok(model) => model,
        Err(refusal) => return refusal,
    };
    let (identity, scope) = match state.guard(&headers) {
        Ok(pair) => pair,
        Err(refusal) => return refusal,
    };
    let workspace_id = model
        .opt_str("workspace_id")
        .map(str::trim)
        .filter(|ws| !ws.is_empty())
        .unwrap_or(lattice_graph_store::DEFAULT_WORKSPACE_ID)
        .to_string();
    if let Some(allowed) = scope.allowed_workspaces.as_ref() {
        if !lattice_graph_store::viewer_scope::workspace_entries(allowed)
            .any(|ws| *ws == workspace_id)
        {
            return detail(403, "workspace is not in your scope");
        }
    }
    let request = GlobalSearchRequest {
        query: model.str("query").trim().to_string(),
        level: model.int("level", 0).clamp(0, 2) as usize,
        max_communities: model
            .int("max_communities", DEFAULT_MAX_COMMUNITIES as i64)
            .clamp(1, MAX_COMMUNITIES_CAP as i64) as usize,
    };
    let viewer = state.auth().graph_viewer(&identity.email);
    match run(&state, move |conn| {
        let (result, _) = communities_for(conn, &workspace_id, viewer.as_deref(), false, now_iso)?;
        Ok(global_search(&result, &request))
    })
    .await
    {
        Ok(value) => ok(&value),
        Err(refusal) => refusal,
    }
}

use lattice_graph_store::viewer_scope::normalize_viewer;

use super::run;
use super::store::{self, Owner};
use crate::search_api::RetrievalApiState;

/// The nodes that a saved collection of `email` finds now, as its owner would see them. Nothing
/// when there is no such collection or it cannot be searched.
pub async fn found_nodes(
    state: &RetrievalApiState,
    email: &str,
    workspace: &str,
    id: &str,
) -> Option<Vec<String>> {
    let scope = state.scope_in(email, workspace)?;
    let owner = Owner {
        id: normalize_viewer(email).unwrap_or_default(),
        workspace: workspace.to_owned(),
    };
    let db = state.require_graph().ok()?;
    let id = id.to_owned();
    let saved = db
        .read(move |conn| store::find(conn, &owner, &id))
        .await
        .ok()??;
    let report = run::search(state, scope.clone(), &saved).await.ok()?;
    let watermark = crate::routes::naive_local_now();
    let results = db
        .read(move |conn| run::results(conn, &scope, &saved, watermark, report))
        .await
        .ok()?;
    let matches = results["matches"].as_array()?.iter();
    Some(
        matches
            .filter_map(|item| item["id"].as_str().map(str::to_owned))
            .collect(),
    )
}

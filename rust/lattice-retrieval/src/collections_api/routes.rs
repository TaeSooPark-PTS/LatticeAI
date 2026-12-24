use std::sync::Arc;

use axum::extract::{DefaultBodyLimit, Path, State};
use axum::http::{header, HeaderMap, HeaderValue};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, patch, post};
use axum::{Json, Router};
use lattice_auth::Identity;
use lattice_graph_store::viewer_scope::{normalize_viewer, workspace_entries};
use serde_json::json;

use super::run::{self, Acknowledgement, CompletedRun};
use super::runs_store;
use super::store::{self, Change, Create, Owner, Update};
use crate::search_api::{detail, engine_error, RetrievalApiState};
use lattice_search::service::Scope;

pub const MOUNTED: &[(&str, &str)] = &[
    ("GET", "/api/collections"),
    ("POST", "/api/collections"),
    ("PATCH", "/api/collections/:id"),
    ("DELETE", "/api/collections/:id"),
    ("POST", "/api/collections/:id/run"),
    ("POST", "/api/collections/:id/seen"),
];

pub fn router(state: Arc<RetrievalApiState>) -> Router {
    Router::new()
        .route("/api/collections", get(list).post(create))
        .route("/api/collections/{id}", patch(update).delete(delete))
        .route("/api/collections/{id}/run", post(execute))
        .route("/api/collections/{id}/seen", post(seen))
        .layer(DefaultBodyLimit::max(24 * 1024))
        .with_state(state)
}

fn context(
    state: &RetrievalApiState,
    headers: &HeaderMap,
) -> Result<(Identity, Scope, Owner), Response> {
    let identity = state.auth().require_user(headers)?;
    let scope = state.collection_scope(&identity);
    let workspace = headers
        .get("x-workspace-id")
        .and_then(|value| value.to_str().ok())
        .filter(|id| !id.is_empty())
        .unwrap_or("personal");
    let allowed = scope.allowed_workspaces.as_ref().map_or_else(
        || identity.is_local_owner() && state.auth().trusted_local_owner(),
        |allowed| workspace_entries(allowed).any(|id| id == workspace),
    );
    if !allowed {
        return Err(missing());
    }
    let owner = Owner {
        id: normalize_viewer(&identity.email).unwrap_or_default(),
        workspace: workspace.to_owned(),
    };
    Ok((identity, scope, owner))
}

fn missing() -> Response {
    detail(404, "Collection not found.")
}

fn invalid() -> Response {
    detail(
        422,
        "Provide a name, a search query of at most 2 KiB, and valid filters.",
    )
}

fn response(value: impl serde::Serialize) -> Response {
    let mut response = Json(value).into_response();
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

async fn list(
    State(state): State<Arc<RetrievalApiState>>,
    headers: HeaderMap,
) -> Result<Response, Response> {
    let (_, _, owner) = context(&state, &headers)?;
    let collections = state
        .require_graph()?
        .read(move |conn| store::list(conn, &owner))
        .await
        .map_err(engine_error)?;
    Ok(response(json!({ "collections": collections })))
}

async fn create(
    State(state): State<Arc<RetrievalApiState>>,
    headers: HeaderMap,
    Json(input): Json<Create>,
) -> Result<Response, Response> {
    let (_, _, owner) = context(&state, &headers)?;
    if !store::validate(&input.name, &input.query, &input.filters) {
        return Err(invalid());
    }
    let saved = state
        .require_graph()?
        .write(move |txn| {
            lattice_graph_store::graph_write::schema::ensure_saved_collections_schema(txn)?;
            store::create(txn, owner, input, crate::routes::naive_local_now())
        })
        .await
        .map_err(engine_error)?;
    let saved =
        saved.ok_or_else(|| detail(409, "You have reached the limit of 200 saved collections."))?;
    Ok(response(saved))
}

async fn update(
    State(state): State<Arc<RetrievalApiState>>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(input): Json<Update>,
) -> Result<Response, Response> {
    let (_, _, owner) = context(&state, &headers)?;
    match state
        .require_graph()?
        .write(move |txn| {
            lattice_graph_store::graph_write::schema::ensure_saved_collections_schema(txn)?;
            store::update(txn, &owner, &id, input, crate::routes::naive_local_now())
        })
        .await
        .map_err(engine_error)?
    {
        Change::Saved(saved) => Ok(response(saved)),
        Change::Missing => Err(missing()),
        Change::Invalid => Err(invalid()),
    }
}

async fn delete(
    State(state): State<Arc<RetrievalApiState>>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Response, Response> {
    let (_, _, owner) = context(&state, &headers)?;
    let removed = state
        .require_graph()?
        .write(move |txn| {
            lattice_graph_store::graph_write::schema::ensure_saved_collections_schema(txn)?;
            store::delete(txn, &owner, &id)
        })
        .await
        .map_err(engine_error)?;
    if !removed {
        return Err(missing());
    }
    Ok(response(json!({"deleted": true})))
}

async fn execute(
    State(state): State<Arc<RetrievalApiState>>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Response, Response> {
    let (identity, scope, owner) = context(&state, &headers)?;
    let db = state.require_graph()?;
    let generation = db.generation();
    let watermark = crate::routes::naive_local_now();
    let (lookup_owner, lookup_id) = (owner.clone(), id.clone());
    let saved = db
        .read(move |conn| store::find(conn, &lookup_owner, &lookup_id))
        .await
        .map_err(engine_error)?
        .ok_or_else(missing)?;
    let report = run::search(&state, scope.clone(), &saved).await?;
    if state.collection_scope(&identity) != scope {
        return Err(run::stale());
    }
    let revision = saved.revision;
    let lookup_owner = owner.clone();
    let (current, mut results) = db
        .read(move |conn| {
            let snapshot = conn.unchecked_transaction()?;
            let current = store::find(&snapshot, &lookup_owner, &saved.id)?;
            Ok((
                current,
                run::results(&snapshot, &scope, &saved, watermark, report)?,
            ))
        })
        .await
        .map_err(engine_error)?;
    if current.is_none_or(|current| current.revision != revision) || db.generation() != generation {
        return Err(run::stale());
    }
    let run_id = lattice_auth::sessions::new_token();
    let run = CompletedRun {
        id: run_id.clone(),
        owner,
        collection: id,
        revision,
        generation,
        watermark,
    };
    let ids = runs_store::result_ids(&results);
    let new_count = results["new_count"].as_i64().unwrap_or(0);
    let boot = state.collection_runs.boot().to_string();
    let change = db
        .write(move |txn| runs_store::record(txn, &run, &boot, &ids, new_count, watermark))
        .await
        .map_err(engine_error)?;
    results["run_id"] = json!(run_id);
    results["change"] = change;
    results["revision"] = json!(revision);
    Ok(response(results))
}

async fn seen(
    State(state): State<Arc<RetrievalApiState>>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(ack): Json<Acknowledgement>,
) -> Result<Response, Response> {
    let (_, _, owner) = context(&state, &headers)?;
    let db = Arc::clone(state.require_graph()?);
    let generation = db.generation();
    let boot = state.collection_runs.boot().to_string();
    let current_db = db.clone();
    let advanced = db
        .write(move |txn| {
            if current_db.generation() != generation {
                return Ok(false);
            }
            let Some(watermark) = runs_store::watermark(txn, &owner, &id, &ack, generation, &boot)?
            else {
                return Ok(false);
            };
            store::seen(txn, &owner, &id, ack.revision, watermark)
        })
        .await
        .map_err(engine_error)?;
    if !advanced {
        return Err(run::stale());
    }
    Ok(response(json!({"seen": true})))
}

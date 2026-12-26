use axum::{
    extract::{DefaultBodyLimit, FromRequestParts, Path},
    http::{request::Parts, StatusCode as Code},
    response::{IntoResponse, Response},
    routing::{get, patch, post},
    Json, Router,
};
use lattice_base::{
    runtime::{hex_lower, sha256_bytes, sha256_text},
    store::CoreError,
};
use lattice_graph_store::graph_write::spatial::{ExportRecord, Partition, Transition};
use lattice_graph_store::graph_write::GraphWriter;
use lattice_retrieval::search_api::RetrievalApiState;
use lattice_search::service::Scope;
use serde::Deserialize;
use serde_json::{json, Value};
use std::{path::PathBuf, sync::Arc};

mod blender;
mod exports;

pub const MOUNTED: &[(&str, &str)] = &[
    ("GET", "/api/spatial/capabilities"),
    ("POST", "/api/spatial/blender/approval"),
    ("GET", "/api/spatial/bookmarks"),
    ("POST", "/api/spatial/bookmarks"),
    ("PATCH", "/api/spatial/bookmarks/:id"),
    ("DELETE", "/api/spatial/bookmarks/:id"),
    ("POST", "/api/spatial/exports"),
    ("GET", "/api/spatial/exports/:job_id"),
    ("DELETE", "/api/spatial/exports/:job_id"),
    ("GET", "/api/spatial/exports/:job_id/events"),
    ("GET", "/api/spatial/exports/:job_id/download"),
    ("POST", "/api/spatial/exports/:job_id/approval"),
];

pub fn router(api: Arc<RetrievalApiState>) -> Router {
    Router::new()
        .route("/api/spatial/capabilities", get(blender::capabilities))
        .route("/api/spatial/blender/approval", post(blender::pin))
        .route("/api/spatial/bookmarks", get(list).post(create))
        .route("/api/spatial/bookmarks/{id}", patch(update).delete(remove))
        .route("/api/spatial/exports", post(exports::create))
        .route(
            "/api/spatial/exports/{job_id}",
            get(exports::get_job).delete(exports::cancel),
        )
        .route("/api/spatial/exports/{job_id}/events", get(exports::events))
        .route(
            "/api/spatial/exports/{job_id}/approval",
            post(exports::approve),
        )
        .route(
            "/api/spatial/exports/{job_id}/download",
            get(exports::download),
        )
        .layer(DefaultBodyLimit::max(65536))
        .with_state(api)
}

struct Access {
    graph: GraphWriter,
    dir: PathBuf,
    partition: Partition,
    owner: bool,
    scope: Scope,
}
impl FromRequestParts<Arc<RetrievalApiState>> for Access {
    type Rejection = Response;
    async fn from_request_parts(
        parts: &mut Parts,
        api: &Arc<RetrievalApiState>,
    ) -> Result<Self, Response> {
        let (identity, scope, workspace) =
            api.spatial_scope(&parts.headers, parts.uri.query(), None)?;
        let graph = api
            .graph()
            .ok_or(Code::SERVICE_UNAVAILABLE.into_response())?
            .clone();
        let workspace = workspace.unwrap_or_else(|| {
            format!(
                "all:{}",
                sha256_text(&json!(scope.allowed_workspaces).to_string())
            )
        });
        Ok(Self {
            graph,
            dir: api.config().data_dir().into(),
            partition: Partition {
                owner: identity.email,
                workspace,
            },
            owner: identity.role == "owner",
            scope,
        })
    }
}

#[derive(Debug)]
struct Failure(Code, &'static str);
impl IntoResponse for Failure {
    fn into_response(self) -> Response {
        (self.0, Json(json!({"code":self.1,"detail":self.1}))).into_response()
    }
}
impl From<CoreError> for Failure {
    fn from(e: CoreError) -> Self {
        match e {
            CoreError::InvalidRequest(_) => BAD,
            _ => INTERNAL,
        }
    }
}
impl From<std::io::Error> for Failure {
    fn from(_: std::io::Error) -> Self {
        INTERNAL
    }
}
type Api<T> = Result<T, Failure>;
const BAD: Failure = Failure(Code::BAD_REQUEST, "invalid_request");
const INTERNAL: Failure = Failure(Code::INTERNAL_SERVER_ERROR, "spatial_error");
const MISSING: Failure = Failure(Code::NOT_FOUND, "not_found");
const DENIED: Failure = Failure(Code::FORBIDDEN, "forbidden");
const CONFLICT: Failure = Failure(Code::CONFLICT, "invalid_transition");
const LIMIT: u64 = 67108864;

fn random_id() -> Api<String> {
    let mut buf = [0; 16];
    getrandom::fill(&mut buf).map_err(|_| INTERNAL)?;
    Ok(hex_lower(&buf))
}

async fn list(a: Access) -> Api<Json<Value>> {
    Ok(Json(
        json!({"bookmarks":a.graph.list_spatial_bookmarks(&a.partition)?}),
    ))
}
async fn create(a: Access, Json(v): Json<Value>) -> Api<(Code, Json<Value>)> {
    let saved = a
        .graph
        .upsert_spatial_bookmark(&a.partition, &random_id()?, &v)?;
    Ok((Code::CREATED, Json(saved)))
}
async fn update(a: Access, Path(id): Path<String>, Json(v): Json<Value>) -> Api<Json<Value>> {
    if !v.is_object() {
        return Err(BAD);
    }
    let saved = a.graph.patch_spatial_bookmark(&a.partition, &id, &v)?;
    if saved.is_null() {
        return Err(MISSING);
    }
    Ok(Json(saved))
}
async fn remove(a: Access, Path(id): Path<String>) -> Api<Code> {
    if !a.graph.soft_delete_spatial_bookmark(&a.partition, &id)? {
        return Err(MISSING);
    }
    Ok(Code::NO_CONTENT)
}

#[cfg(test)]
mod tests;

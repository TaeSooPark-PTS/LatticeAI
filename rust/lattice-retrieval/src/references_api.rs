//! Which documents were made from which sources, and which copies are out of date.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use axum::extract::{RawQuery, State};
use axum::http::HeaderMap;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use lattice_base::store::CoreError;
use lattice_graph_store::graph_write::references::{Reference, FILE};
use lattice_graph_store::graph_write::spatial::Partition;
use lattice_graph_store::graph_write::GraphWriter;
use lattice_search::service::Scope;
use rusqlite::Connection;
use serde::Deserialize;
use serde_json::{json, Value};
use tokio::time::Instant;

use crate::canvas_api::{blocking, partition};
use crate::knowledge_graph_api::{filter_scoped, read};
use crate::search_api::{detail, Query, RetrievalApiState};

pub const MOUNTED: &[(&str, &str)] = &[
    ("GET", "/knowledge-graph/references"),
    ("GET", "/knowledge-graph/references/stale"),
    ("POST", "/knowledge-graph/references/keep"),
    ("POST", "/knowledge-graph/references/forget"),
];

/// How long a reader waits at most for the next change.
const LONGEST_WAIT: Duration = Duration::from_secs(25);
const LOOK_EVERY: Duration = Duration::from_millis(500);
const MAX_LISTED: usize = 2_000;

pub fn router(state: Arc<RetrievalApiState>) -> Router {
    Router::new()
        .route("/knowledge-graph/references", get(references))
        .route("/knowledge-graph/references/stale", get(stale))
        .route("/knowledge-graph/references/keep", post(keep))
        .route("/knowledge-graph/references/forget", post(forget))
        .with_state(state)
}

/// A person with the workspaces that this request may look into.
struct Reader {
    writer: GraphWriter,
    partition: Partition,
    scope: Scope,
}

impl Reader {
    fn of(
        state: &RetrievalApiState,
        headers: &HeaderMap,
        raw: Option<&str>,
    ) -> Result<Self, Response> {
        let (_, scope, _) = state.spatial_scope(headers, raw, None)?;
        let (writer, partition) = partition(state, headers, raw)?;
        Ok(Self {
            writer,
            partition,
            scope,
        })
    }

    /// Whether the document is in a workspace that the request may look into.
    fn may_see(&self, reference: &Reference) -> bool {
        let allowed = self.scope.allowed_workspaces.as_ref();
        reference.workspace == self.partition.workspace
            || (!reference.workspace.starts_with("all:")
                && allowed.is_none_or(|set| set.contains(&reference.workspace)))
    }

    async fn list(
        &self,
        find: impl FnOnce(&GraphWriter, &str) -> Result<Vec<Reference>, CoreError> + Send + 'static,
    ) -> Result<Vec<Reference>, Response> {
        let (writer, owner) = (self.writer.clone(), self.partition.owner.clone());
        let mut found = blocking(move || find(&writer, &owner)).await?;
        found.retain(|reference| self.may_see(reference));
        Ok(found)
    }

    /// The places of one document, one entry for each workspace that holds it.
    async fn places(&self, kind: String, id: String) -> Result<Vec<Partition>, Response> {
        let found = self
            .list(move |writer, owner| writer.references_of(owner, &kind, &id))
            .await?;
        let mut workspaces: Vec<String> = found.into_iter().map(|one| one.workspace).collect();
        workspaces.sort();
        workspaces.dedup();
        if workspaces.is_empty() {
            return Err(detail(404, "document not found"));
        }
        Ok(workspaces
            .into_iter()
            .map(|workspace| Partition {
                owner: self.partition.owner.clone(),
                workspace,
            })
            .collect())
    }
}

/// The titles of the sources that the viewer may see.
fn titles(
    conn: &Connection,
    found: &[Reference],
    scope: &Scope,
) -> Result<BTreeMap<String, String>, CoreError> {
    let mut asked: Vec<&str> = found.iter().map(|one| one.source_id.as_str()).collect();
    asked.sort_unstable();
    asked.dedup();
    let asked = asked.iter().map(|id| json!({ "id": id })).collect();
    let mut titles = BTreeMap::new();
    for item in filter_scoped(conn, asked, scope)? {
        let id = item.get("id").and_then(Value::as_str).unwrap_or_default();
        let title = conn
            .prepare_cached("SELECT title FROM nodes WHERE id = ?1")?
            .query_map([id], |row| row.get(0))?
            .next()
            .transpose()?;
        if let Some(title) = title {
            titles.insert(id.to_string(), title);
        }
    }
    Ok(titles)
}

async fn shown(
    state: &RetrievalApiState,
    scope: Scope,
    mut found: Vec<Reference>,
) -> Result<Value, Response> {
    let total = found.len();
    found.truncate(MAX_LISTED);
    let views = read(state, move |conn| {
        let titles = titles(conn, &found, &scope)?;
        Ok(found
            .iter()
            .map(|one| {
                let mut view = json!(one);
                view["source_title"] = json!(titles.get(&one.source_id));
                view
            })
            .collect::<Vec<_>>())
    })
    .await?;
    Ok(json!({ "references": views, "total": total }))
}

fn text(query: &Query, name: &str) -> Option<String> {
    Some(query.str_or(name, "")).filter(|text| !text.is_empty())
}

async fn references(
    State(state): State<Arc<RetrievalApiState>>,
    headers: HeaderMap,
    RawQuery(raw): RawQuery,
) -> Result<Response, Response> {
    let reader = Reader::of(&state, &headers, raw.as_deref())?;
    let query = Query::parse(raw.as_deref());
    let found = if let Some(source) = text(&query, "source_id") {
        reader
            .list(move |writer, owner| writer.references_to(owner, &source))
            .await?
    } else {
        let id = query.require_str("document_id")?;
        let kind = query.str_or("kind", FILE);
        reader
            .list(move |writer, owner| writer.references_of(owner, &kind, &id))
            .await?
    };
    Ok(Json(shown(&state, reader.scope, found).await?).into_response())
}

/// Answers when the version is another one than `after`, or after the longest wait.
async fn wait_for_change(writer: &GraphWriter, after: Option<i64>) -> Result<i64, Response> {
    let end = Instant::now() + LONGEST_WAIT;
    loop {
        let writer = writer.clone();
        let version = blocking(move || writer.references_version()).await?;
        if after != Some(version) || Instant::now() >= end {
            return Ok(version);
        }
        tokio::time::sleep(LOOK_EVERY).await;
    }
}

async fn stale(
    State(state): State<Arc<RetrievalApiState>>,
    headers: HeaderMap,
    RawQuery(raw): RawQuery,
) -> Result<Response, Response> {
    let reader = Reader::of(&state, &headers, raw.as_deref())?;
    let after = match text(&Query::parse(raw.as_deref()), "after") {
        Some(text) => Some(
            text.parse()
                .map_err(|_| detail(422, "after is not a version"))?,
        ),
        None => None,
    };
    let version = wait_for_change(&reader.writer, after).await?;
    let found = reader
        .list(|writer, owner| writer.stale_references(owner))
        .await?;
    let mut answer = shown(&state, reader.scope, found).await?;
    answer["version"] = json!(version);
    Ok(Json(answer).into_response())
}

#[derive(Deserialize)]
struct KeepBody {
    kind: String,
    document_id: String,
    #[serde(default)]
    source_id: Option<String>,
    /// The version of the list that the person decided on.
    version: i64,
}

async fn keep(
    State(state): State<Arc<RetrievalApiState>>,
    headers: HeaderMap,
    RawQuery(raw): RawQuery,
    Json(body): Json<KeepBody>,
) -> Result<Response, Response> {
    let reader = Reader::of(&state, &headers, raw.as_deref())?;
    let places = reader
        .places(body.kind.clone(), body.document_id.clone())
        .await?;
    let writer = reader.writer;
    let ended = blocking(move || {
        writer.accept_references(
            &places,
            &body.kind,
            &body.document_id,
            body.source_id.as_deref(),
            body.version,
        )
    })
    .await?
    .ok_or_else(|| detail(409, "the sources changed again"))?;
    Ok(Json(json!({ "kept": ended })).into_response())
}

#[derive(Deserialize)]
struct ForgetBody {
    kind: String,
    document_id: String,
}

/// Stops following the sources of a document. The document itself stays as it is.
async fn forget(
    State(state): State<Arc<RetrievalApiState>>,
    headers: HeaderMap,
    RawQuery(raw): RawQuery,
    Json(body): Json<ForgetBody>,
) -> Result<Response, Response> {
    let reader = Reader::of(&state, &headers, raw.as_deref())?;
    if body.kind != FILE {
        return Err(detail(422, "only the sources of a file can be forgotten"));
    }
    let places = reader
        .places(body.kind.clone(), body.document_id.clone())
        .await?;
    let writer = reader.writer;
    blocking(move || {
        for place in &places {
            writer.release_references(place, &body.kind, &body.document_id)?;
        }
        Ok(())
    })
    .await?;
    Ok(Json(json!({ "forgotten": true })).into_response())
}

#[cfg(test)]
mod tests;

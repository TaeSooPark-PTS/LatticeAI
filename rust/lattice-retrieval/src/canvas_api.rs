//! Saved boards of the knowledge canvas and the live state of the sources on its cards.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use axum::extract::{DefaultBodyLimit, Path, RawQuery, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use lattice_base::pytext::{safe_loads, truncate_chars};
use lattice_base::runtime::{hex_lower, sha256_text};
use lattice_base::store::CoreError;
use lattice_graph_store::graph_write::canvas::{Board, BoardSave, MAX_BOARD_BYTES};
use lattice_graph_store::graph_write::spatial::Partition;
use lattice_graph_store::graph_write::GraphWriter;
use lattice_graph_store::temporal_state::node_temporal_states;
use lattice_search::clock::naive_local_now;
use lattice_search::service::Scope;
use rusqlite::Connection;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use crate::knowledge_graph_api::{filter_scoped, read};
use crate::search_api::{detail, engine_error, graph_disabled, Query, RetrievalApiState};

pub const MOUNTED: &[(&str, &str)] = &[
    ("GET", "/canvas/boards"),
    ("GET", "/canvas/boards/:board_id"),
    ("PUT", "/canvas/boards/:board_id"),
    ("DELETE", "/canvas/boards/:board_id"),
    ("GET", "/canvas/segments"),
    ("POST", "/canvas/segments"),
    ("POST", "/canvas/media"),
];

/// The most references that one request may ask about.
const MAX_ASKED: usize = 200;
/// The most passages of one document that a list holds.
const MAX_PASSAGES: usize = 2_000;
const MAX_EXCERPT_CHARS: usize = 400;
const MAX_THUMBNAIL_BYTES: usize = 200_000;
const BOARD_SCHEMA: &str = "lattice.canvas.v1";

pub fn router(state: Arc<RetrievalApiState>) -> Router {
    Router::new()
        .route("/canvas/boards", get(boards))
        .route(
            "/canvas/boards/{board_id}",
            get(board).put(save_board).delete(delete_board),
        )
        .route("/canvas/segments", get(passages).post(segments))
        .route("/canvas/media", post(media))
        // WHY: JSON escaping can double a board on its way here.
        .layer(DefaultBodyLimit::max(2 * MAX_BOARD_BYTES + 65_536))
        .with_state(state)
}

/// A passage of one revision of a document.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SegmentRef {
    pub document_id: String,
    pub revision: String,
    pub segment_id: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SegmentState {
    /// The passage is part of the document as it is now.
    Current,
    /// The document changed and no longer holds the passage, or another one replaced it.
    Superseded,
    /// There is no such passage for this viewer.
    Missing,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SegmentView {
    #[serde(rename = "ref")]
    pub reference: SegmentRef,
    pub state: SegmentState,
    pub title: String,
    pub excerpt: String,
}

struct Document {
    title: String,
    revision: String,
    superseded: bool,
    passages: Vec<(String, String)>,
}

/// The documents among `ids` that the viewer may see, with their passages in reading order.
fn documents(
    conn: &Connection,
    ids: &BTreeSet<&str>,
    scope: &Scope,
) -> Result<BTreeMap<String, Document>, CoreError> {
    let asked = ids.iter().map(|id| json!({ "id": id })).collect();
    let visible: Vec<String> = filter_scoped(conn, asked, scope)?
        .iter()
        .filter_map(|item| Some(item.get("id")?.as_str()?.to_string()))
        .collect();
    let states = node_temporal_states(conn, &visible, naive_local_now())?;
    let mut found = BTreeMap::new();
    for id in visible {
        let title: Option<String> = conn
            .prepare_cached("SELECT title FROM nodes WHERE id = ?1")?
            .query_map([&id], |row| row.get(0))?
            .next()
            .transpose()?;
        let Some(title) = title else { continue };
        let mut passages = conn
            .prepare_cached("SELECT id, text, metadata_json FROM chunks WHERE source_node = ?1")?
            .query_map([&id], |row| {
                let metadata = safe_loads(row.get::<_, Option<String>>(2)?.as_deref());
                let index = metadata.get("index").and_then(Value::as_u64);
                Ok((index.unwrap_or(u64::MAX), row.get(0)?, row.get(1)?))
            })?
            .collect::<Result<Vec<(u64, String, String)>, _>>()?;
        passages.sort();
        let mut digest = Sha256::new();
        for (_, passage, _) in &passages {
            digest.update((passage.len() as u64).to_le_bytes());
            digest.update(passage.as_bytes());
        }
        let superseded = states.get(&id).is_some_and(|state| state.is_superseded());
        found.insert(
            id,
            Document {
                title,
                revision: hex_lower(&digest.finalize()[..12]),
                superseded,
                passages: passages
                    .into_iter()
                    .map(|(_, passage, text)| (passage, text))
                    .collect(),
            },
        );
    }
    Ok(found)
}

fn excerpt(text: &str) -> String {
    truncate_chars(text.trim(), MAX_EXCERPT_CHARS)
}

/// What became of every asked passage, in the order asked.
pub fn segment_views(
    conn: &Connection,
    asked: &[SegmentRef],
    scope: &Scope,
) -> Result<Vec<SegmentView>, CoreError> {
    let ids = asked
        .iter()
        .map(|reference| reference.document_id.as_str())
        .collect();
    let documents = documents(conn, &ids, scope)?;
    Ok(asked
        .iter()
        .map(|reference| {
            let document = documents.get(&reference.document_id);
            let passage = document.and_then(|document| {
                document
                    .passages
                    .iter()
                    .find(|(id, _)| *id == reference.segment_id)
            });
            let state = match (document, passage) {
                (Some(document), Some(_)) if !document.superseded => SegmentState::Current,
                (Some(_), Some(_)) => SegmentState::Superseded,
                (Some(document), None) if document.revision != reference.revision => {
                    SegmentState::Superseded
                }
                _ => SegmentState::Missing,
            };
            SegmentView {
                reference: reference.clone(),
                state,
                title: document.map_or_else(String::new, |document| document.title.clone()),
                excerpt: passage.map_or_else(String::new, |(_, text)| excerpt(text)),
            }
        })
        .collect())
}

/// The passages of one document as it is now, or `None` when the viewer may not see it.
pub fn document_passages(
    conn: &Connection,
    document_id: &str,
    scope: &Scope,
) -> Result<Option<Vec<SegmentView>>, CoreError> {
    let mut documents = documents(conn, &BTreeSet::from([document_id]), scope)?;
    Ok(documents.remove(document_id).map(|document| {
        let state = if document.superseded {
            SegmentState::Superseded
        } else {
            SegmentState::Current
        };
        document
            .passages
            .iter()
            .take(MAX_PASSAGES)
            .map(|(segment_id, text)| SegmentView {
                reference: SegmentRef {
                    document_id: document_id.to_string(),
                    revision: document.revision.clone(),
                    segment_id: segment_id.clone(),
                },
                state,
                title: document.title.clone(),
                excerpt: excerpt(text),
            })
            .collect()
    }))
}

/// Kind and preview of every asked asset that the viewer may see.
pub fn media_views(
    conn: &Connection,
    asked: &[String],
    scope: &Scope,
) -> Result<Vec<Value>, CoreError> {
    let items = asked.iter().map(|id| json!({ "id": id })).collect();
    let mut views = Vec::new();
    for item in filter_scoped(conn, items, scope)? {
        let id = item.get("id").and_then(Value::as_str).unwrap_or_default();
        let found: Option<(String, Option<String>)> = conn
            .prepare_cached("SELECT type, metadata_json FROM nodes WHERE id = ?1")?
            .query_map([id], |row| Ok((row.get(0)?, row.get(1)?)))?
            .next()
            .transpose()?;
        let Some((node_type, metadata)) = found else {
            continue;
        };
        let metadata = safe_loads(metadata.as_deref());
        let field = |key: &str| metadata.get(key).and_then(Value::as_str);
        let media_type = field("media_type")
            .or_else(|| field("mime_type"))
            .map_or_else(|| node_type.to_lowercase(), str::to_string);
        // WHY: only an embedded picture may load, so that a stored address cannot call home.
        let thumbnail = field("thumbnail").filter(|url| {
            url.starts_with("data:image/")
                && !url.starts_with("data:image/svg")
                && url.len() <= MAX_THUMBNAIL_BYTES
        });
        views.push(json!({
            "asset_id": id,
            "media_type": media_type,
            "thumbnail_url": thumbnail,
        }));
    }
    Ok(views)
}

#[derive(Deserialize)]
struct SegmentsBody {
    refs: Vec<SegmentRef>,
}

#[derive(Deserialize)]
struct MediaBody {
    asset_ids: Vec<String>,
}

#[derive(Deserialize)]
struct BoardBody {
    name: String,
    base_version: i64,
    content: String,
}

fn viewer(
    state: &RetrievalApiState,
    headers: &HeaderMap,
    raw: Option<&str>,
) -> Result<Scope, Response> {
    let (_, scope, _) = state.spatial_scope(headers, raw, None)?;
    Ok(scope)
}

async fn segments(
    State(state): State<Arc<RetrievalApiState>>,
    headers: HeaderMap,
    RawQuery(raw): RawQuery,
    Json(body): Json<SegmentsBody>,
) -> Result<Response, Response> {
    let scope = viewer(&state, &headers, raw.as_deref())?;
    if body.refs.len() > MAX_ASKED {
        return Err(detail(422, "too many references"));
    }
    let views = read(&state, move |conn| segment_views(conn, &body.refs, &scope)).await?;
    Ok(Json(json!({ "segments": views })).into_response())
}

async fn passages(
    State(state): State<Arc<RetrievalApiState>>,
    headers: HeaderMap,
    RawQuery(raw): RawQuery,
) -> Result<Response, Response> {
    let scope = viewer(&state, &headers, raw.as_deref())?;
    let document = Query::parse(raw.as_deref()).require_str("document_id")?;
    read(&state, move |conn| {
        document_passages(conn, &document, &scope)
    })
    .await?
    .map(|views| Json(json!({ "segments": views })).into_response())
    .ok_or_else(|| detail(404, "document not found"))
}

async fn media(
    State(state): State<Arc<RetrievalApiState>>,
    headers: HeaderMap,
    RawQuery(raw): RawQuery,
    Json(body): Json<MediaBody>,
) -> Result<Response, Response> {
    let scope = viewer(&state, &headers, raw.as_deref())?;
    if body.asset_ids.len() > MAX_ASKED {
        return Err(detail(422, "too many assets"));
    }
    let views = read(&state, move |conn| {
        media_views(conn, &body.asset_ids, &scope)
    })
    .await?;
    Ok(Json(json!({ "media": views })).into_response())
}

/// The boards of this person in this workspace.
pub(crate) fn partition(
    state: &RetrievalApiState,
    headers: &HeaderMap,
    raw: Option<&str>,
) -> Result<(GraphWriter, Partition), Response> {
    let (identity, scope, workspace) = state.spatial_scope(headers, raw, None)?;
    let writer = state.graph().ok_or_else(graph_disabled)?.clone();
    let workspace = workspace.unwrap_or_else(|| {
        format!(
            "all:{}",
            sha256_text(&json!(scope.allowed_workspaces).to_string())
        )
    });
    Ok((
        writer,
        Partition {
            owner: identity.email,
            workspace,
        },
    ))
}

pub(crate) async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> Result<T, CoreError> + Send + 'static,
) -> Result<T, Response> {
    tokio::task::spawn_blocking(work)
        .await
        .map_err(|_| detail(500, "storage failed"))?
        .map_err(|error| match error {
            CoreError::InvalidRequest(message) => detail(400, &message),
            other => engine_error(other),
        })
}

fn record(board: Board) -> Value {
    json!({
        "board_id": board.id,
        "name": board.name,
        "version": board.version,
        "updated_at": board.updated_at,
        "content": board.content,
    })
}

async fn boards(
    State(state): State<Arc<RetrievalApiState>>,
    headers: HeaderMap,
    RawQuery(raw): RawQuery,
) -> Result<Response, Response> {
    let (writer, owner) = partition(&state, &headers, raw.as_deref())?;
    let boards = blocking(move || writer.canvas_boards(&owner)).await?;
    let boards: Vec<Value> = boards.into_iter().map(record).collect();
    Ok(Json(json!({ "boards": boards })).into_response())
}

async fn board(
    State(state): State<Arc<RetrievalApiState>>,
    headers: HeaderMap,
    Path(id): Path<String>,
    RawQuery(raw): RawQuery,
) -> Result<Response, Response> {
    let (writer, owner) = partition(&state, &headers, raw.as_deref())?;
    blocking(move || writer.canvas_board(&owner, &id))
        .await?
        .map(|board| Json(record(board)).into_response())
        .ok_or_else(|| detail(404, "canvas board not found"))
}

async fn save_board(
    State(state): State<Arc<RetrievalApiState>>,
    headers: HeaderMap,
    Path(id): Path<String>,
    RawQuery(raw): RawQuery,
    Json(body): Json<BoardBody>,
) -> Result<Response, Response> {
    let (writer, owner) = partition(&state, &headers, raw.as_deref())?;
    let saved = blocking(move || {
        let content: Value = serde_json::from_str(&body.content).unwrap_or_default();
        if content["schema"] != BOARD_SCHEMA {
            return Err(CoreError::InvalidRequest("unknown canvas format".into()));
        }
        writer.save_canvas_board(&owner, &id, &body.name, body.base_version, &body.content)
    })
    .await?;
    Ok(match saved {
        BoardSave::Saved(board) => Json(record(board)).into_response(),
        BoardSave::Conflict(version) => (
            StatusCode::CONFLICT,
            Json(json!({ "detail": "the board changed since it was opened", "version": version })),
        )
            .into_response(),
    })
}

async fn delete_board(
    State(state): State<Arc<RetrievalApiState>>,
    headers: HeaderMap,
    Path(id): Path<String>,
    RawQuery(raw): RawQuery,
) -> Result<Response, Response> {
    let (writer, owner) = partition(&state, &headers, raw.as_deref())?;
    if blocking(move || writer.delete_canvas_board(&owner, &id)).await? {
        Ok(StatusCode::NO_CONTENT.into_response())
    } else {
        Err(detail(404, "canvas board not found"))
    }
}

#[cfg(test)]
pub(crate) mod tests;

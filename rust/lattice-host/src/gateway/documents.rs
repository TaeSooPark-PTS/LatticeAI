//! Reports of the extensions about the open page or file.

use std::sync::Arc;

use axum::extract::{FromRequestParts, State};
use axum::http::request::Parts;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::{Json, Router};
use lattice_auth::AuthState;
use lattice_packs::packs::Order;
use lattice_plugin_api::types::{Confidentiality, ErrorCode, Integrity, PackError, TrustLabel};
use serde::Deserialize;
use serde_json::{json, Value};

use super::packs::PacksState;
use crate::worker_gateway::documents::{Client, Documents};

pub const MOUNTED: &[(&str, &str)] = &[
    ("GET", "/api/documents/reports"),
    ("POST", "/api/documents/reports"),
];

/// The pack that compares what a document says with what its program says.
const CONNECTOR: &str = "ide-browser-connector";

#[derive(Clone)]
pub struct DocumentsState {
    pub auth: Arc<AuthState>,
    pub packs: PacksState,
    pub documents: Arc<Documents>,
}

pub fn router(state: DocumentsState) -> Router {
    Router::new()
        .route("/api/documents/reports", get(live).post(report))
        .with_state(state)
}

struct Admin;

impl FromRequestParts<DocumentsState> for Admin {
    type Rejection = Response;

    async fn from_request_parts(
        parts: &mut Parts,
        state: &DocumentsState,
    ) -> Result<Self, Response> {
        state.auth.require_admin(&parts.headers)?;
        Ok(Self)
    }
}

/// What an extension tells. Without `document` the open page could not be read.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Report {
    client: Client,
    /// Whether the extension checks documents at all.
    #[serde(default = "yes")]
    on: bool,
    #[serde(default)]
    document: Option<Value>,
}

const fn yes() -> bool {
    true
}

struct Failure(PackError);

impl IntoResponse for Failure {
    fn into_response(self) -> Response {
        let status = match self.0.code {
            ErrorCode::InvalidInput => StatusCode::BAD_REQUEST,
            _ => StatusCode::SERVICE_UNAVAILABLE,
        };
        (status, Json(json!({"detail": self.0.message}))).into_response()
    }
}

/// Whether the owner has not switched the pack on, so that nothing can be checked.
fn is_off(error: &PackError) -> bool {
    matches!(error.code, ErrorCode::NotFound | ErrorCode::Denied)
}

fn text<'a>(value: &'a Value, path: &str) -> &'a str {
    value.pointer(path).and_then(Value::as_str).unwrap_or("")
}

/// Runs the check with the last accepted state of the same document.
fn check(state: &DocumentsState, client: Client, document: Value) -> Result<Value, PackError> {
    let (action, key, title) = if client.is_editor() {
        ("editor", "/file", "/file")
    } else {
        ("browser", "/sender/document_id", "/page/title")
    };
    let id = format!("{client:?}:{}", text(&document, key));
    let title = text(&document, title).to_owned();
    let mut input = document;
    let Some(fields) = input.as_object_mut() else {
        return Err(PackError::new(ErrorCode::InvalidInput, "no document"));
    };
    fields.insert(action.into(), json!(client));
    fields.remove("before");
    if let Some(before) = state.documents.before(&id) {
        fields.insert("before".into(), before);
    }
    let order = Order {
        pack: CONNECTOR.into(),
        action: action.into(),
        input,
        files: Vec::new(),
        locale: "en".into(),
        utc_offset_minutes: 0,
        label: TrustLabel {
            integrity: Integrity::ExternalContent,
            confidentiality: Confidentiality::LocalOnly,
            ..TrustLabel::user_direct()
        },
    };
    let facts = state.packs.ask(&order);
    match &facts {
        Ok(facts) => {
            if let Some(revision) = facts.get("document").filter(|_| facts["usable"] == true) {
                state.documents.accept(&id, revision.clone());
            }
            state.documents.note(client, &title, Some(facts.clone()));
        }
        // WHY: without the pack nothing vouches for a page, so desktop control keeps its own rules.
        Err(error) if is_off(error) => state.documents.leave(client),
        Err(_) => state.documents.note(client, "", None),
    }
    facts
}

async fn live(State(state): State<DocumentsState>, _: Admin) -> Json<Value> {
    Json(json!({"reporting": state.documents.live()}))
}

async fn report(
    State(state): State<DocumentsState>,
    _: Admin,
    Json(report): Json<Report>,
) -> Result<Json<Value>, Failure> {
    if !report.on {
        state.documents.leave(report.client);
        return Ok(Json(json!({"checked": false, "reason": "off"})));
    }
    let Some(document) = report.document else {
        state.documents.note(report.client, "", None);
        return Ok(Json(json!({"checked": false, "reason": "unreadable"})));
    };
    let client = report.client;
    let checked = tokio::task::spawn_blocking(move || check(&state, client, document))
        .await
        .map_err(|error| Failure(PackError::internal(error.to_string())))?;
    match checked {
        Ok(facts) => Ok(Json(json!({
            "checked": true, "usable": facts["usable"], "surface": facts["surface"],
            "signs": facts["signs"], "places": facts["places"],
        }))),
        Err(error) if is_off(&error) => {
            Ok(Json(json!({"checked": false, "reason": "pack_is_off"})))
        }
        Err(error) => Err(Failure(error)),
    }
}

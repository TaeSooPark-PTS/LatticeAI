//! Speech on this computer over HTTP: models, a live socket for one conversation, and meetings.
//!
//! No sound leaves the computer. The models run in a process that has no network.

mod brake;
pub mod engine;
mod meetings;
mod models;
mod session;

use std::path::Path;
use std::sync::Arc;

use axum::extract::ws::WebSocketUpgrade;
use axum::extract::{FromRequestParts, Path as Parameter, State};
use axum::http::request::Parts;
use axum::http::{HeaderMap, Method, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use lattice_agent::seam::interruptions::Interruptions;
use lattice_auth::{AuthState, WorkspaceResolver};
use lattice_base::resource::tasks::spawn_service;
use lattice_base::resource::WorkClass;
use lattice_chat::publication::{PublicationGate, Revoked};
use lattice_control_core::AtomicKillSwitch;
use lattice_graph_store::graph_write::GraphWriter;
use lattice_inferd::models::known;
use lattice_retrieval::search_api::RetrievalApiState;
use serde::Deserialize;
use serde_json::json;
use tokio::sync::Semaphore;

use self::brake::Brake;
use self::engine::{Connector, Engine, SpeechProgram};
use self::meetings::Notebook;
pub use self::models::folder;
use self::models::Models;
use super::harness::model_setup::HttpModelFetcher;

pub const MOUNTED: &[(&str, &str)] = &[
    ("GET", "/api/speech/models"),
    ("POST", "/api/speech/models/:name"),
    ("DELETE", "/api/speech/models/:name"),
    ("GET", "/api/speech/live"),
    ("GET", "/api/speech/meetings"),
    ("GET", "/api/speech/meetings/:meeting_id"),
    ("DELETE", "/api/speech/meetings/:meeting_id"),
    ("POST", "/api/speech/meetings/:meeting_id/graph"),
];

/// Conversations at the same time. Each has a process with its own models.
const MOST_SESSIONS: usize = 4;
const MOST_MESSAGE_BYTES: usize = 256 * 1024;

/// What speech needs from the application.
pub struct SpeechServices {
    pub auth: Arc<AuthState>,
    pub retrieval: Arc<RetrievalApiState>,
    pub resolver: Arc<dyn WorkspaceResolver>,
    pub graph: GraphWriter,
    pub publication: Arc<PublicationGate>,
    pub interruptions: Interruptions,
    pub switch: AtomicKillSwitch,
}

#[derive(Clone)]
pub struct SpeechState {
    services: Arc<SpeechServices>,
    models: Models,
    connector: Arc<dyn Connector>,
    sessions: Arc<Semaphore>,
}

impl SpeechState {
    pub fn new(services: SpeechServices, data_dir: &Path) -> Self {
        let models = Models::new(data_dir);
        let program = SpeechProgram::installed(models.root().to_path_buf());
        Self {
            services: Arc::new(services),
            models,
            connector: Arc::new(program),
            sessions: Arc::new(Semaphore::new(MOST_SESSIONS)),
        }
    }

    /// Uses another speech process.
    pub fn with_connector(mut self, connector: Arc<dyn Connector>) -> Self {
        self.connector = connector;
        self
    }
}

pub fn router(state: SpeechState) -> Router {
    Router::new()
        .route("/api/speech/models", get(list_models))
        .route(
            "/api/speech/models/{name}",
            post(install_model).delete(remove_model),
        )
        .route("/api/speech/live", get(live))
        .route("/api/speech/meetings", get(meetings::list))
        .route(
            "/api/speech/meetings/{meeting_id}",
            get(meetings::read).delete(meetings::remove),
        )
        .route(
            "/api/speech/meetings/{meeting_id}/graph",
            post(meetings::confirm),
        )
        .with_state(state)
}

fn detail(status: StatusCode, text: &str) -> Response {
    (status, Json(json!({ "detail": text }))).into_response()
}

/// Whether one person may still read and write what they could when they came.
struct Access {
    services: Arc<SpeechServices>,
    headers: HeaderMap,
    email: String,
    workspace: Option<String>,
}

impl Access {
    fn user(&self) -> Option<&str> {
        Some(self.email.as_str()).filter(|email| !email.is_empty())
    }

    fn workspace(&self) -> Option<&str> {
        self.workspace.as_deref()
    }

    fn check(&self) -> Result<(), Revoked> {
        let identity = self
            .services
            .auth
            .require_user(&self.headers)
            .map_err(|_| Revoked::Scope)?;
        if identity.email != self.email {
            return Err(Revoked::Scope);
        }
        self.services
            .resolver
            .resolve_write_scope(self.workspace(), self.user())
            .map(drop)
            .map_err(|_| Revoked::Workspace)
    }
}

/// Who calls, in the workspace that they chose.
struct Person {
    access: Access,
}

impl Person {
    fn notebook(&self, state: &SpeechState) -> Notebook {
        let workspace = self.access.workspace().unwrap_or("personal");
        Notebook::new(state.services.graph.clone(), &self.access.email, workspace)
    }
}

impl FromRequestParts<SpeechState> for Person {
    type Rejection = Response;

    async fn from_request_parts(parts: &mut Parts, state: &SpeechState) -> Result<Self, Response> {
        let (identity, _, workspace) =
            state
                .services
                .retrieval
                .spatial_scope(&parts.headers, parts.uri.query(), None)?;
        Ok(Self {
            access: Access {
                services: Arc::clone(&state.services),
                headers: parts.headers.clone(),
                email: identity.email,
                workspace,
            },
        })
    }
}

async fn list_models(State(state): State<SpeechState>, _: Person) -> Response {
    let missing = state.connector.missing();
    let models = state.models.clone();
    match tokio::task::spawn_blocking(move || models.list()).await {
        Ok(models) => Json(json!({
            "available": missing.is_none(), "reason": missing, "models": models,
        }))
        .into_response(),
        Err(error) => detail(StatusCode::INTERNAL_SERVER_ERROR, &error.to_string()),
    }
}

/// The person has seen the terms that a model names.
#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct Agreement {
    #[serde(default)]
    notice_seen: bool,
}

async fn install_model(
    State(state): State<SpeechState>,
    headers: HeaderMap,
    Parameter(name): Parameter<String>,
    Json(agreement): Json<Agreement>,
) -> Response {
    if let Err(refusal) = state.services.auth.require_admin(&headers) {
        return refusal;
    }
    let Some(model) = known(&name) else {
        return detail(StatusCode::NOT_FOUND, "there is no such speech model");
    };
    if model.notice.is_some() && !agreement.notice_seen {
        return detail(
            StatusCode::CONFLICT,
            "the terms of this model have to be read first",
        );
    }
    let fetcher = match HttpModelFetcher::new() {
        Ok(fetcher) => fetcher,
        Err(error) => return detail(StatusCode::SERVICE_UNAVAILABLE, &error.to_string()),
    };
    if state.models.begin(model.name) {
        let models = state.models.clone();
        spawn_service("speech.install", WorkClass::Foreground, async move {
            models.install(model, &fetcher).await;
        });
    }
    (StatusCode::ACCEPTED, Json(json!({"name": model.name}))).into_response()
}

async fn remove_model(
    State(state): State<SpeechState>,
    headers: HeaderMap,
    Parameter(name): Parameter<String>,
) -> Response {
    if let Err(refusal) = state.services.auth.require_admin(&headers) {
        return refusal;
    }
    let Some(model) = known(&name) else {
        return detail(StatusCode::NOT_FOUND, "there is no such speech model");
    };
    match state.models.remove(model) {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(error) => detail(StatusCode::INTERNAL_SERVER_ERROR, &error.to_string()),
    }
}

async fn live(
    State(state): State<SpeechState>,
    person: Person,
    headers: HeaderMap,
    upgrade: WebSocketUpgrade,
) -> Response {
    // WHY: browsers open sockets across sites with cookies, so this has to pass as a change would.
    let policy = state.services.auth.csrf_policy();
    let decision = policy.evaluate_headers(&Method::POST, &headers, None);
    if !decision.allowed {
        return detail(StatusCode::FORBIDDEN, decision.reason.as_str());
    }
    if let Err(revoked) = person.access.check() {
        return detail(StatusCode::FORBIDDEN, revoked.as_str());
    }
    let Ok(place) = Arc::clone(&state.sessions).try_acquire_owned() else {
        return detail(
            StatusCode::SERVICE_UNAVAILABLE,
            "too many voice conversations are open",
        );
    };
    let services = &state.services;
    let parts = session::Parts {
        engine: Engine::new(Arc::clone(&state.connector)),
        brake: Brake::new(
            services.interruptions.clone(),
            services.switch.clone(),
            &person.access.email,
        ),
        gate: Arc::clone(&services.publication),
        notebook: person.notebook(&state),
        access: person.access,
    };
    upgrade
        .max_message_size(MOST_MESSAGE_BYTES)
        .on_upgrade(move |socket| async move {
            session::run(socket, parts).await;
            drop(place);
        })
}

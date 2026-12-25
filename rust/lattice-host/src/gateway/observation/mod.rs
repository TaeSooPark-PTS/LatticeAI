//! What this device noticed for a day, and the memories that wait for a person.
//!
//! Every route is for an administrator. Nothing is noticed before one turned it on.

pub mod chat;
pub mod filter;
pub mod pages;
pub mod settings;
pub mod watch;

use std::sync::Arc;

use axum::extract::{FromRequestParts, Path, Query, State};
use axum::http::request::Parts as RequestParts;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, post, put};
use axum::{Json, Router};
use lattice_auth::audit::record_in_chain;
use lattice_auth::{AuditRisk, AuthState};
use lattice_base::store::perception::Source;
use lattice_harness::memory::MemoryReview;
use lattice_harness_api::ids::MemoryId;
use serde::Deserialize;
use serde_json::{json, Map, Value};

use pages::Page;
use settings::Settings;
pub use watch::{Observation, Parts};

pub const MOUNTED: &[(&str, &str)] = &[
    ("GET", "/api/observation"),
    ("PUT", "/api/observation/settings"),
    ("GET", "/api/observation/items"),
    ("DELETE", "/api/observation/items"),
    ("DELETE", "/api/observation/items/:item_id"),
    ("POST", "/api/observation/terminal"),
    ("POST", "/api/observation/browser"),
    ("GET", "/api/memory-reviews"),
    ("POST", "/api/memory-reviews/consolidate"),
    ("POST", "/api/memory-reviews/:memory_id/approve"),
    ("POST", "/api/memory-reviews/:memory_id/reject"),
];

const MOST_ITEMS: usize = 200;

#[derive(Clone)]
pub struct ObservationState {
    pub auth: Arc<AuthState>,
    pub observation: Arc<Observation>,
}

pub fn router(state: ObservationState) -> Router {
    Router::new()
        .route("/api/observation", get(overview))
        .route("/api/observation/settings", put(change))
        .route("/api/observation/items", get(items).delete(clear))
        .route("/api/observation/items/{item_id}", delete(forget))
        .route("/api/observation/terminal", post(typed))
        .route("/api/observation/browser", post(opened))
        .route("/api/memory-reviews", get(reviews))
        .route("/api/memory-reviews/consolidate", post(consolidate))
        .route("/api/memory-reviews/{memory_id}/approve", post(approve))
        .route("/api/memory-reviews/{memory_id}/reject", post(reject))
        .with_state(state)
}

struct Failure(StatusCode, String);

impl Failure {
    fn missing(what: &str) -> Self {
        Self(StatusCode::NOT_FOUND, format!("{what} was not found"))
    }
}

impl From<String> for Failure {
    fn from(detail: String) -> Self {
        Self(StatusCode::INTERNAL_SERVER_ERROR, detail)
    }
}

impl IntoResponse for Failure {
    fn into_response(self) -> Response {
        (self.0, Json(json!({"detail": self.1}))).into_response()
    }
}

type Api = Result<Json<Value>, Failure>;

struct Admin(String);

impl FromRequestParts<ObservationState> for Admin {
    type Rejection = Response;

    async fn from_request_parts(
        parts: &mut RequestParts,
        state: &ObservationState,
    ) -> Result<Self, Response> {
        let identity = state.auth.require_admin(&parts.headers)?;
        Ok(Self(identity.email))
    }
}

/// Runs work with the stores away from the request threads.
async fn blocking(
    state: &ObservationState,
    work: impl FnOnce(&Observation) -> Api + Send + 'static,
) -> Api {
    let observation = Arc::clone(&state.observation);
    tokio::task::spawn_blocking(move || work(&observation))
        .await
        .map_err(|error| Failure::from(error.to_string()))?
}

/// Notes a decision in the audit chain, without any text that was noticed.
fn note(
    observation: &Observation,
    admin: &Admin,
    action: &str,
    about: Value,
) -> Result<(), Failure> {
    let mut fields = Map::new();
    fields.insert("user_email".into(), json!(admin.0));
    fields.insert("action".into(), json!(action));
    fields.insert("about".into(), about);
    record_in_chain(
        observation.data_dir(),
        "observation_changed",
        fields,
        AuditRisk::High,
    )
    .map(|_| ())
    .map_err(|error| Failure::from(format!("{error:?}")))
}

fn describe(observation: &Observation) -> Api {
    let counts: Map<String, Value> = observation
        .counts()?
        .into_iter()
        .map(|(source, count)| (source.as_str().into(), json!(count)))
        .collect();
    let last: Map<String, Value> = observation
        .last()
        .into_iter()
        .map(|(source, outcome)| (source.as_str().into(), json!(outcome)))
        .collect();
    let desktop = lattice_computer::tcc_report();
    Ok(Json(json!({
        "settings": observation.settings(),
        "counts": counts,
        "last": last,
        "clipboard": observation.parts.clipboard.access(),
        "accessibility": desktop.accessibility,
        "screen_recording": desktop.screen_recording,
    })))
}

async fn overview(State(state): State<ObservationState>, _: Admin) -> Api {
    blocking(&state, describe).await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Change {
    screen: Option<bool>,
    clipboard: Option<bool>,
    terminal: Option<bool>,
    browser: Option<bool>,
    chat: Option<bool>,
    hours: Option<u8>,
    excluded: Option<Vec<String>>,
    consolidate: Option<bool>,
}

impl Change {
    fn onto(self, old: Settings) -> Settings {
        Settings {
            screen: self.screen.unwrap_or(old.screen),
            clipboard: self.clipboard.unwrap_or(old.clipboard),
            terminal: self.terminal.unwrap_or(old.terminal),
            browser: self.browser.unwrap_or(old.browser),
            chat: self.chat.unwrap_or(old.chat),
            hours: self.hours.unwrap_or(old.hours),
            excluded: self.excluded.unwrap_or(old.excluded),
            consolidate: self.consolidate.unwrap_or(old.consolidate),
        }
        .checked()
    }
}

async fn change(
    State(state): State<ObservationState>,
    admin: Admin,
    Json(change): Json<Change>,
) -> Api {
    blocking(&state, move |observation| {
        let old = observation.settings();
        let new = change.onto(old.clone());
        let opens = (new.chat && !old.chat)
            || Source::ALL
                .iter()
                .any(|source| new.notices(*source) && !old.notices(*source));
        let sources: Vec<&str> = Source::ALL
            .iter()
            .filter(|source| new.notices(**source))
            .map(|source| source.as_str())
            .collect();
        let about = json!({"sources": sources, "chat": new.chat, "hours": new.hours,
            "consolidate": new.consolidate});
        let noted = note(observation, &admin, "changed what is noticed", about);
        // WHY: turning something off must work even when the audit log does not.
        if opens {
            noted?;
        }
        observation.change(new)?;
        describe(observation)
    })
    .await
}

#[derive(Deserialize)]
struct Wanted {
    source: Option<Source>,
    #[serde(default)]
    q: String,
}

async fn items(
    State(state): State<ObservationState>,
    _: Admin,
    Query(wanted): Query<Wanted>,
) -> Api {
    blocking(&state, move |observation| {
        let found = observation.find(wanted.source, &wanted.q, MOST_ITEMS)?;
        Ok(Json(json!({"items": found})))
    })
    .await
}

async fn clear(
    State(state): State<ObservationState>,
    _: Admin,
    Query(wanted): Query<Wanted>,
) -> Api {
    blocking(&state, move |observation| {
        let deleted = match observation.existing()? {
            Some(store) => store
                .clear(wanted.source)
                .map_err(|error| error.to_string())?,
            None => 0,
        };
        Ok(Json(json!({"deleted": deleted})))
    })
    .await
}

async fn forget(State(state): State<ObservationState>, _: Admin, Path(id): Path<i64>) -> Api {
    blocking(&state, move |observation| {
        let gone = match observation.existing()? {
            Some(store) => store.forget(id).map_err(|error| error.to_string())?,
            None => false,
        };
        if gone {
            Ok(Json(json!({"deleted": 1})))
        } else {
            Err(Failure::missing("the text"))
        }
    })
    .await
}

#[derive(Deserialize)]
struct Typed {
    command: String,
}

async fn typed(State(state): State<ObservationState>, _: Admin, Json(typed): Json<Typed>) -> Api {
    blocking(&state, move |observation| {
        let outcome = observation.typed(&typed.command)?;
        Ok(Json(json!({"outcome": outcome})))
    })
    .await
}

/// What the extension of a browser read from the tab in front.
async fn opened(State(state): State<ObservationState>, _: Admin, Json(page): Json<Page>) -> Api {
    if page.is_too_long() {
        return Err(Failure(
            StatusCode::PAYLOAD_TOO_LARGE,
            "the page is too long".into(),
        ));
    }
    blocking(&state, move |observation| {
        let (outcome, kept) = observation.opened(&page)?;
        Ok(Json(json!({"outcome": outcome, "kept": kept})))
    })
    .await
}

fn waiting(observation: &Observation) -> Api {
    let reviews: Vec<Value> = observation
        .memory()?
        .pending_reviews()
        .map_err(|error| error.to_string())?
        .into_iter()
        .map(|review: MemoryReview| {
            json!({
                "id": review.memory_id,
                "tier": review.tier,
                "text": review.text,
                "replaces": review.superseded_text,
                "reason": review.reason,
                "staged_ms": review.staged_ms,
            })
        })
        .collect();
    Ok(Json(json!({"reviews": reviews})))
}

async fn reviews(State(state): State<ObservationState>, _: Admin) -> Api {
    blocking(&state, waiting).await
}

async fn consolidate(State(state): State<ObservationState>, _: Admin) -> Api {
    state.observation.consolidate().await?;
    blocking(&state, waiting).await
}

async fn decide(state: &ObservationState, admin: Admin, id: String, approve: bool) -> Api {
    blocking(state, move |observation| {
        let id = MemoryId::new(id);
        let memory = observation.memory()?;
        let waits = memory
            .pending_reviews()
            .map_err(|error| error.to_string())?
            .iter()
            .any(|review| review.memory_id == id);
        if !waits {
            return Err(Failure::missing("the review"));
        }
        let decided = if approve {
            note(observation, &admin, "approved a memory", json!(id))?;
            memory.approve_review(&id).map(|_| ())
        } else {
            memory.reject_review(&id)
        };
        decided.map_err(|error| error.to_string())?;
        waiting(observation)
    })
    .await
}

async fn approve(
    State(state): State<ObservationState>,
    admin: Admin,
    Path(id): Path<String>,
) -> Api {
    decide(&state, admin, id, true).await
}

async fn reject(
    State(state): State<ObservationState>,
    admin: Admin,
    Path(id): Path<String>,
) -> Api {
    decide(&state, admin, id, false).await
}

//! What the application does on the screen of this device, and what a person asks about it.
//!
//! Everybody who is signed in sees that something is captured or controlled and can stop it.
//! Reading the screen, repeating steps on it and going on after a stop is for administrators.

pub mod macros;
pub mod question;
pub mod state;

use std::sync::Arc;
use std::time::Duration;

use axum::extract::{FromRequestParts, Path, Query, State};
use axum::http::request::Parts as RequestParts;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, post};
use axum::{Json, Router};
use lattice_agent::tools::CallScope;
use lattice_auth::audit::record_in_chain;
use lattice_auth::{AuditRisk, AuthState, Identity};
use lattice_backends::runtime::ModelRuntime;
use lattice_control_core::semantic::SemanticMacro;
use lattice_harness_api::computer::KillSwitch;
use serde::Deserialize;
use serde_json::{json, Map, Value};

use super::observation::Observation;
use crate::worker_gateway::pointer::NativePointer;
use macros::Macros;
use question::{Ask, Point, Refused};
use state::Light;

pub const MOUNTED: &[(&str, &str)] = &[
    ("GET", "/api/screen/state"),
    ("POST", "/api/screen/stop"),
    ("POST", "/api/screen/resume"),
    ("GET", "/api/screen/macros"),
    ("POST", "/api/screen/macros"),
    ("DELETE", "/api/screen/macros/:macro_id"),
    ("POST", "/api/screen/macros/:macro_id/run"),
    ("POST", "/api/screen/recording"),
    ("DELETE", "/api/screen/recording"),
    ("POST", "/api/screen/recording/finish"),
    ("GET", "/api/screen/timeline"),
    ("POST", "/api/screen/ask"),
    ("POST", "/api/screen/point-out"),
];

/// How long one request for a newer state may be held.
const LONGEST_WAIT: Duration = Duration::from_secs(25);

#[derive(Clone)]
pub struct ScreenState {
    pub(super) auth: Arc<AuthState>,
    pub(super) pointer: Arc<NativePointer>,
    pub(super) observation: Arc<Observation>,
    pub(super) models: Arc<ModelRuntime>,
    light: Arc<Light>,
    macros: Arc<Macros>,
}

impl ScreenState {
    pub fn new(
        auth: Arc<AuthState>,
        pointer: Arc<NativePointer>,
        observation: Arc<Observation>,
        models: Arc<ModelRuntime>,
    ) -> Self {
        Self {
            light: Light::on(Arc::clone(&pointer), Arc::clone(&observation)),
            macros: Arc::new(Macros::in_folder(observation.data_dir())),
            auth,
            pointer,
            observation,
            models,
        }
    }

    /// Notes what somebody did in the audit chain, without any text of the screen.
    async fn note(
        &self,
        who: &Identity,
        action: &'static str,
        about: Value,
    ) -> Result<(), Failure> {
        let folder = self.observation.data_dir().to_path_buf();
        let mut fields = Map::new();
        fields.insert("user_email".into(), json!(who.email));
        fields.insert("action".into(), json!(action));
        fields.insert("about".into(), about);
        tokio::task::spawn_blocking(move || {
            record_in_chain(&folder, "screen_used", fields, AuditRisk::High)
        })
        .await
        .map_err(|error| Failure::broken(error.to_string()))?
        .map(|_| ())
        .map_err(|error| Failure::broken(format!("{error:?}")))
    }
}

pub fn router(state: ScreenState) -> Router {
    Router::new()
        .route("/api/screen/state", get(shown))
        .route("/api/screen/stop", post(stop))
        .route("/api/screen/resume", post(resume))
        .route("/api/screen/macros", get(list).post(save))
        .route("/api/screen/macros/{macro_id}", delete(forget))
        .route("/api/screen/macros/{macro_id}/run", post(run))
        .route("/api/screen/recording", post(record).delete(cancel))
        .route("/api/screen/recording/finish", post(finish))
        .route("/api/screen/timeline", get(timeline))
        .route("/api/screen/ask", post(ask))
        .route("/api/screen/point-out", post(point_out))
        .with_state(state)
}

/// A refusal with a code that the screen explains in the language of the person.
pub(super) struct Failure {
    status: StatusCode,
    code: &'static str,
    detail: String,
}

impl Failure {
    fn new(status: StatusCode, code: &'static str, detail: impl Into<String>) -> Self {
        Self {
            status,
            code,
            detail: detail.into(),
        }
    }

    fn broken(detail: impl Into<String>) -> Self {
        Self::new(StatusCode::INTERNAL_SERVER_ERROR, "failed", detail)
    }

    fn missing() -> Self {
        Self::new(StatusCode::NOT_FOUND, "missing", "it was not found")
    }

    fn invalid(detail: impl Into<String>) -> Self {
        Self::new(StatusCode::UNPROCESSABLE_ENTITY, "invalid", detail)
    }

    fn busy(detail: impl Into<String>) -> Self {
        Self::new(StatusCode::CONFLICT, "busy", detail)
    }
}

impl From<Refused> for Failure {
    fn from(refused: Refused) -> Self {
        match refused {
            Refused::Not(code) => {
                Self::new(StatusCode::CONFLICT, code, "the screen cannot be read now")
            }
            Refused::Broken(detail) => {
                Self::new(StatusCode::SERVICE_UNAVAILABLE, "unavailable", detail)
            }
        }
    }
}

impl IntoResponse for Failure {
    fn into_response(self) -> Response {
        let body = json!({"detail": self.detail, "code": self.code});
        (self.status, Json(body)).into_response()
    }
}

type Api = Result<Json<Value>, Failure>;

struct Admin(Identity);

impl FromRequestParts<ScreenState> for Admin {
    type Rejection = Response;

    async fn from_request_parts(
        parts: &mut RequestParts,
        state: &ScreenState,
    ) -> Result<Self, Response> {
        state.auth.require_admin(&parts.headers).map(Self)
    }
}

struct Anybody(Identity);

impl FromRequestParts<ScreenState> for Anybody {
    type Rejection = Response;

    async fn from_request_parts(
        parts: &mut RequestParts,
        state: &ScreenState,
    ) -> Result<Self, Response> {
        state.auth.require_user(&parts.headers).map(Self)
    }
}

#[derive(Deserialize)]
struct Known {
    /// The state that the caller already has.
    after: Option<u64>,
    #[serde(default)]
    wait_ms: u64,
}

async fn shown(
    State(state): State<ScreenState>,
    Anybody(who): Anybody,
    Query(known): Query<Known>,
) -> Api {
    let wait = Duration::from_millis(known.wait_ms).min(LONGEST_WAIT);
    let (seq, view) = state.light.newer_than(known.after, wait).await;
    let mut body = json!(view);
    body["seq"] = json!(seq);
    let recorder = state.pointer.recorder();
    if recorder.is_for(&who.email) {
        body["recording_of"] = json!(recorder.progress());
    }
    Ok(Json(body))
}

async fn stop(State(state): State<ScreenState>, Anybody(who): Anybody) -> Api {
    state.pointer.kill_switch().engage("stopped by a person");
    // WHY: stopping must work even when the audit log does not.
    if let Err(failure) = state.note(&who, "stopped the screen", Value::Null).await {
        tracing::error!("a stop could not be noted: {}", failure.detail);
    }
    Ok(Json(json!(state.light.now().1)))
}

async fn resume(State(state): State<ScreenState>, Admin(who): Admin) -> Api {
    state.note(&who, "let work go on", Value::Null).await?;
    state.pointer.kill_switch().reset();
    Ok(Json(json!(state.light.now().1)))
}

async fn list(State(state): State<ScreenState>, Admin(who): Admin) -> Api {
    let macros = state.macros.of(&who.email).map_err(Failure::broken)?;
    Ok(Json(json!({ "macros": macros })))
}

async fn save(
    State(state): State<ScreenState>,
    Admin(who): Admin,
    Json(steps): Json<SemanticMacro>,
) -> Api {
    steps
        .validate()
        .map_err(|error| Failure::invalid(error.to_string()))?;
    let kept = state.macros.keep(&who.email, steps)?;
    Ok(Json(json!(kept)))
}

async fn forget(
    State(state): State<ScreenState>,
    Admin(who): Admin,
    Path(id): Path<String>,
) -> Api {
    if state
        .macros
        .forget(&who.email, &id)
        .map_err(Failure::broken)?
    {
        Ok(Json(json!({"deleted": 1})))
    } else {
        Err(Failure::missing())
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Run {
    #[serde(default)]
    parameters: std::collections::BTreeMap<String, String>,
    /// How long the application of the first step may take to come to the front.
    #[serde(default)]
    wait_ms: u64,
}

async fn run(
    State(state): State<ScreenState>,
    Admin(who): Admin,
    Path(id): Path<String>,
    Json(run): Json<Run>,
) -> Api {
    let kept = state
        .macros
        .one(&who.email, &id)
        .map_err(Failure::broken)?
        .ok_or_else(Failure::missing)?;
    let steps = kept
        .steps
        .bind(&run.parameters)
        .map_err(|error| Failure::invalid(error.to_string()))?;
    let _turn = state
        .light
        .turn()
        .ok_or_else(|| Failure::busy("another macro runs at the moment"))?;
    state
        .note(
            &who,
            "ran a macro",
            json!({"macro": id, "steps": steps.len()}),
        )
        .await?;
    let app = steps.first().map(|step| step.target.app.clone());
    let wait = Duration::from_millis(run.wait_ms).min(LONGEST_WAIT);
    if let Some(app) = app {
        question::wait_for_app(&state, &app, wait).await?;
    }
    let scope = CallScope {
        user_email: Some(who.email.clone()),
        workspace_id: None,
    };
    let runner = state
        .pointer
        .macro_runner(&scope)
        .map_err(Failure::broken)?;
    let report = runner.run(&steps).await;
    state
        .macros
        .ran(&who.email, &id, report.finished)
        .map_err(Failure::broken)?;
    Ok(Json(json!(report)))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Named {
    name: String,
}

async fn record(
    State(state): State<ScreenState>,
    Admin(who): Admin,
    Json(named): Json<Named>,
) -> Api {
    let name = named.name.trim();
    if name.is_empty() || name.chars().count() > macros::MOST_NAME {
        return Err(Failure::invalid("the name is empty or too long"));
    }
    let recorder = state.pointer.recorder();
    recorder.start(&who.email, name).map_err(Failure::busy)?;
    state.light.look_again();
    Ok(Json(json!(recorder.progress())))
}

async fn cancel(State(state): State<ScreenState>, Admin(who): Admin) -> Api {
    if !state.pointer.recorder().cancel(&who.email) {
        return Err(Failure::missing());
    }
    state.light.look_again();
    Ok(Json(json!({"deleted": 1})))
}

async fn finish(State(state): State<ScreenState>, Admin(who): Admin) -> Api {
    let (steps, skipped) = state
        .pointer
        .recorder()
        .finish(&who.email)
        .ok_or_else(Failure::missing)?;
    state.light.look_again();
    let steps = steps.map_err(|error| Failure::invalid(error.to_string()))?;
    let kept = state.macros.keep(&who.email, steps)?;
    Ok(Json(json!({"kept": kept, "skipped": skipped})))
}

#[derive(Deserialize)]
struct Span {
    minutes: Option<u32>,
}

async fn timeline(State(state): State<ScreenState>, _: Admin, Query(span): Query<Span>) -> Api {
    let items = question::earlier(&state, span.minutes.unwrap_or(question::MOST_MINUTES)).await?;
    let on = state.observation.settings();
    Ok(Json(json!({
        "items": items,
        "noticing": on.screen || on.browser,
    })))
}

async fn ask(State(state): State<ScreenState>, _: Admin, Json(asked): Json<Ask>) -> Api {
    let answer = question::answer(&state, asked).await?;
    Ok(Json(json!(answer)))
}

async fn point_out(State(state): State<ScreenState>, _: Admin, Json(point): Json<Point>) -> Api {
    let shown = question::point_out(&state, point).await?;
    Ok(Json(json!({ "shown": shown })))
}

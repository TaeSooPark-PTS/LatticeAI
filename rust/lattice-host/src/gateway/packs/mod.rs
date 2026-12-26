//! Signed packs over HTTP: what is installed, what the owner agreed to, runs and their results.

mod effects;
pub mod models;
pub mod nearby;
pub mod screens;
mod services;
pub mod sign_ins;
pub mod streams;
mod uploads;

use std::path::{Path, PathBuf};
use std::sync::Arc;

use axum::body::Body;
use axum::extract::{DefaultBodyLimit, FromRequestParts, Path as Parameter, Query, State};
use axum::http::request::Parts;
use axum::http::{header, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, post};
use axum::{Json, Router};
use lattice_auth::AuthState;
use lattice_packs::packs::{own_target, InputFile, Order, Packs, Setup};
use lattice_packs::secret::InstallSecret;
use lattice_packs::services::{Caller, Services};
use lattice_packs::trust::Trust;
use lattice_plugin_api::types::{ErrorCode, Integrity, PackError, PackResult, TrustLabel};
use lattice_retrieval::search_api::RetrievalApiState;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

pub use effects::PackEffects;
pub use services::AppServices;
use sign_ins::{NewSignIn, SignIns};
use uploads::{UploadError, Uploads};

pub const MOUNTED: &[(&str, &str)] = &[
    ("GET", "/api/packs"),
    ("POST", "/api/packs/bundles"),
    ("POST", "/api/packs/install"),
    ("DELETE", "/api/packs/installed/:pack_id"),
    ("POST", "/api/packs/installed/:pack_id/enable"),
    ("POST", "/api/packs/installed/:pack_id/disable"),
    ("POST", "/api/packs/installed/:pack_id/rollback"),
    ("POST", "/api/packs/installed/:pack_id/hosts"),
    ("GET", "/api/packs/installed/:pack_id/sign-ins"),
    ("POST", "/api/packs/installed/:pack_id/sign-ins"),
    ("DELETE", "/api/packs/installed/:pack_id/sign-ins/:sign_in"),
    ("POST", "/api/packs/installed/:pack_id/runs"),
    ("GET", "/api/packs/keys"),
    ("POST", "/api/packs/keys"),
    ("DELETE", "/api/packs/keys/:public_key"),
    ("POST", "/api/packs/files"),
    ("GET", "/api/packs/runs"),
    ("GET", "/api/packs/runs/:run_id"),
    ("DELETE", "/api/packs/runs/:run_id"),
    ("GET", "/api/packs/runs/:run_id/files/:index"),
    ("GET", "/api/packs/questions"),
    ("POST", "/api/packs/questions/:question_id"),
    ("GET", "/api/packs/nearby"),
    ("POST", "/api/packs/nearby/on"),
    ("POST", "/api/packs/nearby/off"),
    ("GET", "/api/packs/nearby/authority"),
    ("POST", "/api/packs/nearby/links"),
    ("DELETE", "/api/packs/nearby/boxes/:box_id"),
    ("POST", "/api/packs/nearby/boxes/:box_id/items/:item"),
    ("DELETE", "/api/packs/nearby/boxes/:box_id/items/:item"),
];

const PLUGIN_HOST: &str = "lattice-pluginhostd";
const MOST_JSON: usize = 8 * 1024 * 1024;

/// Packs of this installation, for the routes.
#[derive(Clone)]
pub struct PacksState {
    auth: Arc<AuthState>,
    retrieval: Arc<RetrievalApiState>,
    open: Result<Arc<Open>, String>,
    sign_ins: Arc<SignIns>,
}

struct Open {
    packs: Arc<Packs>,
    uploads: Uploads,
    screens: screens::Screens,
    nearby: nearby::Nearby,
}

/// Bundles that are installed together with this program.
fn shipped() -> Option<PathBuf> {
    let own = std::env::current_exe().ok()?;
    let beside = own.parent()?;
    [
        Some(beside.join("packs")),
        beside.parent().map(|up| up.join("Resources/packs")),
    ]
    .into_iter()
    .flatten()
    .find(|folder| folder.is_dir())
}

fn setup(data_dir: &Path) -> Setup {
    Setup {
        root: data_dir.join("packs"),
        shipped: shipped(),
        plugin_host: lattice_base::helpers::find(PLUGIN_HOST),
        memory: crate::worker_gateway::settings::physical_memory_mb() * 1024 * 1024,
        target: own_target(),
    }
}

fn open(setup: Setup, services: Arc<dyn Services>) -> Result<Open, String> {
    let told = |error: &dyn std::fmt::Display| error.to_string();
    std::fs::create_dir_all(&setup.root).map_err(|error| told(&error))?;
    let secret =
        InstallSecret::load_or_create(&setup.root.join("secret")).map_err(|error| told(&error))?;
    let trust = Trust::open(&setup.root.join("trust.json")).map_err(|error| told(&error))?;
    let uploads = Uploads::open(&setup.root.join("uploads")).map_err(|error| told(&error))?;
    let nearby = nearby::Nearby::new(&setup.root.join("nearby"), nearby::own);
    let packs = Packs::open(setup, &secret, trust, services).map_err(|error| told(&error))?;
    Ok(Open {
        packs: Arc::new(packs),
        uploads,
        screens: screens::Screens::default(),
        nearby,
    })
}

impl PacksState {
    /// Packs of a data directory. Without them the application still starts, and the routes tell
    /// why they do not work.
    pub fn new(
        auth: Arc<AuthState>,
        retrieval: Arc<RetrievalApiState>,
        data_dir: &Path,
        services: Arc<dyn Services>,
    ) -> Self {
        Self::with_setup(auth, retrieval, setup(data_dir), services)
    }

    /// [`PacksState::new`] with other places.
    pub fn with_setup(
        auth: Arc<AuthState>,
        retrieval: Arc<RetrievalApiState>,
        setup: Setup,
        services: Arc<dyn Services>,
    ) -> Self {
        let sign_ins = Arc::new(SignIns::open(&setup.root));
        let open = open(setup, services).map(Arc::new);
        if let Err(error) = &open {
            tracing::error!("packs are not available: {error}");
        }
        Self {
            auth,
            retrieval,
            open,
            sign_ins,
        }
    }

    /// The same packs with the sign-ins that their services use.
    pub fn with_sign_ins(self, sign_ins: Arc<SignIns>) -> Self {
        Self { sign_ins, ..self }
    }

    /// Installs a bundle that lies on this machine. Its own signature has to be trusted too.
    pub(super) fn install_file(
        &self,
        bundle: &Path,
    ) -> PackResult<lattice_plugin_api::store::Receipt> {
        self.open()?.packs.install(bundle, false)
    }

    /// Runs an order of the application itself to its end. It blocks.
    pub(super) fn ask(&self, order: &Order) -> PackResult<Value> {
        self.open()?.packs.ask(order)
    }

    /// The same packs on a computer that is somewhere else on the network.
    pub fn with_own(mut self, own: fn() -> PackResult<nearby::Own>) -> Self {
        if let Some(open) = self.open.as_mut().ok().and_then(Arc::get_mut) {
            open.nearby.set_own(own);
        }
        self
    }

    fn open(&self) -> PackResult<&Arc<Open>> {
        self.open
            .as_ref()
            .map_err(|error| PackError::new(ErrorCode::Unavailable, error.clone()))
    }
}

pub fn router(state: PacksState) -> Router {
    let files = Router::new()
        .route("/api/packs/bundles", post(preview))
        .route("/api/packs/files", post(upload))
        .layer(DefaultBodyLimit::disable());
    Router::new()
        .route("/api/packs", get(list))
        .route("/api/packs/install", post(install))
        .route("/api/packs/installed/{pack_id}", delete(remove))
        .route("/api/packs/installed/{pack_id}/enable", post(enable))
        .route("/api/packs/installed/{pack_id}/disable", post(disable))
        .route("/api/packs/installed/{pack_id}/rollback", post(rollback))
        .route("/api/packs/installed/{pack_id}/hosts", post(hosts))
        .route(
            "/api/packs/installed/{pack_id}/sign-ins",
            get(list_sign_ins).post(put_sign_in),
        )
        .route(
            "/api/packs/installed/{pack_id}/sign-ins/{sign_in}",
            delete(remove_sign_in),
        )
        .route("/api/packs/installed/{pack_id}/runs", post(start))
        .route("/api/packs/keys", get(keys).post(trust_key))
        .route("/api/packs/keys/{public_key}", delete(revoke_key))
        .route("/api/packs/runs", get(runs))
        .route("/api/packs/runs/{run_id}", get(run).delete(cancel))
        .route("/api/packs/runs/{run_id}/files/{index}", get(download))
        .route("/api/packs/questions", get(questions))
        .route("/api/packs/questions/{question_id}", post(answer))
        .merge(nearby::routes::router())
        .layer(DefaultBodyLimit::max(MOST_JSON))
        .merge(files)
        .with_state(state)
}

struct Failure(PackError);

impl From<PackError> for Failure {
    fn from(error: PackError) -> Self {
        Self(error)
    }
}

impl IntoResponse for Failure {
    fn into_response(self) -> Response {
        let status = match self.0.code {
            ErrorCode::InvalidInput => StatusCode::BAD_REQUEST,
            ErrorCode::NotFound => StatusCode::NOT_FOUND,
            ErrorCode::Denied => StatusCode::FORBIDDEN,
            ErrorCode::Conflict => StatusCode::CONFLICT,
            ErrorCode::LimitExceeded => StatusCode::TOO_MANY_REQUESTS,
            ErrorCode::Unsupported => StatusCode::UNPROCESSABLE_ENTITY,
            ErrorCode::Unavailable => StatusCode::SERVICE_UNAVAILABLE,
            _ => StatusCode::INTERNAL_SERVER_ERROR,
        };
        let detail = json!({"code": self.0.code, "detail": self.0.message, "field": self.0.field});
        (status, Json(detail)).into_response()
    }
}

type Api<T> = Result<T, Failure>;

/// Who calls, and the workspace that a run belongs to.
struct Person(Caller);

impl FromRequestParts<PacksState> for Person {
    type Rejection = Response;

    async fn from_request_parts(parts: &mut Parts, state: &PacksState) -> Result<Self, Response> {
        let (identity, _, workspace) =
            state
                .retrieval
                .spatial_scope(&parts.headers, parts.uri.query(), None)?;
        Ok(Self(Caller {
            user: identity.email,
            workspace: workspace.unwrap_or_else(|| "personal".into()),
        }))
    }
}

/// Someone who may change what is installed.
struct Admin(Caller);

impl FromRequestParts<PacksState> for Admin {
    type Rejection = Response;

    async fn from_request_parts(parts: &mut Parts, state: &PacksState) -> Result<Self, Response> {
        state.auth.require_admin(&parts.headers)?;
        let Person(caller) = Person::from_request_parts(parts, state).await?;
        Ok(Self(caller))
    }
}

/// Runs work that waits for the disk or another process away from the request threads.
async fn blocking<T: Send + 'static>(
    state: &PacksState,
    work: impl FnOnce(&Open) -> PackResult<T> + Send + 'static,
) -> Api<T> {
    let open = Arc::clone(state.open()?);
    tokio::task::spawn_blocking(move || work(&open))
        .await
        .map_err(|error| PackError::internal(error.to_string()))?
        .map_err(Failure)
}

/// The answer when there is nothing more to tell.
fn done() -> Json<Value> {
    Json(json!({"ok": true}))
}

async fn list(State(state): State<PacksState>, _: Person) -> Api<Json<Value>> {
    let mut packs = blocking(&state, |open| open.packs.list()).await?;
    if packs.iter().any(|pack| pack.ui.is_some()) {
        let open = state.open()?;
        let origin = open.screens.origin(&open.packs).await;
        for pack in &mut packs {
            pack.ui = pack.ui.take().zip(origin).map(|(mut screen, origin)| {
                screen.url.insert_str(0, origin);
                screen
            });
        }
    }
    Ok(Json(json!({"packs": packs})))
}

#[derive(Deserialize)]
struct Named {
    #[serde(default)]
    name: String,
    #[serde(default)]
    media_type: String,
}

async fn keep(state: &PacksState, caller: Caller, named: Named, body: Body) -> Api<(String, u64)> {
    let name = Path::new(&named.name)
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| "file".into());
    let media_type = Some(named.media_type)
        .filter(|kind| !kind.is_empty())
        .unwrap_or_else(|| "application/octet-stream".into());
    let uploads = &state.open()?.uploads;
    let kept = uploads.take(caller, name, media_type, body).await;
    kept.map_err(|error| {
        Failure(match error {
            UploadError::TooLarge => PackError::invalid("a file may have up to 2 GiB"),
            UploadError::Io(error) => PackError::new(ErrorCode::Unavailable, error.to_string()),
        })
    })
}

async fn upload(
    State(state): State<PacksState>,
    Person(caller): Person,
    Query(named): Query<Named>,
    body: Body,
) -> Api<Json<Value>> {
    let (id, size) = keep(&state, caller, named, body).await?;
    Ok(Json(json!({"file": id, "size": size})))
}

async fn preview(
    State(state): State<PacksState>,
    Admin(caller): Admin,
    Query(named): Query<Named>,
    body: Body,
) -> Api<Json<Value>> {
    let (id, _) = keep(&state, caller.clone(), named, body).await?;
    let bundle = id.clone();
    let pack = blocking(&state, move |open| {
        let file = found(open, &caller, &bundle)?;
        open.packs.preview(&file.path)
    })
    .await?;
    Ok(Json(json!({"bundle": id, "pack": pack})))
}

fn found(open: &Open, caller: &Caller, id: &str) -> PackResult<uploads::Upload> {
    open.uploads
        .find(caller, id)
        .ok_or_else(|| PackError::new(ErrorCode::NotFound, "no such file"))
}

/// A pack that came with the program, or a bundle that was sent before.
#[derive(Deserialize)]
#[serde(untagged, deny_unknown_fields)]
enum Install {
    Shipped {
        pack: String,
    },
    Bundle {
        bundle: String,
        #[serde(default)]
        older: bool,
    },
}

async fn install(
    State(state): State<PacksState>,
    Admin(caller): Admin,
    Json(which): Json<Install>,
) -> Api<Json<Value>> {
    let receipt = blocking(&state, move |open| match which {
        Install::Shipped { pack } => open.packs.install_shipped(&pack),
        Install::Bundle { bundle, older } => {
            let file = found(open, &caller, &bundle)?;
            open.packs.install(&file.path, older)
        }
    })
    .await?;
    Ok(Json(json!({
        "pack": receipt.id,
        "version": receipt.version,
        "replaced": receipt.replaced,
    })))
}

#[derive(Deserialize)]
struct Removal {
    #[serde(default)]
    records: bool,
}

async fn remove(
    State(state): State<PacksState>,
    _: Admin,
    Parameter(id): Parameter<String>,
    Query(removal): Query<Removal>,
) -> Api<StatusCode> {
    let sign_ins = Arc::clone(&state.sign_ins);
    blocking(&state, move |open| {
        open.nearby.stop_pack(&id);
        open.packs.remove(&id, removal.records)?;
        if removal.records {
            open.nearby.forget(&id)?;
        }
        if removal.records {
            sign_ins.forget(&id)?;
        }
        Ok(())
    })
    .await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
struct Agreement {
    rights: String,
}

async fn enable(
    State(state): State<PacksState>,
    _: Admin,
    Parameter(id): Parameter<String>,
    Json(agreement): Json<Agreement>,
) -> Api<Json<Value>> {
    blocking(&state, move |open| {
        open.packs.enable(&id, &agreement.rights)
    })
    .await?;
    Ok(done())
}

async fn disable(
    State(state): State<PacksState>,
    _: Admin,
    Parameter(id): Parameter<String>,
) -> Api<Json<Value>> {
    blocking(&state, move |open| {
        open.nearby.stop_pack(&id);
        open.packs.disable(&id)
    })
    .await?;
    Ok(done())
}

async fn rollback(
    State(state): State<PacksState>,
    _: Admin,
    Parameter(id): Parameter<String>,
) -> Api<Json<Value>> {
    blocking(&state, move |open| open.packs.rollback(&id)).await?;
    Ok(done())
}

async fn list_sign_ins(
    State(state): State<PacksState>,
    Person(caller): Person,
    Parameter(id): Parameter<String>,
) -> Api<Json<Value>> {
    let sign_ins = Arc::clone(&state.sign_ins);
    let place = sign_ins.place();
    let mine = blocking(&state, move |_| sign_ins.list(&caller, &id)).await?;
    Ok(Json(json!({"sign_ins": mine, "kept_in": place})))
}

async fn put_sign_in(
    State(state): State<PacksState>,
    Person(caller): Person,
    Parameter(id): Parameter<String>,
    Json(new): Json<NewSignIn>,
) -> Api<Json<Value>> {
    let sign_ins = Arc::clone(&state.sign_ins);
    blocking(&state, move |open| {
        if !open.packs.is_installed(&id) {
            return Err(PackError::new(ErrorCode::NotFound, "no such pack"));
        }
        sign_ins.put(&caller, &id, new)
    })
    .await?;
    Ok(done())
}

async fn remove_sign_in(
    State(state): State<PacksState>,
    Person(caller): Person,
    Parameter((id, name)): Parameter<(String, String)>,
) -> Api<StatusCode> {
    let sign_ins = Arc::clone(&state.sign_ins);
    blocking(&state, move |_| sign_ins.remove(&caller, &id, &name)).await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
struct Hosts {
    hosts: Vec<String>,
}

async fn hosts(
    State(state): State<PacksState>,
    _: Admin,
    Parameter(id): Parameter<String>,
    Json(named): Json<Hosts>,
) -> Api<Json<Value>> {
    blocking(&state, move |open| open.packs.set_hosts(&id, &named.hosts)).await?;
    Ok(done())
}

async fn keys(State(state): State<PacksState>, _: Admin) -> Api<Json<Value>> {
    Ok(Json(json!({"keys": state.open()?.packs.trusted_keys()})))
}

#[derive(Deserialize)]
struct NewKey {
    public_key: String,
    publisher: String,
}

async fn trust_key(
    State(state): State<PacksState>,
    _: Admin,
    Json(key): Json<NewKey>,
) -> Api<Json<Value>> {
    blocking(&state, move |open| {
        open.packs.trust_key(&key.public_key, &key.publisher)
    })
    .await?;
    Ok(done())
}

async fn revoke_key(
    State(state): State<PacksState>,
    _: Admin,
    Parameter(key): Parameter<String>,
) -> Api<Json<Value>> {
    let stopped = blocking(&state, move |open| open.packs.revoke_key(&key)).await?;
    Ok(Json(json!({"stopped": stopped})))
}

/// A file that was sent before, or a result of an earlier run of the same person.
#[derive(Deserialize)]
#[serde(untagged, deny_unknown_fields)]
enum WantedFile {
    Sent {
        slot: String,
        file: String,
    },
    Made {
        slot: String,
        run: String,
        index: usize,
    },
}

fn wanted_file(open: &Open, caller: &Caller, wanted: WantedFile) -> PackResult<InputFile> {
    let external = |label: TrustLabel| TrustLabel {
        integrity: Integrity::ExternalContent,
        ..label
    };
    match wanted {
        WantedFile::Sent { slot, file } => {
            let upload = found(open, caller, &file)?;
            Ok(InputFile {
                slot,
                name: upload.name,
                media_type: upload.media_type,
                path: upload.path,
                label: external(TrustLabel::user_direct()),
            })
        }
        WantedFile::Made { slot, run, index } => {
            let made = open.packs.runs.find(caller, &run);
            let (file, label) = made
                .and_then(|run| run.file(index).zip(run.label()))
                .ok_or_else(|| PackError::new(ErrorCode::NotFound, "no such result"))?;
            Ok(InputFile {
                slot,
                name: file.name,
                media_type: file.media_type,
                path: file.path,
                label: external(label),
            })
        }
    }
}

#[derive(Deserialize)]
struct Start {
    action: String,
    #[serde(default)]
    input: Value,
    #[serde(default)]
    files: Vec<WantedFile>,
    #[serde(default)]
    locale: String,
    #[serde(default)]
    utc_offset_minutes: i32,
}

#[derive(Serialize)]
struct Started {
    run: String,
}

async fn start(
    State(state): State<PacksState>,
    Person(caller): Person,
    Parameter(pack): Parameter<String>,
    Json(wanted): Json<Start>,
) -> Api<(StatusCode, Json<Started>)> {
    let run = blocking(&state, move |open| {
        let files = wanted
            .files
            .into_iter()
            .map(|file| wanted_file(open, &caller, file))
            .collect::<PackResult<_>>()?;
        let order = Order {
            pack,
            action: wanted.action,
            input: if wanted.input.is_null() {
                json!({})
            } else {
                wanted.input
            },
            files,
            locale: if wanted.locale.is_empty() {
                "en".into()
            } else {
                wanted.locale
            },
            utc_offset_minutes: wanted.utc_offset_minutes,
            label: TrustLabel::user_direct(),
        };
        open.packs.start(&caller, order)
    })
    .await?;
    Ok((
        StatusCode::ACCEPTED,
        Json(Started {
            run: run.id.clone(),
        }),
    ))
}

async fn runs(State(state): State<PacksState>, Person(caller): Person) -> Api<Json<Value>> {
    let runs = state.open()?.packs.runs.list(&caller);
    let runs: Vec<_> = runs
        .iter()
        .map(|run| {
            json!({
                "id": run.id,
                "pack": run.pack,
                "action": run.action,
                "started_at_ms": run.started_at_ms,
                "running": run.is_running(),
                "files": run.files(),
            })
        })
        .collect();
    Ok(Json(json!({"runs": runs})))
}

fn own_run(
    state: &PacksState,
    caller: &Caller,
    id: &str,
) -> PackResult<Arc<lattice_packs::runs::Run>> {
    state
        .open()?
        .packs
        .runs
        .find(caller, id)
        .ok_or_else(|| PackError::new(ErrorCode::NotFound, "no such run"))
}

async fn run(
    State(state): State<PacksState>,
    Person(caller): Person,
    Parameter(id): Parameter<String>,
) -> Api<Json<Value>> {
    let view = own_run(&state, &caller, &id)?.view();
    let questions: Vec<_> = state.open()?.packs.approvals.open(&caller);
    let questions: Vec<_> = questions.iter().filter(|open| open.run == id).collect();
    Ok(Json(json!({"run": view, "questions": questions})))
}

async fn cancel(
    State(state): State<PacksState>,
    Person(caller): Person,
    Parameter(id): Parameter<String>,
) -> Api<StatusCode> {
    own_run(&state, &caller, &id)?.cancel();
    Ok(StatusCode::NO_CONTENT)
}

async fn download(
    State(state): State<PacksState>,
    Person(caller): Person,
    Parameter((id, index)): Parameter<(String, usize)>,
) -> Api<Response> {
    let run = own_run(&state, &caller, &id)?;
    let file = run
        .file(index)
        .ok_or_else(|| PackError::new(ErrorCode::NotFound, "no such file"))?;
    let content = tokio::fs::File::open(&file.path)
        .await
        .map_err(|error| PackError::new(ErrorCode::Unavailable, error.to_string()))?;
    let plain: String = file
        .name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || "._-".contains(c) {
                c
            } else {
                '_'
            }
        })
        .collect();
    let encoded: String = file
        .name
        .bytes()
        .map(|byte| match byte {
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'.' | b'-' | b'_' => {
                char::from(byte).to_string()
            }
            _ => format!("%{byte:02X}"),
        })
        .collect();
    let disposition = format!("attachment; filename=\"{plain}\"; filename*=UTF-8''{encoded}");
    let text = |value: &str| {
        HeaderValue::from_str(value)
            .unwrap_or_else(|_| HeaderValue::from_static("application/octet-stream"))
    };
    let parts = futures_util::stream::try_unfold(content, |mut content| async move {
        use tokio::io::AsyncReadExt;
        let mut part = vec![0; 64 * 1024];
        let read = content.read(&mut part).await?;
        part.truncate(read);
        Ok::<_, std::io::Error>((read > 0).then_some((part, content)))
    });
    let headers = [
        (header::CONTENT_TYPE, text(&file.media_type)),
        (header::CONTENT_DISPOSITION, text(&disposition)),
        (header::CONTENT_LENGTH, HeaderValue::from(file.size)),
        (
            header::X_CONTENT_TYPE_OPTIONS,
            HeaderValue::from_static("nosniff"),
        ),
        (header::CACHE_CONTROL, HeaderValue::from_static("no-store")),
    ];
    Ok((headers, Body::from_stream(parts)).into_response())
}

async fn questions(State(state): State<PacksState>, Person(caller): Person) -> Api<Json<Value>> {
    let open = state.open()?.packs.approvals.open(&caller);
    Ok(Json(json!({"questions": open})))
}

#[derive(Deserialize)]
struct Answer {
    approve: bool,
}

async fn answer(
    State(state): State<PacksState>,
    Person(caller): Person,
    Parameter(id): Parameter<String>,
    Json(answer): Json<Answer>,
) -> Api<Json<Value>> {
    let known = state
        .open()?
        .packs
        .approvals
        .answer(&caller, &id, answer.approve);
    if known {
        Ok(done())
    } else {
        Err(PackError::new(ErrorCode::NotFound, "nobody waits for this answer").into())
    }
}

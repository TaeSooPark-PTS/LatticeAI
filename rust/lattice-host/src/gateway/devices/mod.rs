//! Paired devices over HTTP: turning them on, pairing, what is shared, conflicts and packs.
//!
//! Every route is for an administrator. Nothing listens before one turned devices on.

mod answers;
mod knowledge;
mod meeting;
mod moves;
mod service;
pub mod settings;
mod view;
mod work;

use std::collections::BTreeMap;
use std::sync::Arc;

use axum::body::Bytes;
use axum::extract::{DefaultBodyLimit, FromRequestParts, Path, Query, State};
use axum::http::request::Parts as RequestParts;
use axum::http::{header, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, post, put};
use axum::{Json, Router};
use lattice_auth::audit::record_in_chain;
use lattice_auth::{AuditRisk, AuthState};
use lattice_base::resource::tasks;
use lattice_base::resource::WorkClass;
use lattice_retrieval::search_api::RetrievalApiState;
use lattice_sync::ledger::{Ledger, Space};
use lattice_sync::pack::Delta;
use lattice_sync::{exchange, hex_id, pack, parse_id, Error, Id};
use serde::Deserialize;
use serde_json::{json, Map, Value};

use knowledge::{describe_conflict, local_now, stamp, Policy};
pub use service::{Devices, Parts, Reach};
use settings::{RelayRoom, Settings};
pub use work::with_devices;

pub const MOUNTED: &[(&str, &str)] = &[
    ("GET", "/api/devices"),
    ("PUT", "/api/devices/settings"),
    ("POST", "/api/devices/sync"),
    ("POST", "/api/devices/pairing"),
    ("DELETE", "/api/devices/pairing"),
    ("POST", "/api/devices/pairing/join"),
    ("POST", "/api/devices/pairing/confirm"),
    ("DELETE", "/api/devices/peers/:device_id"),
    ("PUT", "/api/devices/peers/:device_id/relay"),
    ("DELETE", "/api/devices/peers/:device_id/relay"),
    ("POST", "/api/devices/shares"),
    ("PUT", "/api/devices/shares/:share_id"),
    ("DELETE", "/api/devices/shares/:share_id"),
    ("POST", "/api/devices/shares/:share_id/accept"),
    ("POST", "/api/devices/shares/:share_id/decline"),
    ("GET", "/api/devices/shares/:share_id/conflicts"),
    (
        "POST",
        "/api/devices/shares/:share_id/conflicts/:document_id",
    ),
    ("GET", "/api/devices/shares/:share_id/files"),
    ("POST", "/api/devices/shares/:share_id/files"),
    ("GET", "/api/devices/shares/:share_id/pack"),
    ("POST", "/api/devices/shares/:share_id/runs"),
    ("POST", "/api/devices/pack"),
];

const MOST_PACK: usize = 256 * 1024 * 1024;
const LAST_PACK: &str = "pack-out";
const EVENT: &str = "device_sync_changed";

#[derive(Clone)]
pub struct DevicesState {
    auth: Arc<AuthState>,
    retrieval: Arc<RetrievalApiState>,
    devices: Arc<Devices>,
}

impl DevicesState {
    pub fn new(
        auth: Arc<AuthState>,
        retrieval: Arc<RetrievalApiState>,
        devices: Arc<Devices>,
    ) -> Self {
        devices.bind_retrieval(Arc::clone(&retrieval));
        Self {
            auth,
            retrieval,
            devices,
        }
    }
}

pub fn router(state: DevicesState) -> Router {
    let share = "/api/devices/shares/{share_id}";
    let of = |rest: &str| format!("{share}/{rest}");
    Router::new()
        .route("/api/devices", get(overview))
        .route("/api/devices/settings", put(change_settings))
        .route("/api/devices/sync", post(sync_now))
        .route("/api/devices/pairing", post(invite).delete(cancel))
        .route("/api/devices/pairing/join", post(join))
        .route("/api/devices/pairing/confirm", post(confirm))
        .route("/api/devices/peers/{device_id}", delete(revoke))
        .route(
            "/api/devices/peers/{device_id}/relay",
            put(set_relay).delete(drop_relay),
        )
        .route("/api/devices/shares", post(share_workspace))
        .route(share, put(choose).delete(unshare))
        .route(&of("accept"), post(accept))
        .route(&of("decline"), post(decline))
        .route(&of("conflicts"), get(conflicts))
        .route(&of("conflicts/{document_id}"), post(resolve))
        .route(&of("files"), get(files).post(fetch))
        .route(&of("pack"), get(export))
        .route(&of("runs"), post(send_run))
        .route(
            "/api/devices/pack",
            post(import).layer(DefaultBodyLimit::max(MOST_PACK)),
        )
        .with_state(state)
}

struct Failure {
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

    fn off() -> Self {
        Self::new(
            StatusCode::CONFLICT,
            "off",
            "paired devices are turned off or cannot be reached",
        )
    }

    fn storage(detail: impl Into<String>) -> Self {
        Self::new(StatusCode::INTERNAL_SERVER_ERROR, "storage", detail)
    }
}

impl From<Error> for Failure {
    fn from(error: Error) -> Self {
        let (status, code) = match error {
            Error::Denied => (StatusCode::FORBIDDEN, "denied"),
            Error::Invalid => (StatusCode::BAD_REQUEST, "invalid"),
            Error::Conflict => (StatusCode::CONFLICT, "conflict"),
            Error::Replay => (StatusCode::CONFLICT, "used"),
            Error::Unreachable => (StatusCode::BAD_GATEWAY, "unreachable"),
            Error::Storage => (StatusCode::INTERNAL_SERVER_ERROR, "storage"),
        };
        Self::new(status, code, service::told(error))
    }
}

impl IntoResponse for Failure {
    fn into_response(self) -> Response {
        let body = json!({"code": self.code, "detail": self.detail});
        (self.status, Json(body)).into_response()
    }
}

type Api<T> = Result<T, Failure>;

/// An administrator, and the workspace the administrator works in.
struct Admin {
    user: String,
    workspace: String,
}

impl FromRequestParts<DevicesState> for Admin {
    type Rejection = Response;

    async fn from_request_parts(
        parts: &mut RequestParts,
        state: &DevicesState,
    ) -> Result<Self, Response> {
        state.auth.require_admin(&parts.headers)?;
        let scope = state
            .retrieval
            .spatial_scope(&parts.headers, parts.uri.query(), None)?;
        let (identity, _, workspace) = scope;
        Ok(Self {
            user: identity.email,
            workspace: workspace.unwrap_or_else(|| "personal".into()),
        })
    }
}

/// Runs work with the ledger away from the request threads.
async fn blocking<T: Send + 'static>(
    state: &DevicesState,
    work: impl FnOnce(&Arc<Devices>, &Ledger) -> Api<T> + Send + 'static,
) -> Api<T> {
    let devices = Arc::clone(&state.devices);
    tokio::task::spawn_blocking(move || {
        let ledger = devices
            .existing_ledger()
            .map_err(Failure::storage)?
            .ok_or_else(Failure::off)?;
        work(&devices, &ledger)
    })
    .await
    .map_err(|error| Failure::storage(error.to_string()))?
}

/// Notes a decision in the audit chain. A decision that opens something waits for this.
fn note(devices: &Devices, admin: &Admin, action: &str, about: Value) -> Api<()> {
    let mut fields = Map::new();
    fields.insert("user_email".into(), json!(admin.user));
    fields.insert("action".into(), json!(action));
    fields.insert("about".into(), about);
    record_in_chain(&devices.parts.data_dir, EVENT, fields, AuditRisk::High)
        .map(|_| ())
        .map_err(|error| Failure::storage(format!("{error:?}")))
}

/// [`note`] for a decision that closes something, which never waits.
fn note_after(devices: &Devices, admin: &Admin, action: &str, about: Value) {
    if note(devices, admin, action, about).is_err() {
        tracing::error!("the audit log did not take: {action}");
    }
}

fn done() -> Json<Value> {
    Json(json!({"ok": true}))
}

/// A share of the workspace that the administrator works in.
fn own_space(ledger: &Ledger, admin: &Admin, id: Id) -> Api<Space> {
    let space = ledger.space(id)?;
    if space.workspace == admin.workspace {
        Ok(space)
    } else {
        Err(Error::Denied.into())
    }
}

async fn overview(State(state): State<DevicesState>, admin: Admin) -> Api<Json<Value>> {
    let devices = Arc::clone(&state.devices);
    let shown = tokio::task::spawn_blocking(move || view::overview(&devices, &admin.workspace));
    shown
        .await
        .map_err(|error| Failure::storage(error.to_string()))?
        .map(Json)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Change {
    enabled: Option<bool>,
    name: Option<String>,
    address: Option<std::net::Ipv4Addr>,
    port: Option<u16>,
    work_for_others: Option<bool>,
    ask_others: Option<bool>,
    files_mb: Option<u64>,
}

impl Change {
    fn onto(self, mut settings: Settings) -> Settings {
        fn put<T>(slot: &mut T, value: Option<T>) {
            if let Some(value) = value {
                *slot = value;
            }
        }
        put(&mut settings.enabled, self.enabled);
        put(&mut settings.name, self.name);
        put(&mut settings.address, self.address);
        put(&mut settings.port, self.port);
        put(&mut settings.work_for_others, self.work_for_others);
        put(&mut settings.ask_others, self.ask_others);
        put(&mut settings.files_mb, self.files_mb);
        settings
    }
}

/// Changes the settings after the audit log took it, and tells what they are now.
async fn settle_settings(
    state: &DevicesState,
    admin: Admin,
    action: &'static str,
    change: impl FnOnce(Settings) -> Result<Settings, &'static str> + Send + 'static,
) -> Api<Json<Value>> {
    let devices = Arc::clone(&state.devices);
    tokio::task::spawn_blocking(move || {
        devices
            .change_settings(change, |old, new| {
                let about = view::settings(new);
                if old.enabled && !new.enabled {
                    note_after(&devices, &admin, "turned off", about);
                    return Ok(());
                }
                note(&devices, &admin, action, about).map_err(|failure| failure.detail)
            })
            .map_err(|refused| match refused {
                service::Refused::Invalid(reason) => {
                    Failure::new(StatusCode::BAD_REQUEST, "invalid", reason)
                }
                service::Refused::Storage(reason) => Failure::storage(reason),
            })
            .map(|settings| Json(view::settings(&settings)))
    })
    .await
    .map_err(|error| Failure::storage(error.to_string()))?
}

async fn change_settings(
    State(state): State<DevicesState>,
    admin: Admin,
    Json(change): Json<Change>,
) -> Api<Json<Value>> {
    settle_settings(&state, admin, "changed settings", |settings| {
        change.onto(settings).checked()
    })
    .await
}

async fn sync_now(State(state): State<DevicesState>, _: Admin) -> Api<Json<Value>> {
    if !matches!(state.devices.reach(), Reach::On(_)) {
        return Err(Failure::off());
    }
    state.devices.sync_now();
    Ok(done())
}

async fn invite(State(state): State<DevicesState>, _: Admin) -> Api<Json<Value>> {
    let addresses = state.devices.own_addresses();
    if addresses.is_empty() {
        return Err(Failure::off());
    }
    blocking(&state, move |devices, ledger| {
        devices.meeting.invite(ledger.device(), &addresses)?;
        Ok(Json(devices.meeting.describe()))
    })
    .await
}

async fn cancel(State(state): State<DevicesState>, _: Admin) -> Json<Value> {
    state.devices.meeting.cancel();
    done()
}

#[derive(Deserialize)]
struct Code {
    code: String,
}

async fn join(
    State(state): State<DevicesState>,
    _: Admin,
    Json(code): Json<Code>,
) -> Api<Json<Value>> {
    let door = state.devices.door().ok_or_else(Failure::off)?;
    let own = blocking(&state, |_, ledger| Ok(ledger.device())).await?;
    let name = state.devices.settings().name;
    let meeting = &state.devices.meeting;
    meeting.join(&door, own, &name, code.code.trim()).await?;
    Ok(Json(meeting.describe()))
}

#[derive(Deserialize)]
struct Digits {
    digits: String,
}

async fn confirm(
    State(state): State<DevicesState>,
    admin: Admin,
    Json(digits): Json<Digits>,
) -> Api<Json<Value>> {
    let (ours, ledger) = blocking(&state, move |devices, _| {
        let about = devices.meeting.describe()["name"].clone();
        note(devices, &admin, "agreed to pair", about)?;
        let ledger = devices.ledger().map_err(Failure::storage)?;
        Ok((devices.meeting.agree(&digits.digits)?, ledger))
    })
    .await?;
    if ours {
        let devices = Arc::clone(&state.devices);
        tasks::spawn("device-pairing", WorkClass::Interactive, async move {
            let paired = devices.meeting.finish(&ledger).await;
            if let Err(error) = paired.and_then(|()| devices.trust_changed(&ledger)) {
                tracing::warn!("the pairing did not end well: {error}");
            }
        });
    }
    Ok(Json(state.devices.meeting.describe()))
}

async fn revoke(
    State(state): State<DevicesState>,
    admin: Admin,
    Path(device): Path<String>,
) -> Api<Json<Value>> {
    let id = parse_id(&device)?;
    let who = blocking(&state, move |devices, ledger| {
        ledger.revoke(id)?;
        devices.trust_changed(ledger)?;
        devices.take_back(ledger, id)?;
        note_after(devices, &admin, "revoked a device", json!(hex_id(id)));
        Ok(admin)
    })
    .await?;
    forget_relay(&state, who, device).await
}

async fn forget_relay(state: &DevicesState, admin: Admin, device: String) -> Api<Json<Value>> {
    if !state.devices.settings().relays.contains_key(&device) {
        return Ok(done());
    }
    let _ = settle_settings(state, admin, "removed a relay", move |mut settings| {
        settings.relays.remove(&device);
        Ok(settings)
    })
    .await?;
    Ok(done())
}

/// The address of a relay, for a new room, or the invitation of the other device.
#[derive(Deserialize)]
#[serde(untagged, deny_unknown_fields)]
enum RelayChoice {
    New { url: String },
    Invited { invite: String },
}

async fn set_relay(
    State(state): State<DevicesState>,
    admin: Admin,
    Path(device): Path<String>,
    Json(choice): Json<RelayChoice>,
) -> Api<Json<Value>> {
    let id = parse_id(&device)?;
    state.devices.peers().authorize(id)?;
    let (room, answer) = match choice {
        RelayChoice::New { url } => {
            let url = url.trim().to_owned();
            let port = answers::relay_url(&url)?.port_or_known_default();
            let own = blocking(&state, |_, ledger| Ok(ledger.device())).await?;
            let new = RelayRoom::fresh(&url, port.unwrap_or(443), own, id)?;
            let answer = json!({"invite": new.invite, "config": new.config});
            (new.own, answer)
        }
        RelayChoice::Invited { invite } => {
            let room = RelayRoom::from_invite(&invite).ok_or(Error::Invalid)?;
            (room, json!({"invite": null, "config": null}))
        }
    };
    room.parsed()?;
    let _ = settle_settings(&state, admin, "set a relay", move |mut settings| {
        settings.relays.insert(hex_id(id), room);
        Ok(settings)
    })
    .await?;
    Ok(Json(answer))
}

async fn drop_relay(
    State(state): State<DevicesState>,
    admin: Admin,
    Path(device): Path<String>,
) -> Api<Json<Value>> {
    forget_relay(&state, admin, device).await
}

#[derive(Deserialize)]
struct NewShare {
    device: String,
    #[serde(default)]
    name: String,
    #[serde(default)]
    policy: Policy,
}

fn policy_value(policy: &Policy) -> Api<Value> {
    if policy.days == Some(0) {
        return Err(Error::Invalid.into());
    }
    serde_json::to_value(policy).map_err(|_| Error::Invalid.into())
}

async fn share_workspace(
    State(state): State<DevicesState>,
    admin: Admin,
    Json(share): Json<NewShare>,
) -> Api<Json<Value>> {
    let device = parse_id(&share.device)?;
    let policy = policy_value(&share.policy)?;
    blocking(&state, move |devices, ledger| {
        ledger.peers()?.authorize(device)?;
        let about = json!({"workspace": admin.workspace, "device": share.device, "policy": policy});
        note(devices, &admin, "shared a workspace", about)?;
        let mut spaces = ledger.spaces()?.into_iter();
        let space = match spaces.find(|space| space.workspace == admin.workspace) {
            Some(space) => space,
            None => {
                let name = share.name.trim().chars().take(80).collect::<String>();
                let name = if name.is_empty() {
                    admin.workspace.clone()
                } else {
                    name
                };
                ledger.create_space(&admin.workspace, &admin.user, &name)?
            }
        };
        ledger.set_policy(space.id, &policy)?;
        ledger.share(space.id, device)?;
        devices.sync_now();
        Ok(Json(json!({"id": hex_id(space.id)})))
    })
    .await
}

async fn choose(
    State(state): State<DevicesState>,
    admin: Admin,
    Path(id): Path<String>,
    Json(policy): Json<Policy>,
) -> Api<Json<Value>> {
    let id = parse_id(&id)?;
    let policy = policy_value(&policy)?;
    blocking(&state, move |devices, ledger| {
        own_space(ledger, &admin, id)?;
        let about = json!({"share": hex_id(id), "policy": policy});
        note(devices, &admin, "changed what is shared", about)?;
        ledger.set_policy(id, &policy)?;
        devices.sync_now();
        Ok(done())
    })
    .await
}

#[derive(Deserialize)]
struct With {
    device: Option<String>,
}

async fn unshare(
    State(state): State<DevicesState>,
    admin: Admin,
    Path(id): Path<String>,
    Query(with): Query<With>,
) -> Api<Json<Value>> {
    let id = parse_id(&id)?;
    let device = with.device.as_deref().map(parse_id).transpose()?;
    blocking(&state, move |devices, ledger| {
        own_space(ledger, &admin, id)?;
        match device {
            Some(device) => ledger.unshare(id, device)?,
            None => ledger.leave(id)?,
        }
        let about = json!({"share": hex_id(id), "device": device.map(hex_id)});
        note_after(devices, &admin, "stopped sharing", about);
        Ok(done())
    })
    .await
}

async fn accept(
    State(state): State<DevicesState>,
    admin: Admin,
    Path(id): Path<String>,
) -> Api<Json<Value>> {
    let id = parse_id(&id)?;
    blocking(&state, move |devices, ledger| {
        let about = json!({"share": hex_id(id), "workspace": admin.workspace});
        note(devices, &admin, "accepted a workspace", about)?;
        ledger.accept(id, &admin.workspace, &admin.user)?;
        devices.sync_now();
        Ok(done())
    })
    .await
}

async fn decline(
    State(state): State<DevicesState>,
    _: Admin,
    Path(id): Path<String>,
) -> Api<Json<Value>> {
    let id = parse_id(&id)?;
    blocking(&state, move |_, ledger| {
        exchange::decline(ledger, id)?;
        Ok(done())
    })
    .await
}

async fn conflicts(
    State(state): State<DevicesState>,
    admin: Admin,
    Path(id): Path<String>,
) -> Api<Json<Value>> {
    let id = parse_id(&id)?;
    blocking(&state, move |_, ledger| {
        own_space(ledger, &admin, id)?;
        let conflicts = ledger.conflicts(id)?;
        let shown: Vec<Value> = conflicts.iter().map(describe_conflict).collect();
        Ok(Json(json!({ "conflicts": shown })))
    })
    .await
}

#[derive(Deserialize)]
struct Kept {
    branch: String,
}

async fn resolve(
    State(state): State<DevicesState>,
    admin: Admin,
    Path((id, document)): Path<(String, String)>,
    Json(kept): Json<Kept>,
) -> Api<Json<Value>> {
    let (id, document) = (parse_id(&id)?, parse_id(&document)?);
    let branch = parse_id(&kept.branch)?;
    blocking(&state, move |_, ledger| {
        own_space(ledger, &admin, id)?;
        ledger.resolve(id, document, branch, &stamp(local_now()))?;
        Ok(())
    })
    .await?;
    state.devices.settle_changed().await?;
    state.devices.sync_now();
    Ok(done())
}

async fn files(
    State(state): State<DevicesState>,
    admin: Admin,
    Path(id): Path<String>,
) -> Api<Json<Value>> {
    let id = parse_id(&id)?;
    blocking(&state, move |devices, ledger| {
        let space = own_space(ledger, &admin, id)?;
        Ok(Json(json!({"files": devices.absent_files(&space)?})))
    })
    .await
}

#[derive(Deserialize)]
struct Wanted {
    node: String,
}

async fn fetch(
    State(state): State<DevicesState>,
    admin: Admin,
    Path(id): Path<String>,
    Json(wanted): Json<Wanted>,
) -> Api<Json<Value>> {
    let id = parse_id(&id)?;
    blocking(&state, move |_, ledger| own_space(ledger, &admin, id)).await?;
    let path = state.devices.fetch_file(id, wanted.node).await?;
    let size = tokio::fs::metadata(path)
        .await
        .map_err(|error| Failure::storage(error.to_string()))?
        .len();
    Ok(Json(json!({ "size": size })))
}

#[derive(Deserialize)]
struct Extent {
    #[serde(default)]
    everything: bool,
}

async fn export(
    State(state): State<DevicesState>,
    admin: Admin,
    Path(id): Path<String>,
    Query(extent): Query<Extent>,
) -> Api<Response> {
    let id = parse_id(&id)?;
    state.devices.settle().await?;
    let bytes = blocking(&state, move |devices, ledger| {
        own_space(ledger, &admin, id)?;
        let last: u64 = ledger
            .noted(LAST_PACK, id)?
            .and_then(|seq| seq.parse().ok())
            .unwrap_or(0);
        let since = if extent.everything { 0 } else { last };
        let (edits, seq) = ledger.edits_after(id, since)?;
        let about = json!({"share": hex_id(id), "edits": edits.len()});
        note(devices, &admin, "wrote an exchange file", about)?;
        let delta = Delta { space: id, edits };
        let bytes = pack::export(&delta, &ledger.space_key(id)?, ledger.key())?;
        let seq = seq.to_string();
        match ledger.once(LAST_PACK, id, &seq) {
            Err(Error::Replay) => ledger.amend(LAST_PACK, id, &seq)?,
            kept => kept?,
        }
        Ok(bytes)
    })
    .await?;
    let headers = [
        (
            header::CONTENT_TYPE,
            HeaderValue::from_static("application/octet-stream"),
        ),
        (
            header::CONTENT_DISPOSITION,
            HeaderValue::from_static("attachment; filename=\"changes.latticepack\""),
        ),
    ];
    Ok((headers, bytes).into_response())
}

async fn import(State(state): State<DevicesState>, admin: Admin, body: Bytes) -> Api<Json<Value>> {
    let taken = blocking(&state, move |devices, ledger| {
        let cover = pack::inspect(&body, &ledger.peers()?)?;
        own_space(ledger, &admin, cover.space)?;
        let about = json!({"share": hex_id(cover.space), "device": hex_id(cover.device)});
        note(devices, &admin, "read an exchange file", about)?;
        Ok(ledger.import_pack(&body)?)
    })
    .await?;
    state.devices.settle_changed().await?;
    Ok(Json(
        json!({"edits": taken.edits, "changed": taken.changed}),
    ))
}

#[derive(Deserialize)]
struct Move {
    run: String,
    device: String,
}

async fn send_run(
    State(state): State<DevicesState>,
    admin: Admin,
    Path(id): Path<String>,
    Json(wanted): Json<Move>,
) -> Api<Json<Value>> {
    let (id, device) = (parse_id(&id)?, parse_id(&wanted.device)?);
    blocking(&state, move |devices, ledger| {
        let space = own_space(ledger, &admin, id)?;
        let about = json!({"run": wanted.run, "device": wanted.device});
        note(devices, &admin, "sent a workflow run", about)?;
        devices.send_run(ledger, &wanted.run, &space, device)?;
        devices.sync_now();
        Ok(done())
    })
    .await
}

/// The names of devices by their key, for messages that name one.
fn names(ledger: &Ledger) -> Api<BTreeMap<Id, String>> {
    let devices = ledger.devices()?.into_iter();
    Ok(devices.map(|device| (device.id, device.name)).collect())
}

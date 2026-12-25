//! The door in front of a protected data folder.
//!
//! While this device cannot open the folder, or while files move to another form, the product is
//! not there yet. This small server answers on the product's own address, shows what is going on,
//! and takes the recovery code or a passkey. It ends before the product starts.

use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use axum::extract::{DefaultBodyLimit, Request, State};
use axum::http::{header, HeaderMap, HeaderValue, Method, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine as _;
use lattice_vault::{Vault, VaultError, WayIn};
use serde::Deserialize;
use serde_json::{json, Value};
use tokio::net::TcpListener;
use tokio::sync::{Notify, Semaphore};
use zeroize::Zeroizing;

use super::start;
use crate::gateway::host_guard::{enforce_host, host_name, HostPolicy};
use crate::gateway::GatewayError;

const PAGE: &str = include_str!("gate.html");
const SCRIPT: &str = include_str!("gate.js");
const STYLE: &str = include_str!("gate.css");

/// How long a start may take before the page appears.
const PATIENCE: Duration = Duration::from_millis(700);
const LONGEST_REQUEST: usize = 4096;

#[derive(Clone, Debug, PartialEq, Eq)]
enum Now {
    Working,
    Locked(String),
}

struct Door {
    root: PathBuf,
    now: Mutex<Now>,
    opened: Notify,
    /// One attempt at a time: every one of them costs memory and time on purpose.
    attempts: Semaphore,
}

impl Door {
    fn set(&self, now: Now) {
        *self.now.lock().unwrap_or_else(PoisonError::into_inner) = now;
    }

    fn now(&self) -> Now {
        self.now
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }
}

/// What came of waiting at the door.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Passed {
    Open,
    /// The process was asked to stop before anybody opened the folder.
    Stopped,
}

/// Opens the data folder at `root` before the product starts on `listener`, and gives it back.
///
/// `waits` runs once when a person has something to see or to do on the page.
pub async fn pass(
    listener: TcpListener,
    root: &Path,
    policy: HostPolicy,
    waits: impl FnOnce(),
    stop: impl Future<Output = ()>,
) -> Result<(TcpListener, Passed), GatewayError> {
    if !Vault::exists(root) {
        return Ok((listener, Passed::Open));
    }
    let door = Arc::new(Door {
        root: root.to_path_buf(),
        now: Mutex::new(Now::Working),
        opened: Notify::new(),
        attempts: Semaphore::new(1),
    });
    let mut start = Some(begin(root));
    let first = tokio::time::timeout(PATIENCE, end_of(&mut start)).await;
    if let Ok(done) = first {
        match finished(done)? {
            Ok(()) => return Ok((listener, Passed::Open)),
            Err(error) => door.set(Now::Locked(error.to_string())),
        }
        start = None;
    }

    let bind = |error: std::io::Error| GatewayError::Bind(error.to_string());
    let listener = listener.into_std().map_err(bind)?;
    let shared = TcpListener::from_std(listener.try_clone().map_err(bind)?).map_err(bind)?;
    let (close, closed) = tokio::sync::oneshot::channel::<()>();
    let service = router(Arc::clone(&door), policy);
    let mut server = lattice_base::resource::tasks::spawn(
        "host.vault_door",
        lattice_base::resource::WorkClass::Foreground,
        async move {
            let served = axum::serve(shared, service).with_graceful_shutdown(async {
                let _ = closed.await;
            });
            if let Err(error) = served.await {
                tracing::error!("the door of the data folder stopped: {error}");
            }
        },
    );
    waits();

    tokio::pin!(stop);
    let passed = loop {
        tokio::select! {
            () = &mut stop => break Passed::Stopped,
            () = door.opened.notified() => start = Some(begin(root)),
            done = end_of(&mut start) => match finished(done)? {
                Ok(()) => break Passed::Open,
                Err(error) => {
                    door.set(Now::Locked(error.to_string()));
                    start = None;
                }
            },
        }
    };
    let _ = close.send(());
    if tokio::time::timeout(Duration::from_secs(3), &mut server)
        .await
        .is_err()
    {
        server.abort();
        let _ = server.await;
    }
    Ok((TcpListener::from_std(listener).map_err(bind)?, passed))
}

/// [`pass`] for the data folder and the host names that the environment gives.
pub async fn pass_from_env(
    listener: TcpListener,
    bind: std::net::IpAddr,
    waits: impl FnOnce(),
    stop: impl Future<Output = ()>,
) -> Result<(TcpListener, Passed), GatewayError> {
    let config = lattice_base::store::RuntimeConfig::from_env();
    let policy = HostPolicy::from_env(&lattice_auth::AuthConfig::from_env().with_bind(bind));
    pass(listener, config.data_dir(), policy, waits, stop).await
}

type Start = tokio::task::JoinHandle<Result<(), VaultError>>;

fn begin(root: &Path) -> Start {
    let root = root.to_path_buf();
    tokio::task::spawn_blocking(move || start::prepare(&root))
}

/// Waits for the start that is running, or for ever while none is.
async fn end_of(start: &mut Option<Start>) -> <Start as Future>::Output {
    match start {
        Some(start) => start.await,
        None => std::future::pending().await,
    }
}

fn finished(
    done: Result<Result<(), VaultError>, tokio::task::JoinError>,
) -> Result<Result<(), VaultError>, GatewayError> {
    done.map_err(|error| GatewayError::State(format!("the data folder did not open: {error}")))
}

fn router(door: Arc<Door>, policy: HostPolicy) -> Router {
    Router::new()
        .route("/vault/door", get(describe))
        .route("/vault/door/open", post(open))
        .route(
            "/vault/door.js",
            get(|| async { asset("text/javascript", SCRIPT) }),
        )
        .route(
            "/vault/door.css",
            get(|| async { asset("text/css", STYLE) }),
        )
        .fallback(anything_else)
        .layer(DefaultBodyLimit::max(LONGEST_REQUEST))
        .layer(axum::middleware::from_fn_with_state(
            Arc::new(policy),
            enforce_host,
        ))
        .with_state(door)
}

fn asset(kind: &'static str, text: &'static str) -> Response {
    (
        [
            (header::CONTENT_TYPE, kind),
            (header::CACHE_CONTROL, "no-store"),
            (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
        ],
        text,
    )
        .into_response()
}

fn closed(now: &Now) -> Value {
    let (state, detail) = match now {
        Now::Working => ("working", "the data folder is being opened"),
        Now::Locked(reason) => ("locked", reason.as_str()),
    };
    json!({"error": "vault_locked", "state": state, "detail": detail})
}

/// Pages show the door, and everything else learns that the product is not there yet.
async fn anything_else(State(door): State<Arc<Door>>, request: Request) -> Response {
    let wants_page = request
        .headers()
        .get(header::ACCEPT)
        .and_then(|accept| accept.to_str().ok())
        .is_some_and(|accept| accept.contains("text/html"));
    if !wants_page || request.method() != Method::GET {
        return (StatusCode::LOCKED, Json(closed(&door.now()))).into_response();
    }
    let mut response = asset("text/html; charset=utf-8", PAGE);
    *response.status_mut() = StatusCode::LOCKED;
    let headers = response.headers_mut();
    headers.insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static(
            "default-src 'none'; script-src 'self'; style-src 'self'; connect-src 'self'; \
             base-uri 'none'; form-action 'none'; frame-ancestors 'none'",
        ),
    );
    headers.insert(
        header::REFERRER_POLICY,
        HeaderValue::from_static("no-referrer"),
    );
    response
}

async fn describe(State(door): State<Arc<Door>>) -> Response {
    let mut answer = closed(&door.now());
    let ways = Vault::ways_in(&door.root).unwrap_or_default();
    answer["recovery"] = json!(ways.contains(&WayIn::Recovery));
    answer["passkeys"] = ways
        .iter()
        .filter_map(|way| match way {
            WayIn::Passkey { id, rp_id, salt } => Some(json!({
                "id": id, "rp_id": rp_id, "salt": URL_SAFE_NO_PAD.encode(salt),
            })),
            _ => None,
        })
        .collect();
    ([(header::CACHE_CONTROL, "no-store")], Json(answer)).into_response()
}

#[derive(Deserialize)]
#[serde(tag = "with", rename_all = "snake_case", deny_unknown_fields)]
enum Given {
    Code { code: String },
    Passkey { id: String, secret: String },
}

/// A page of another site can send a request here, so the request has to come from this page.
fn from_this_page(headers: &HeaderMap) -> bool {
    let text = |name| {
        headers
            .get(name)
            .and_then(|value: &HeaderValue| value.to_str().ok())
    };
    match (text(header::ORIGIN), text(header::HOST)) {
        (None, _) => true,
        (Some(origin), Some(host)) => origin
            .split_once("://")
            .is_some_and(|(_, from)| from == host && host_name(from).is_some()),
        (Some(_), None) => false,
    }
}

async fn open(
    State(door): State<Arc<Door>>,
    headers: HeaderMap,
    Json(given): Json<Given>,
) -> Response {
    let refuse = |status, detail: &str| (status, Json(json!({"detail": detail}))).into_response();
    if !from_this_page(&headers) {
        return refuse(StatusCode::FORBIDDEN, "this request came from another site");
    }
    let Ok(_turn) = door.attempts.acquire().await else {
        return refuse(StatusCode::SERVICE_UNAVAILABLE, "the door is closing");
    };
    if door.now() == Now::Working {
        return Json(json!({"opened": true})).into_response();
    }
    let root = door.root.clone();
    let opened = tokio::task::spawn_blocking(move || {
        start::open_by_hand(&root, |root| match given {
            Given::Code { code } => Vault::open_with_code(root, &Zeroizing::new(code)),
            Given::Passkey { id, secret } => {
                let secret = URL_SAFE_NO_PAD
                    .decode(Zeroizing::new(secret).as_bytes())
                    .map(Zeroizing::new)
                    .map_err(|_| VaultError::Invalid("the secret is not base64".into()))?;
                Vault::open_with_passkey(root, &id, &secret)
            }
        })
        .map(drop)
    })
    .await;
    match opened {
        Ok(Ok(())) => {
            door.set(Now::Working);
            door.opened.notify_one();
            Json(json!({"opened": true})).into_response()
        }
        Ok(Err(error @ (VaultError::WrongKey | VaultError::Invalid(_)))) => {
            refuse(StatusCode::UNPROCESSABLE_ENTITY, &error.to_string())
        }
        Ok(Err(error)) => refuse(StatusCode::INTERNAL_SERVER_ERROR, &error.to_string()),
        Err(error) => refuse(StatusCode::INTERNAL_SERVER_ERROR, &error.to_string()),
    }
}

//! The encryption of the data folder: opening it, turning it on and off, and its keys.
//!
//! Every route is for an administrator. A recovery code is in an answer once and is kept nowhere.

pub mod backups;
pub mod erase;
pub mod gate;
pub mod signing;
pub mod start;

use std::path::{Path, PathBuf};
use std::sync::Arc;

use axum::extract::{FromRequestParts, State};
use axum::http::request::Parts as RequestParts;
use axum::http::{header, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, post, put};
use axum::{Json, Router};
use lattice_auth::audit::record_in_chain;
use lattice_auth::{AuditRisk, AuthState};
use lattice_base::pytime::now_iso;
use lattice_base::store::sealed;
use lattice_vault::{Intent, Vault, VaultError, WayIn};
use serde_json::{json, Map, Value};
use zeroize::Zeroizing;

pub const MOUNTED: &[(&str, &str)] = &[
    ("GET", "/api/vault"),
    ("POST", "/api/vault/protect"),
    ("POST", "/api/vault/recovery-code"),
    ("POST", "/api/vault/change-key"),
    ("POST", "/api/vault/remove"),
    ("GET", "/api/vault/passkeys"),
    ("POST", "/api/vault/passkeys/options"),
    ("POST", "/api/vault/passkeys"),
    ("DELETE", "/api/vault/passkeys/:key_id"),
    ("PUT", "/api/vault/signing"),
    ("POST", "/api/vault/signing/options"),
    ("GET", "/api/vault/backups"),
    ("PUT", "/api/vault/backups"),
    ("POST", "/api/vault/backups"),
    ("POST", "/api/vault/backups/check"),
    ("POST", "/api/vault/backups/open"),
    ("DELETE", "/api/vault/backups/:backup_id"),
    ("POST", "/api/vault/restore"),
    ("DELETE", "/api/vault/restore"),
    ("GET", "/api/vault/erase"),
    ("POST", "/api/vault/erase"),
];

/// What the encryption leaves as it is, for the page to say so.
const NOT_COVERED: &[&str] = &[
    "exports",
    "logs",
    "models",
    "pack_work",
    "agent_folder",
    "notes",
];

#[derive(Clone)]
pub struct VaultState {
    pub auth: Arc<AuthState>,
    pub data_dir: PathBuf,
    pub signing: Arc<signing::Signing>,
    pub backups: Arc<backups::Backups>,
    pub stores: Arc<erase::Stores>,
}

pub fn router(state: VaultState) -> Router {
    Router::new()
        .route("/api/vault", get(overview))
        .route("/api/vault/protect", post(protect))
        .route("/api/vault/recovery-code", post(recovery_code))
        .route("/api/vault/change-key", post(change_key))
        .route("/api/vault/remove", post(remove))
        .route("/api/vault/passkeys", get(signing::list).post(signing::add))
        .route("/api/vault/passkeys/options", post(signing::adding))
        .route("/api/vault/passkeys/{key_id}", delete(signing::forget))
        .route("/api/vault/signing", put(signing::rule))
        .route("/api/vault/signing/options", post(signing::question))
        .route(
            "/api/vault/backups",
            get(backups::overview).put(backups::set).post(backups::take),
        )
        .route("/api/vault/backups/check", post(backups::check))
        .route("/api/vault/backups/open", post(backups::look_into))
        .route("/api/vault/backups/{backup_id}", delete(backups::forget))
        .route(
            "/api/vault/restore",
            post(backups::restore).delete(backups::call_off),
        )
        .route("/api/vault/erase", get(erase::overview).post(erase::erase))
        .with_state(state)
}

struct Failure(StatusCode, String);

impl From<String> for Failure {
    fn from(detail: String) -> Self {
        Self(StatusCode::INTERNAL_SERVER_ERROR, detail)
    }
}

impl From<VaultError> for Failure {
    fn from(error: VaultError) -> Self {
        let status = match error {
            VaultError::Invalid(_) => StatusCode::CONFLICT,
            VaultError::WrongKey => StatusCode::UNPROCESSABLE_ENTITY,
            VaultError::Unsupported(_) => StatusCode::NOT_IMPLEMENTED,
            _ => StatusCode::INTERNAL_SERVER_ERROR,
        };
        Self(status, error.to_string())
    }
}

impl IntoResponse for Failure {
    fn into_response(self) -> Response {
        (self.0, Json(json!({"detail": self.1}))).into_response()
    }
}

struct Answer(Value);

impl IntoResponse for Answer {
    fn into_response(self) -> Response {
        ([(header::CACHE_CONTROL, "no-store")], Json(self.0)).into_response()
    }
}

type Api = Result<Answer, Failure>;

struct Admin(String);

impl FromRequestParts<VaultState> for Admin {
    type Rejection = Response;

    async fn from_request_parts(
        parts: &mut RequestParts,
        state: &VaultState,
    ) -> Result<Self, Response> {
        let identity = state.auth.require_admin(&parts.headers)?;
        Ok(Self(identity.email))
    }
}

struct SignedIn;

impl FromRequestParts<VaultState> for SignedIn {
    type Rejection = Response;

    async fn from_request_parts(
        parts: &mut RequestParts,
        state: &VaultState,
    ) -> Result<Self, Response> {
        state.auth.require_user(&parts.headers).map(|_| Self)
    }
}

/// Runs work with files and keys away from the request threads.
async fn blocking(state: VaultState, work: impl FnOnce(&Path) -> Api + Send + 'static) -> Api {
    tokio::task::spawn_blocking(move || work(&state.data_dir))
        .await
        .map_err(|error| Failure::from(error.to_string()))?
}

fn record(root: &Path, event: &str, fields: &[(&str, &str)]) -> Result<(), Failure> {
    let fields: Map<String, Value> = fields
        .iter()
        .map(|(name, value)| ((*name).to_owned(), json!(value)))
        .collect();
    record_in_chain(root, event, fields, AuditRisk::High)
        .map(|_| ())
        .map_err(|error| Failure::from(format!("{error:?}")))
}

/// Notes a decision in the audit chain before it takes effect.
fn note(root: &Path, admin: &Admin, action: &str) -> Result<(), Failure> {
    let fields = [("user_email", admin.0.as_str()), ("action", action)];
    record(root, "vault_changed", &fields)
}

fn opened(root: &Path) -> Result<Arc<Vault>, Failure> {
    start::opened(root).ok_or_else(|| {
        Failure(
            StatusCode::CONFLICT,
            "this data folder is not protected".into(),
        )
    })
}

fn describe(root: &Path) -> Result<Value, Failure> {
    let Some(vault) = start::opened(root) else {
        return Ok(json!({
            "protected": false, "pending": null, "problem": null, "created_at": null,
            "keystore": null, "in_hardware": false, "recovery": false,
            "waiting": {"databases": 0, "files": 0}, "not_covered": NOT_COVERED,
        }));
    };
    let unread = |error: String| Failure::from(format!("the data folder cannot be read: {error}"));
    let databases = sealed::plain_databases(root)
        .map_err(|error| unread(error.to_string()))?
        .len();
    let files = lattice_vault::files::plain_files(root)
        .map_err(|error| unread(error.to_string()))?
        .len();
    let pending = match vault.intent() {
        Intent::Remove => Some("remove"),
        Intent::ChangeKey => Some("change_key"),
        Intent::Protect => (databases + files > 0).then_some("protect"),
    };
    let ways = vault.ways();
    let keystore = ways.iter().find_map(|way| match way {
        WayIn::Device(keystore) => Some(*keystore),
        _ => None,
    });
    Ok(json!({
        "protected": true,
        "pending": pending,
        "problem": start::problem(root),
        "created_at": vault.created_at(),
        "keystore": keystore.map(|keystore| keystore.as_str()),
        "in_hardware": keystore.is_some_and(|keystore| keystore.in_hardware()),
        "recovery": ways.contains(&WayIn::Recovery),
        "waiting": {"databases": databases, "files": files},
        "not_covered": NOT_COVERED,
    }))
}

fn with_code(root: &Path, code: &Zeroizing<String>) -> Api {
    let mut answer = describe(root)?;
    answer["recovery_code"] = json!(code.as_str());
    Ok(Answer(answer))
}

async fn overview(State(state): State<VaultState>, _: Admin) -> Api {
    blocking(state, |root| describe(root).map(Answer)).await
}

/// Makes the keys. What is written from now on is encrypted, and the next start moves the rest.
async fn protect(State(state): State<VaultState>, admin: Admin) -> Api {
    blocking(state, move |root| {
        if let Some(vault) = start::opened(root) {
            if vault.intent() != Intent::Remove {
                return Err(Failure(
                    StatusCode::CONFLICT,
                    "this data folder is already protected".into(),
                ));
            }
            note(root, &admin, "keep the data folder encrypted")?;
            vault.set_intent(Intent::Protect)?;
            start::look_again(root);
            return describe(root).map(Answer);
        }
        note(root, &admin, "encrypt the data folder")?;
        start::keep_out_of_core_files();
        let made = Vault::create(root, &now_iso())?;
        start::publish(made.vault);
        start::look_again(root);
        with_code(root, &made.recovery_code)
    })
    .await
}

async fn recovery_code(State(state): State<VaultState>, admin: Admin) -> Api {
    blocking(state, move |root| {
        let vault = opened(root)?;
        note(root, &admin, "replace the recovery code")?;
        let code = vault.new_recovery_code(&now_iso())?;
        backups::keys_changed(root);
        with_code(root, &code)
    })
    .await
}

/// A backup that waits is encrypted with the keys that are in use now.
fn no_restore_waits(root: &Path) -> Result<(), Failure> {
    if backups::restore_waits(root) {
        return Err(Failure(
            StatusCode::CONFLICT,
            "a backup waits to be brought back at the next start".into(),
        ));
    }
    Ok(())
}

async fn change_key(State(state): State<VaultState>, admin: Admin) -> Api {
    blocking(state, move |root| {
        let vault = opened(root)?;
        if vault.intent() != Intent::Protect {
            return Err(Failure(
                StatusCode::CONFLICT,
                "an earlier change waits for the next start".into(),
            ));
        }
        no_restore_waits(root)?;
        note(root, &admin, "change the data key")?;
        vault.begin_key_change()?;
        describe(root).map(Answer)
    })
    .await
}

/// Has the next start turn every file back into a plain one.
async fn remove(State(state): State<VaultState>, admin: Admin) -> Api {
    blocking(state, move |root| {
        let vault = opened(root)?;
        if vault.intent() == Intent::ChangeKey {
            return Err(Failure(
                StatusCode::CONFLICT,
                "an earlier change waits for the next start".into(),
            ));
        }
        no_restore_waits(root)?;
        note(root, &admin, "stop encrypting the data folder")?;
        vault.set_intent(Intent::Remove)?;
        describe(root).map(Answer)
    })
    .await
}

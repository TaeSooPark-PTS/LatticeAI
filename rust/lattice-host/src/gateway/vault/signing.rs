//! Security keys: adding them, and having them sign what cannot easily be taken back.
//!
//! A key signs the method, the address and the body of one request, once, within two minutes. The
//! request itself carries the signature, so what runs is exactly what was signed.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use axum::body::{to_bytes, Body, Bytes};
use axum::extract::{Request, State};
use axum::http::{header, HeaderMap, Method, StatusCode};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use axum::Json;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine as _;
use lattice_auth::webauthn::{self, Assertion, Expected, WebauthnError, ALGORITHMS};
use lattice_base::pytime::now_iso;
use lattice_vault::{Passkey, Vault, WayIn};
use serde::Deserialize;
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};
use zeroize::Zeroizing;

use super::{blocking, note, opened, start, Admin, Answer, Api, Failure, SignedIn, VaultState};
use crate::gateway::host_guard::host_name;

/// Carries an [`Assertion`] as base64url of its JSON.
pub const SIGNATURE_HEADER: &str = "x-lattice-signature";

const LIFETIME: Duration = Duration::from_secs(120);
const OPEN_QUESTIONS: usize = 64;
const LARGEST_BODY: usize = 1 << 20;
const LONGEST_LABEL: usize = 80;

/// What needs a signature once an administrator asks for signatures. `*` stands for one part.
const RISKY: &[(Method, &str)] = &[
    (Method::POST, "/agent/resume"),
    (Method::POST, "/rust/agent/resume"),
    (Method::POST, "/permissions/approve/*"),
    (Method::POST, "/workflows/api/runs/*/steps/*/approve"),
    (Method::POST, "/workspace/orgs/*/archive"),
    (Method::POST, "/api/proposals/*/approve"),
    (Method::POST, "/api/devices/pairing/confirm"),
    (Method::POST, "/api/vault/recovery-code"),
    (Method::POST, "/api/vault/change-key"),
    (Method::POST, "/api/vault/remove"),
    (Method::POST, "/api/vault/passkeys"),
    (Method::DELETE, "/api/vault/passkeys/*"),
    (Method::DELETE, "/api/vault/backups/*"),
    (Method::POST, "/api/vault/restore"),
    (Method::POST, "/api/vault/erase"),
];

fn is_risky(method: &Method, path: &str) -> bool {
    RISKY.iter().any(|(known, pattern)| {
        known == method
            && pattern.split('/').count() == path.split('/').count()
            && pattern
                .split('/')
                .zip(path.split('/'))
                .all(|(wanted, part)| wanted == "*" || wanted == part)
    })
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Purpose {
    Register { salt: [u8; 32] },
    Approve { request: [u8; 32] },
}

#[derive(Clone, Debug)]
struct Asked {
    purpose: Purpose,
    page: Page,
    at: Instant,
}

/// The address a question was asked from. A key is bound to its name.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Page {
    origin: String,
    rp_id: String,
}

impl Page {
    /// Browsers offer security keys only on `localhost` and on https, and never for a bare number.
    fn of(headers: &HeaderMap) -> Result<Self, Failure> {
        let origin = headers
            .get(header::ORIGIN)
            .and_then(|origin| origin.to_str().ok())
            .unwrap_or_default();
        origin
            .split_once("://")
            .and_then(|(scheme, host)| {
                let name = host_name(host)?;
                let numeric = name.parse::<std::net::IpAddr>().is_ok();
                (!numeric && (scheme == "https" || name == "localhost")).then(|| Self {
                    origin: origin.to_owned(),
                    rp_id: name,
                })
            })
            .ok_or_else(|| {
                Failure(
                    StatusCode::CONFLICT,
                    "security keys work only at http://localhost or an https address".into(),
                )
            })
    }
}

/// The questions that wait for a security key.
pub struct Signing {
    data_dir: PathBuf,
    asked: Mutex<BTreeMap<[u8; 32], Asked>>,
}

/// The digest that a signature is bound to.
pub fn request_digest(method: &Method, path: &str, body: &[u8]) -> [u8; 32] {
    digest_of(method, path, &Sha256::digest(body).into())
}

fn digest_of(method: &Method, path: &str, body: &[u8; 32]) -> [u8; 32] {
    let mut digest = Sha256::new();
    digest.update(b"lattice.signed-request.v1\n");
    digest.update(format!("{method}\n{path}\n").as_bytes());
    digest.update(body);
    digest.finalize().into()
}

impl From<WebauthnError> for Failure {
    fn from(error: WebauthnError) -> Self {
        Self(StatusCode::FORBIDDEN, error.to_string())
    }
}

/// A registration that took too long, or that was sent before.
fn registration_over() -> Failure {
    Failure(
        StatusCode::GONE,
        "the time to register this security key is over".into(),
    )
}

fn unanswerable() -> Failure {
    Failure(
        StatusCode::FORBIDDEN,
        "this question of the security key is no longer open".into(),
    )
}

impl Signing {
    pub fn new(data_dir: &Path) -> Self {
        Self {
            data_dir: data_dir.to_path_buf(),
            asked: Mutex::default(),
        }
    }

    fn ask(&self, purpose: Purpose, page: Page) -> Result<String, Failure> {
        let mut challenge = [0; 32];
        getrandom::fill(&mut challenge).map_err(|error| Failure::from(error.to_string()))?;
        let mut asked = self.asked.lock().unwrap_or_else(PoisonError::into_inner);
        asked.retain(|_, question| question.at.elapsed() < LIFETIME);
        if asked.len() >= OPEN_QUESTIONS {
            return Err(Failure(
                StatusCode::TOO_MANY_REQUESTS,
                "too many questions wait for a security key".into(),
            ));
        }
        let at = Instant::now();
        asked.insert(challenge, Asked { purpose, page, at });
        Ok(URL_SAFE_NO_PAD.encode(challenge))
    }

    /// Takes the question that `client_data` answers. Each one can be answered once.
    fn take(&self, client_data: &str) -> Result<([u8; 32], Asked), Failure> {
        #[derive(Deserialize)]
        struct Answered {
            challenge: String,
        }
        let challenge = URL_SAFE_NO_PAD
            .decode(client_data)
            .ok()
            .and_then(|raw| serde_json::from_slice::<Answered>(&raw).ok())
            .and_then(|answered| URL_SAFE_NO_PAD.decode(answered.challenge).ok())
            .and_then(|raw| <[u8; 32]>::try_from(raw).ok())
            .ok_or_else(unanswerable)?;
        self.asked
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&challenge)
            .filter(|asked| asked.at.elapsed() < LIFETIME)
            .map(|asked| (challenge, asked))
            .ok_or_else(unanswerable)
    }

    /// Checks the signature in `headers` for this request, where one is required.
    fn check(
        &self,
        headers: &HeaderMap,
        method: &Method,
        path: &str,
        body: &[u8],
    ) -> Result<(), Failure> {
        let Some(vault) = start::opened(&self.data_dir).filter(|vault| vault.signs_risky()) else {
            return Ok(());
        };
        let Some(header) = headers.get(SIGNATURE_HEADER) else {
            return Err(Failure(
                StatusCode::PRECONDITION_REQUIRED,
                "this needs the signature of a security key".into(),
            ));
        };
        let assertion: Assertion = URL_SAFE_NO_PAD
            .decode(header.as_bytes())
            .ok()
            .and_then(|raw| serde_json::from_slice(&raw).ok())
            .ok_or(WebauthnError::Unreadable("header"))?;
        let (challenge, asked) = self.take(&assertion.client_data)?;
        let request = request_digest(method, path, body);
        if asked.purpose != (Purpose::Approve { request }) {
            return Err(WebauthnError::OtherChallenge.into());
        }
        let known = vault.passkeys();
        let key = known
            .iter()
            .find(|key| key.id == assertion.id && key.rp_id == asked.page.rp_id)
            .ok_or_else(|| {
                Failure(
                    StatusCode::FORBIDDEN,
                    "this security key is not registered".into(),
                )
            })?;
        let expected = Expected {
            challenge: &challenge,
            origin: &asked.page.origin,
            rp_id: &asked.page.rp_id,
        };
        let counter = webauthn::verify(&assertion, &expected, &key.public_key, key.counter)?;
        if counter != key.counter {
            vault.note_passkey_use(&key.id, counter)?;
        }
        super::record(
            &self.data_dir,
            "risky_action_signed",
            &[("path", path), ("security_key", &key.label)],
        )
    }
}

fn refused(failure: Failure) -> Response {
    let error = if failure.0 == StatusCode::PRECONDITION_REQUIRED {
        "signature_required"
    } else {
        "signature_refused"
    };
    (
        failure.0,
        Json(json!({"error": error, "detail": failure.1})),
    )
        .into_response()
}

/// Whether the request approves nothing: it calls a run off, or only asks for the token that the
/// approval of a workflow step has to carry.
fn approves_nothing(path: &str, body: &[u8]) -> bool {
    let read = serde_json::from_slice::<Map<String, Value>>(body);
    if path.ends_with("/agent/resume") {
        let mut answers = read
            .iter()
            .flat_map(|body| [body.get("approve"), body.get("approved")])
            .flatten()
            .peekable();
        return answers.peek().is_some() && answers.all(|answer| answer == false);
    }
    path.starts_with("/workflows/")
        && (body.is_empty() || read.is_ok_and(|body| !body.contains_key("approval_token")))
}

/// Lets a risky request through only with the signature of a registered key, where that is asked
/// for.
pub async fn require(
    State(signing): State<Arc<Signing>>,
    request: Request,
    next: Next,
) -> Response {
    if !is_risky(request.method(), request.uri().path()) {
        return next.run(request).await;
    }
    let (parts, body) = request.into_parts();
    let Ok(body) = to_bytes(body, LARGEST_BODY).await else {
        return StatusCode::PAYLOAD_TOO_LARGE.into_response();
    };
    if !approves_nothing(parts.uri.path(), &body) {
        let (headers, method) = (parts.headers.clone(), parts.method.clone());
        let (path, signed) = (parts.uri.path().to_owned(), body.clone());
        let checked =
            tokio::task::spawn_blocking(move || signing.check(&headers, &method, &path, &signed))
                .await
                .map_err(|error| Failure::from(error.to_string()));
        if let Err(failure) = checked.and_then(|checked| checked) {
            return refused(failure);
        }
    }
    next.run(Request::from_parts(parts, Body::from(body))).await
}

fn shown(vault: &Vault) -> Value {
    let opening: Vec<String> = vault
        .ways()
        .into_iter()
        .filter_map(|way| match way {
            WayIn::Passkey { id, .. } => Some(id),
            _ => None,
        })
        .collect();
    let keys: Vec<Value> = vault
        .passkeys()
        .iter()
        .map(|key| {
            json!({"id": key.id, "label": key.label, "added_at": key.added_at,
                   "site": key.rp_id, "opens_folder": opening.contains(&key.id)})
        })
        .collect();
    json!({"passkeys": keys, "signs_risky": vault.signs_risky()})
}

pub(super) async fn list(State(state): State<VaultState>, _: Admin) -> Api {
    blocking(state, |root| Ok(Answer(shown(&*opened(root)?)))).await
}

/// The question a browser needs to make a new key.
pub(super) async fn adding(
    State(state): State<VaultState>,
    admin: Admin,
    headers: HeaderMap,
) -> Api {
    let page = Page::of(&headers)?;
    let vault = opened(&state.data_dir)?;
    let mut salt = [0; 32];
    getrandom::fill(&mut salt).map_err(|error| Failure::from(error.to_string()))?;
    let user = Sha256::digest(admin.0.as_bytes());
    let known: Vec<String> = vault
        .passkeys()
        .into_iter()
        .filter(|key| key.rp_id == page.rp_id)
        .map(|key| key.id)
        .collect();
    let rp_id = page.rp_id.clone();
    let challenge = state.signing.ask(Purpose::Register { salt }, page)?;
    Ok(Answer(json!({
        "challenge": challenge, "rp_id": rp_id, "user_id": URL_SAFE_NO_PAD.encode(user),
        "user_name": admin.0, "algorithms": ALGORITHMS, "known": known,
        "salt": URL_SAFE_NO_PAD.encode(salt),
    })))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct NewKey {
    label: String,
    client_data: String,
    attestation: String,
    /// What the key computes from the salt. With it the key can also open the data folder.
    #[serde(default)]
    secret: Option<String>,
}

pub(super) async fn add(
    State(state): State<VaultState>,
    admin: Admin,
    Json(new): Json<NewKey>,
) -> Api {
    let label: String = new.label.trim().chars().take(LONGEST_LABEL).collect();
    if label.is_empty() {
        return Err(Failure(
            StatusCode::UNPROCESSABLE_ENTITY,
            "a security key needs a name".into(),
        ));
    }
    let (challenge, asked) = state
        .signing
        .take(&new.client_data)
        .map_err(|_| registration_over())?;
    let Purpose::Register { salt } = asked.purpose else {
        return Err(unanswerable());
    };
    let expected = Expected {
        challenge: &challenge,
        origin: &asked.page.origin,
        rp_id: &asked.page.rp_id,
    };
    let made = webauthn::register(&new.client_data, &new.attestation, &expected)?;
    let secret = new
        .secret
        .map(|secret| URL_SAFE_NO_PAD.decode(Zeroizing::new(secret).as_bytes()))
        .transpose()
        .map_err(|_| WebauthnError::Unreadable("secret"))?
        .map(Zeroizing::new);
    let passkey = Passkey {
        id: made.id,
        label,
        public_key: made.public_key,
        counter: made.counter,
        rp_id: asked.page.rp_id,
        added_at: now_iso(),
    };
    blocking(state, move |root| {
        let vault = opened(root)?;
        note(root, &admin, "add a security key")?;
        let secret = secret.as_ref().map(|secret| (&salt[..], secret.as_slice()));
        vault.add_passkey(passkey, secret, &now_iso())?;
        super::backups::keys_changed(root);
        Ok(Answer(shown(&vault)))
    })
    .await
}

pub(super) async fn forget(
    State(state): State<VaultState>,
    admin: Admin,
    axum::extract::Path(id): axum::extract::Path<String>,
) -> Api {
    blocking(state, move |root| {
        let vault = opened(root)?;
        note(root, &admin, "remove a security key")?;
        if !vault.remove_passkey(&id)? {
            return Err(Failure(
                StatusCode::NOT_FOUND,
                "this security key is not registered".into(),
            ));
        }
        super::backups::keys_changed(root);
        Ok(Answer(shown(&vault)))
    })
    .await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Rule {
    signs_risky: bool,
    /// Turns the rule off without a key, for somebody who lost it.
    #[serde(default)]
    recovery_code: Option<String>,
}

/// Turning the rule off takes a signature too, or the recovery code.
pub(super) async fn rule(
    State(state): State<VaultState>,
    admin: Admin,
    headers: HeaderMap,
    body: Bytes,
) -> Api {
    let rule: Rule = serde_json::from_slice(&body)
        .map_err(|error| Failure(StatusCode::UNPROCESSABLE_ENTITY, error.to_string()))?;
    let signing = Arc::clone(&state.signing);
    blocking(state, move |root| {
        let vault = opened(root)?;
        if !rule.signs_risky {
            match rule.recovery_code.map(Zeroizing::new) {
                Some(code) => drop(Vault::open_with_code(root, &code)?),
                None => signing.check(&headers, &Method::PUT, "/api/vault/signing", &body)?,
            }
        }
        note(root, &admin, "change what a security key has to sign")?;
        vault.set_signs_risky(rule.signs_risky)?;
        Ok(Answer(shown(&vault)))
    })
    .await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct ToSign {
    method: String,
    path: String,
    /// SHA-256 of the body, in base64url.
    body_sha256: String,
}

/// The question that the key of anybody who is signed in answers for one request.
pub(super) async fn question(
    State(state): State<VaultState>,
    _: SignedIn,
    headers: HeaderMap,
    Json(wanted): Json<ToSign>,
) -> Api {
    let page = Page::of(&headers)?;
    let unreadable = |what: &str| Failure(StatusCode::UNPROCESSABLE_ENTITY, what.into());
    let method = Method::from_bytes(wanted.method.as_bytes())
        .map_err(|_| unreadable("the method cannot be read"))?;
    let body = URL_SAFE_NO_PAD
        .decode(&wanted.body_sha256)
        .ok()
        .and_then(|body| <[u8; 32]>::try_from(body).ok())
        .ok_or_else(|| unreadable("the digest of the body cannot be read"))?;
    let keys: Vec<String> = opened(&state.data_dir)?
        .passkeys()
        .into_iter()
        .filter(|key| key.rp_id == page.rp_id)
        .map(|key| key.id)
        .collect();
    let rp_id = page.rp_id.clone();
    let request = digest_of(&method, &wanted.path, &body);
    let challenge = state.signing.ask(Purpose::Approve { request }, page)?;
    Ok(Answer(
        json!({"challenge": challenge, "rp_id": rp_id, "keys": keys}),
    ))
}

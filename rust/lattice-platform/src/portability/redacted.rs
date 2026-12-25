//! A document that can be handed on with parts of it hidden, and checked by whoever gets it.
//!
//! The file proves that this device had one whole text and that every visible word stands in it
//! unchanged at its place. It does not prove that the text is true, nor who holds the device: the
//! reader compares the fingerprint for that. Nothing about it is stored here, because the secrets
//! follow from the device identity and the text.

use std::ops::Range;

use axum::extract::{rejection::JsonRejection, DefaultBodyLimit, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::post;
use axum::{Json, Router};
use lattice_auth::http_reply::{detail, now_iso_utc};
use lattice_base::redact::find_sensitive;
use lattice_knowledge::partial::{self, Bytes32, Counts, Hidden, Part, PartialError, Shown, Whole};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use super::share::emit_portability_audit;
use super::status::graph_refusal;
use super::vault::{entry, Entry, Scope, Sought};
use super::PortabilityState;
use crate::device_identity::DeviceIdentity;
use crate::network::{fingerprint_of, verify_signature, PeerRegistry, PEERS_FILE};

const FORMAT: &str = "latticeai.redacted";
const VERSION: u32 = 1;
const ALGORITHM: &str = "ed25519";
const PURPOSE: &str = "lattice.redacted.v1";
/// Longest text that can be prepared for hiding.
const LONGEST_TEXT: usize = 1024 * 1024;
/// Longest file that is checked.
const LONGEST_FILE: usize = 64 * 1024 * 1024;

pub(super) fn routes() -> Router<PortabilityState> {
    Router::new()
        .route("/api/knowledge-graph/redacted/read", post(read))
        .route("/api/knowledge-graph/redacted/make", post(make))
        .route(
            "/api/knowledge-graph/redacted/check",
            post(check).layer(DefaultBodyLimit::max(LONGEST_FILE)),
        )
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Signer {
    fingerprint: String,
    public_key: String,
    algorithm: String,
}

/// The file that is handed on.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Share {
    format: String,
    version: u32,
    made_at: String,
    signer: Signer,
    signature: String,
    document: Shown,
}

fn signed_message(made_at: &str, document: &Shown) -> Vec<u8> {
    format!("{PURPOSE}\0{made_at}\n{}\n", document.digest()).into_bytes()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
enum Problem {
    /// Not a file of this kind, or of a later version.
    NotAShare,
    /// The visible text does not belong to the root, or was changed after it was signed.
    Altered,
}

impl Share {
    fn make(identity: &DeviceIdentity, document: Shown) -> Self {
        let made_at = now_iso_utc();
        Self {
            format: FORMAT.into(),
            version: VERSION,
            signature: identity.sign(&signed_message(&made_at, &document)),
            made_at,
            signer: Signer {
                fingerprint: identity.fingerprint(),
                public_key: identity.public_key_b64(),
                algorithm: ALGORITHM.into(),
            },
            document,
        }
    }

    /// How much is visible, if nothing was changed. The fingerprint is computed, not believed.
    fn check(&self) -> Result<Counts, Problem> {
        if self.format != FORMAT
            || self.version != VERSION
            || self.signer.algorithm != ALGORITHM
            || fingerprint_of(&self.signer.public_key).as_ref() != Ok(&self.signer.fingerprint)
        {
            return Err(Problem::NotAShare);
        }
        let counts = self.document.check().map_err(|_| Problem::Altered)?;
        let message = signed_message(&self.made_at, &self.document);
        verify_signature(&self.signer.public_key, &message, &self.signature)
            .then_some(counts)
            .ok_or(Problem::Altered)
    }
}

impl Entry {
    fn whole(&self) -> Whole<'_> {
        Whole {
            title: &self.title,
            source_sha256: &self.source_sha256,
            text: &self.text,
        }
    }

    /// Follows from the whole entry, so a changed text never meets the secrets of the old one.
    fn seed(&self, identity: &DeviceIdentity) -> Bytes32 {
        let about = [&*self.title, &*self.source_sha256, &*self.text];
        Bytes32(identity.secret_for(PURPOSE, &about))
    }
}

struct Refusal(StatusCode, String);

impl Refusal {
    fn new(status: StatusCode, message: &str) -> Self {
        Self(status, message.to_owned())
    }

    fn failed(error: &dyn std::fmt::Display) -> Self {
        Self(StatusCode::INTERNAL_SERVER_ERROR, error.to_string())
    }
}

impl From<PartialError> for Refusal {
    fn from(error: PartialError) -> Self {
        Self(StatusCode::UNPROCESSABLE_ENTITY, error.to_string())
    }
}

impl IntoResponse for Refusal {
    fn into_response(self) -> Response {
        detail(self.0, &self.1)
    }
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Which {
    document_id: String,
    workspace_id: Option<String>,
}

type Body<T> = Result<Json<T>, JsonRejection>;

fn body<T>(body: Body<T>) -> Result<T, Response> {
    match body {
        Ok(Json(body)) => Ok(body),
        Err(refused) => Err(detail(refused.status(), &refused.body_text())),
    }
}

/// Lets an administrator look at a document, and runs `then` with it away from other requests.
async fn with_entry<T: Send + 'static>(
    state: &PortabilityState,
    headers: &HeaderMap,
    which: Which,
    then: impl FnOnce(&Entry, &DeviceIdentity) -> Result<T, Refusal> + Send + 'static,
) -> Result<T, Response> {
    let viewer = state.auth.require_admin(headers)?;
    if let Some(refusal) = graph_refusal(state, headers) {
        return Err(refusal);
    }
    let workspace_id = which
        .workspace_id
        .map(|id| id.trim().to_owned())
        .filter(|id| !id.is_empty());
    if state.auth.effective_require_auth() && workspace_id.is_none() {
        let message = "workspace_id is required when sign-in is required.";
        return Err(detail(StatusCode::BAD_REQUEST, message));
    }
    let scope = Scope {
        workspace_id,
        viewer: state.auth.graph_viewer(&viewer.email),
    };
    let db = state.config.graph_db_path();
    let identity = state.identity.clone();
    let work = move || {
        let sought = entry(&db, &scope, &which.document_id).map_err(|e| Refusal::failed(&e))?;
        let entry = match sought {
            Sought::Found(entry) => entry,
            Sought::Missing => {
                return Err(Refusal::new(StatusCode::NOT_FOUND, "Document not found."))
            }
            Sought::MustStay => {
                return Err(Refusal::new(
                    StatusCode::FORBIDDEN,
                    "This document is marked to stay on this device.",
                ))
            }
        };
        if entry.text.len() > LONGEST_TEXT {
            return Err(Refusal::new(
                StatusCode::PAYLOAD_TOO_LARGE,
                "The document is too long for this.",
            ));
        }
        then(&entry, &identity)
    };
    match tokio::task::spawn_blocking(work).await {
        Ok(done) => done.map_err(IntoResponse::into_response),
        Err(error) => Err(Refusal::failed(&error).into_response()),
    }
}

#[derive(Debug, Serialize)]
struct Suggestion {
    from: usize,
    to: usize,
    kind: &'static str,
}

#[derive(Debug, Serialize)]
struct Prepared {
    title: String,
    source_sha256: Option<String>,
    root: Bytes32,
    pieces: Vec<String>,
    /// Pieces that look like personal data or secrets.
    suggested: Vec<Suggestion>,
}

fn suggestions(text: &str, pieces: &[&str]) -> Vec<Suggestion> {
    let mut starts = Vec::with_capacity(pieces.len());
    let mut at = 0;
    for piece in pieces {
        starts.push(at);
        at += piece.len();
    }
    let touched = |place: &Range<usize>| {
        let from = starts.partition_point(|start| *start <= place.start) - 1;
        from..starts.partition_point(|start| *start < place.end)
    };
    find_sensitive(text)
        .into_iter()
        .map(|(kind, place)| (kind, touched(&place)))
        .map(|(kind, Range { start, end })| Suggestion {
            from: start,
            to: end,
            kind,
        })
        .collect()
}

async fn read(
    State(state): State<PortabilityState>,
    headers: HeaderMap,
    asked: Body<Which>,
) -> Result<Json<Prepared>, Response> {
    let which = body(asked)?;
    let prepared = with_entry(&state, &headers, which, |entry, identity| {
        let pieces = partial::pieces(&entry.text);
        Ok(Prepared {
            title: entry.title.clone(),
            source_sha256: Some(entry.source_sha256.clone()).filter(|hash| !hash.is_empty()),
            root: partial::root(&entry.whole(), &entry.seed(identity))?,
            suggested: suggestions(&entry.text, &pieces),
            pieces: pieces.into_iter().map(str::to_owned).collect(),
        })
    });
    prepared.await.map(Json)
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Making {
    document_id: String,
    workspace_id: Option<String>,
    /// What `read` gave. It differs once the document has changed.
    root: Bytes32,
    /// Pieces to hide, each as first and one past the last.
    hide: Vec<(usize, usize)>,
    #[serde(default)]
    hide_title: bool,
    /// A hash of the source lets anyone who has the file recognise it, so it is hidden unless
    /// asked for.
    #[serde(default)]
    show_source: bool,
}

async fn make(
    State(state): State<PortabilityState>,
    headers: HeaderMap,
    asked: Body<Making>,
) -> Result<Json<Share>, Response> {
    let asked = body(asked)?;
    let which = Which {
        document_id: asked.document_id,
        workspace_id: asked.workspace_id,
    };
    let workspace_id = which.workspace_id.clone();
    let making = with_entry(&state, &headers, which, move |entry, identity| {
        let hidden = Hidden {
            title: asked.hide_title,
            source_sha256: !asked.show_source || entry.source_sha256.is_empty(),
            pieces: asked.hide,
        };
        let shown = partial::show(&entry.whole(), &entry.seed(identity), &hidden)?;
        if shown.root != asked.root {
            return Err(Refusal::new(
                StatusCode::CONFLICT,
                "The document changed meanwhile. Open it again.",
            ));
        }
        let share = Share::make(identity, shown);
        let counts = share.check().map_err(|_| PartialError::Altered)?;
        Ok((share, counts))
    });
    let (share, counts) = making.await?;
    emit_portability_audit(
        &state,
        "redacted_share_made",
        json!({
            "root": share.document.root,
            "hidden_pieces": counts.hidden,
            "visible_pieces": counts.visible,
            "workspace_id": workspace_id,
        }),
    );
    Ok(Json(share))
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Checking {
    share: Value,
}

#[derive(Debug, Clone, Copy, Serialize)]
#[serde(rename_all = "snake_case")]
enum Sender {
    ThisDevice,
    PairedDevice,
    Unknown,
}

#[derive(Debug, Serialize)]
struct Checked {
    fingerprint: String,
    from: Sender,
    made_at: String,
    title: Option<String>,
    source_sha256: Option<String>,
    parts: Vec<Part>,
    visible: u64,
    hidden: u64,
    gaps: u64,
}

/// Holds the text only when it is the signed one.
#[derive(Debug, Serialize)]
struct Verdict {
    problem: Option<Problem>,
    checked: Option<Checked>,
}

fn sent_by(state: &PortabilityState, public_key: &str) -> Sender {
    if state.identity.public_key_b64() == public_key {
        return Sender::ThisDevice;
    }
    let peers = PeerRegistry::open(state.config.data_dir().join(PEERS_FILE)).list();
    let is_paired = peers.iter().any(|peer| {
        let key = peer.get("public_key").and_then(Value::as_str);
        key.is_some_and(|key| key.trim() == public_key)
    });
    if is_paired {
        Sender::PairedDevice
    } else {
        Sender::Unknown
    }
}

fn judge(state: &PortabilityState, share: Value) -> Verdict {
    let checked = serde_json::from_value::<Share>(share)
        .map_err(|_| Problem::NotAShare)
        .and_then(|share| share.check().map(|counts| (share, counts)));
    match checked {
        Err(problem) => Verdict {
            problem: Some(problem),
            checked: None,
        },
        Ok((share, counts)) => Verdict {
            problem: None,
            checked: Some(Checked {
                from: sent_by(state, &share.signer.public_key),
                fingerprint: share.signer.fingerprint,
                made_at: share.made_at,
                title: share.document.title,
                source_sha256: share.document.source_sha256,
                parts: share.document.parts,
                visible: counts.visible,
                hidden: counts.hidden,
                gaps: counts.gaps,
            }),
        },
    }
}

async fn check(
    State(state): State<PortabilityState>,
    headers: HeaderMap,
    asked: Body<Checking>,
) -> Result<Json<Verdict>, Response> {
    state.auth.require_user(&headers)?;
    let Checking { share } = body(asked)?;
    match tokio::task::spawn_blocking(move || judge(&state, share)).await {
        Ok(verdict) => Ok(Json(verdict)),
        Err(error) => Err(Refusal::failed(&error).into_response()),
    }
}

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::device_identity::DeviceIdentity;
use crate::device_identity::{decode_b64, fingerprint_of_raw, hex_sha256};
use axum::body::Bytes;
use axum::extract::{Path as AxumPath, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::Response;
use axum::routing::{get, post};
use axum::Router;
use ed25519_dalek::{Signature, Verifier, VerifyingKey};
use lattice_auth::AuthState;
use lattice_base::pyjson::OrderedMap;
use lattice_base::store::tables::state_files;
use lattice_base::store::RuntimeConfig;
use serde_json::{json, Value};

use lattice_auth::http_reply::{detail, json_ok, missing_fields, now_iso_utc, parse_json_object};

pub const MOUNTED: &[(&str, &str)] = &[
    ("GET", "/network/identity"),
    ("GET", "/network/peers"),
    ("POST", "/network/peers"),
    ("DELETE", "/network/peers/:peer_id"),
    ("POST", "/network/push/:peer_id"),
    ("POST", "/network/receive"),
];

const PEER_AUTH_WINDOW_SECONDS: u64 = 300;
const MAX_NONCE_BYTES: usize = 128;
const MAX_PEER_NONCES: usize = 1_024;
const MAX_GLOBAL_NONCES: usize = 16_384;
const HEADER_DEVICE: &str = "x-lattice-device";
const HEADER_TIMESTAMP: &str = "x-lattice-timestamp";
const HEADER_NONCE: &str = "x-lattice-nonce";
const HEADER_SIGNATURE: &str = "x-lattice-signature";

#[derive(Clone)]
pub struct NetworkState {
    pub auth: Arc<AuthState>,
    pub config: Arc<RuntimeConfig>,
    pub identity: Arc<DeviceIdentity>,
    pub peers: Arc<PeerRegistry>,
    pub graph: Option<lattice_graph_store::graph_write::GraphWriter>,
}

impl NetworkState {
    pub fn new(auth: Arc<AuthState>, config: RuntimeConfig) -> Self {
        let identity = Arc::new(DeviceIdentity::load_or_create(
            &config.state_file(state_files::DEVICE_IDENTITY),
        ));
        let peers = Arc::new(PeerRegistry::open(config.data_dir().join(PEERS_FILE)));
        Self {
            auth,
            config: Arc::new(config),
            identity,
            peers,
            graph: None,
        }
    }
}

pub fn router(state: NetworkState) -> Router {
    Router::new()
        .route("/network/identity", get(network_identity))
        .route("/network/peers", get(network_peers).post(network_pair))
        .route(
            "/network/peers/{peer_id}",
            axum::routing::delete(network_unpair),
        )
        .route("/network/push/{peer_id}", post(network_push))
        .route("/network/receive", post(network_receive))
        .with_state(state)
}

async fn network_identity(State(state): State<NetworkState>, headers: HeaderMap) -> Response {
    if let Err(refusal) = state.auth.require_user(&headers) {
        return refusal;
    }
    json_ok(state.identity.describe())
}

async fn network_peers(State(state): State<NetworkState>, headers: HeaderMap) -> Response {
    if let Err(refusal) = state.auth.require_admin(&headers) {
        return refusal;
    }
    let mut map = OrderedMap::new();
    let peers = match state.peers.list() {
        Ok(peers) => peers,
        Err(error) => return peer_storage_error(&error),
    };
    map.insert("peers", json!(peers));
    json_ok(map)
}

async fn network_pair(
    State(state): State<NetworkState>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    if let Err(refusal) = state.auth.require_admin(&headers) {
        return refusal;
    }
    let object = match parse_json_object(&body) {
        Ok(v) => v,
        Err(refusal) => return refusal,
    };
    let mut missing = Vec::new();
    if !object.contains_key("name") {
        missing.push("name");
    }
    if !object.contains_key("base_url") {
        missing.push("base_url");
    }
    if !object.contains_key("public_key") {
        missing.push("public_key");
    }
    if !missing.is_empty() {
        return missing_fields(&object, &missing);
    }
    let name = object.get("name").and_then(Value::as_str).unwrap_or("");
    let base_url = object.get("base_url").and_then(Value::as_str).unwrap_or("");
    let public_key = object
        .get("public_key")
        .and_then(Value::as_str)
        .unwrap_or("");
    match state.peers.add_peer(name, base_url, public_key) {
        Ok(peer) => {
            let mut map = OrderedMap::new();
            map.insert("status", json!("paired"));
            map.insert("peer", json!(peer));
            json_ok(map)
        }
        Err(PairError::Invalid(message)) => detail(StatusCode::BAD_REQUEST, &message),
        Err(PairError::Storage(error)) => peer_storage_error(&error),
    }
}

async fn network_unpair(
    State(state): State<NetworkState>,
    headers: HeaderMap,
    AxumPath(peer_id): AxumPath<String>,
) -> Response {
    if let Err(refusal) = state.auth.require_admin(&headers) {
        return refusal;
    }
    match state.peers.remove_peer(&peer_id) {
        Ok(Some(result)) => json_ok(result),
        Ok(None) => detail(StatusCode::NOT_FOUND, &format!("Unknown peer: {peer_id}")),
        Err(error) => {
            tracing::error!(%error,"peer removal failed");
            detail(
                StatusCode::INTERNAL_SERVER_ERROR,
                "Could not confirm removal. Treat the device as still paired.",
            )
        }
    }
}

async fn network_push(
    State(state): State<NetworkState>,
    headers: HeaderMap,
    AxumPath(peer_id): AxumPath<String>,
    body: Bytes,
) -> Response {
    if let Err(refusal) = state.auth.require_admin(&headers) {
        return refusal;
    }
    let _workspace = if body.is_empty() {
        None
    } else {
        parse_json_object(&body).ok().and_then(|o| {
            o.get("workspace_id")
                .and_then(Value::as_str)
                .map(str::to_string)
        })
    };
    match state.peers.get(&peer_id) {
        Ok(Some(_)) => {}
        Ok(None) => return detail(StatusCode::NOT_FOUND, &format!("Unknown peer: {peer_id}")),
        Err(error) => return peer_storage_error(&error),
    }
    detail(
        StatusCode::BAD_GATEWAY,
        "Push failed: peer exchange is not wired in this process",
    )
}

async fn network_receive(
    State(state): State<NetworkState>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    match state.peers.verify_peer_request(&headers, &body) {
        Ok(peer) => {
            let artifact: Value = match serde_json::from_slice(&body) {
                Ok(v) => v,
                Err(_) => return detail(StatusCode::BAD_REQUEST, "body is not a JSON bundle"),
            };
            let signer = artifact
                .get("signature")
                .and_then(|s| s.get("public_key"))
                .and_then(Value::as_str)
                .unwrap_or("");
            if signer != peer.get("public_key").and_then(Value::as_str).unwrap_or("") {
                return detail(
                    StatusCode::FORBIDDEN,
                    "bundle signer does not match the paired peer",
                );
            }
            if let Some(graph) = state.graph.clone() {
                let data = artifact.as_object().cloned().unwrap_or_default();
                let request = lattice_store_api::graph::ImportRequest {
                    data,
                    mode: "merge".into(),
                    dry_run: false,
                };
                match tokio::task::spawn_blocking(move || graph.import_graph_data(&request)).await {
                    Ok(Ok(outcome)) => {
                        let result = outcome.to_json();
                        let mut map = OrderedMap::new();
                        if let Some(obj) = result.as_object() {
                            for (k, v) in obj {
                                map.insert(k.clone(), v.clone());
                            }
                        }
                        map.insert(
                            "peer",
                            json!({
                                "id": peer.get("id"),
                                "name": peer.get("name"),
                                "fingerprint": peer.get("fingerprint"),
                            }),
                        );
                        json_ok(map)
                    }
                    Ok(Err(err)) => detail(StatusCode::BAD_GATEWAY, &err.to_string()),
                    Err(err) => detail(StatusCode::BAD_GATEWAY, &err.to_string()),
                }
            } else {
                detail(
                    StatusCode::BAD_REQUEST,
                    "Invalid Knowledge Graph export artifact.",
                )
            }
        }
        Err(message) => detail(StatusCode::FORBIDDEN, &message),
    }
}

pub const PEERS_FILE: &str = "brain_peers.json";

fn peer_storage_error(error: &std::io::Error) -> Response {
    tracing::error!(%error, "peer registry storage failed");
    detail(
        StatusCode::INTERNAL_SERVER_ERROR,
        "Could not access the paired device list.",
    )
}

#[derive(Debug)]
pub enum PairError {
    Invalid(String),
    Storage(std::io::Error),
}

pub struct PeerRegistry {
    changes: Mutex<()>,
    write: fn(&std::path::Path, &str) -> std::io::Result<()>,
    path: PathBuf,
    seen_nonces: Mutex<HashMap<(String, String), u64>>,
}

impl PeerRegistry {
    pub fn open(path: PathBuf) -> Self {
        Self {
            path,
            seen_nonces: Mutex::new(HashMap::new()),
            changes: Mutex::new(()),
            write: lattice_auth::atomic::try_write_text,
        }
    }

    pub fn list(&self) -> std::io::Result<Vec<OrderedMap>> {
        match lattice_vault::files::read_to_string(&self.path) {
            Ok(text) => Ok(serde_json::from_str(&text)?),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
            Err(error) => Err(error),
        }
    }

    fn save(&self, peers: &[OrderedMap]) -> std::io::Result<()> {
        (self.write)(&self.path, &serde_json::to_string_pretty(peers)?)
    }

    pub(crate) fn has_public_key(&self, key: &str) -> bool {
        self.list().is_ok_and(|peers| {
            peers.iter().any(|peer| {
                peer.get("public_key")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    == Some(key)
            })
        })
    }

    pub fn get(&self, peer_id: &str) -> std::io::Result<Option<OrderedMap>> {
        Ok(self
            .list()?
            .into_iter()
            .find(|p| p.get("id").and_then(Value::as_str) == Some(peer_id)))
    }

    pub fn add_peer(
        &self,
        name: &str,
        base_url: &str,
        public_key: &str,
    ) -> Result<OrderedMap, PairError> {
        let name = name.trim();
        let base_url = base_url.trim().trim_end_matches('/');
        let public_key = public_key.trim();
        if name.is_empty() || base_url.is_empty() || public_key.is_empty() {
            return Err(PairError::Invalid(
                "pairing requires name, base_url, and the peer's public key".into(),
            ));
        }
        if !(base_url.starts_with("http://") || base_url.starts_with("https://")) {
            return Err(PairError::Invalid("base_url must be an http(s) URL".into()));
        }
        let fingerprint = fingerprint_of(public_key).map_err(PairError::Invalid)?;
        let _guard = self
            .changes
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        let mut peers = self.list().map_err(PairError::Storage)?;
        if peers
            .iter()
            .any(|p| p.get("public_key").and_then(Value::as_str) == Some(public_key))
        {
            return Err(PairError::Invalid("this device is already paired".into()));
        }
        let mut peer = OrderedMap::new();
        peer.insert("id", json!(format!("peer-{}", hex_id(6))));
        peer.insert("name", json!(name));
        peer.insert("base_url", json!(base_url));
        peer.insert("public_key", json!(public_key));
        peer.insert("fingerprint", json!(fingerprint));
        peer.insert("added_at", json!(now_iso_utc()));
        peers.push(peer.clone());
        self.save(&peers).map_err(PairError::Storage)?;
        Ok(peer)
    }

    pub fn remove_peer(&self, peer_id: &str) -> std::io::Result<Option<OrderedMap>> {
        let _guard = self
            .changes
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        let mut peers = self.list()?;
        let before = peers.len();
        peers.retain(|p| p.get("id").and_then(Value::as_str) != Some(peer_id));
        if peers.len() == before {
            return Ok(None);
        }
        self.save(&peers)?;
        let mut map = OrderedMap::new();
        map.insert("status", json!("removed"));
        map.insert("peer_id", json!(peer_id));
        Ok(Some(map))
    }

    pub fn verify_peer_request(
        &self,
        headers: &HeaderMap,
        body: &[u8],
    ) -> Result<OrderedMap, String> {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        self.verify_peer_request_at(headers, body, now)
    }

    fn verify_peer_request_at(
        &self,
        headers: &HeaderMap,
        body: &[u8],
        now: u64,
    ) -> Result<OrderedMap, String> {
        let device = header(headers, HEADER_DEVICE);
        let timestamp = header(headers, HEADER_TIMESTAMP);
        let nonce = header(headers, HEADER_NONCE);
        let signature = header(headers, HEADER_SIGNATURE);
        if device.is_empty() || timestamp.is_empty() || nonce.is_empty() || signature.is_empty() {
            return Err("missing peer authentication headers".into());
        }
        if nonce.len() > MAX_NONCE_BYTES {
            return Err("peer nonce exceeds the size limit".into());
        }
        let peer = self
            .list()
            .map_err(|_| "Could not read paired devices".to_string())?
            .into_iter()
            .find(|p| p.get("public_key").and_then(Value::as_str) == Some(device))
            .ok_or_else(|| "device is not a paired peer".to_string())?;
        let ts: u64 = timestamp
            .parse()
            .map_err(|_| "invalid timestamp".to_string())?;
        let age = now.abs_diff(ts);
        if age > PEER_AUTH_WINDOW_SECONDS {
            return Err("request outside the freshness window".into());
        }
        let payload = signing_payload(body, timestamp, nonce);
        if !verify_signature(device, &payload, signature) {
            return Err("peer request signature invalid".into());
        }
        let mut seen = self.seen_nonces.lock().expect("nonce lock");
        seen.retain(|_, expiry| *expiry >= now);
        let key = (device.to_owned(), nonce.to_owned());
        if seen.contains_key(&key) {
            return Err("replayed nonce".into());
        }
        if seen.len() >= MAX_GLOBAL_NONCES
            || seen.keys().filter(|(peer, _)| peer == device).count() >= MAX_PEER_NONCES
        {
            return Err("peer replay cache capacity exceeded".into());
        }
        seen.insert(key, ts.saturating_add(PEER_AUTH_WINDOW_SECONDS));
        Ok(peer)
    }
}

fn header<'a>(headers: &'a HeaderMap, name: &str) -> &'a str {
    headers
        .get(name)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
}

fn signing_payload(body: &[u8], timestamp: &str, nonce: &str) -> Vec<u8> {
    let digest = hex_sha256(body);
    format!("{digest}|{timestamp}|{nonce}").into_bytes()
}

pub(crate) fn fingerprint_of(public_key_b64: &str) -> Result<String, String> {
    let raw = decode_b64(public_key_b64)
        .ok_or_else(|| "public_key is not a valid Ed25519 key: Invalid base64".to_string())?;
    if raw.len() != 32 {
        return Err(
            "public_key is not a valid Ed25519 key: An Ed25519 public key is 32 bytes long".into(),
        );
    }
    let mut arr = [0u8; 32];
    arr.copy_from_slice(&raw);
    VerifyingKey::from_bytes(&arr)
        .map_err(|exc| format!("public_key is not a valid Ed25519 key: {exc}"))?;
    Ok(fingerprint_of_raw(&raw))
}

pub(crate) fn verify_signature(public_key_b64: &str, payload: &[u8], signature_b64: &str) -> bool {
    let Ok(raw) = decode_b64(public_key_b64).ok_or(()).and_then(|b| {
        if b.len() != 32 {
            return Err(());
        }
        let mut arr = [0u8; 32];
        arr.copy_from_slice(&b);
        Ok(arr)
    }) else {
        return false;
    };
    let Ok(sig_raw) = decode_b64(signature_b64).ok_or(()).and_then(|b| {
        if b.len() != 64 {
            return Err(());
        }
        let mut arr = [0u8; 64];
        arr.copy_from_slice(&b);
        Ok(arr)
    }) else {
        return false;
    };
    let Ok(key) = VerifyingKey::from_bytes(&raw) else {
        return false;
    };
    let sig = Signature::from_bytes(&sig_raw);
    key.verify(payload, &sig).is_ok()
}

fn hex_id(nbytes: usize) -> String {
    let mut buf = vec![0u8; nbytes];
    let _ = getrandom::fill(&mut buf);
    lattice_base::runtime::hex_lower(&buf)
}

#[cfg(test)]
#[path = "network_tests.rs"]
mod network_tests;

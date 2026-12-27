use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::Arc;

use axum::http::{HeaderMap, StatusCode};
use axum::response::Response;
use lattice_auth::{AuthState, Identity, ScopeMode};
use lattice_base::pyjson::OrderedMap;
use lattice_base::store::CoreError;
use lattice_base::store::{RuntimeConfig, Store};
use lattice_base::zone::Zone;
use lattice_egress::text_models::TextModels;
use lattice_egress::worker::WorkerSeamClient;
use lattice_graph_store::graph_write::GraphWriter;

use crate::state::graph_native;
use crate::state::wsos;
use rusqlite::Connection;
use serde::Serialize;
use serde_json::Value;

pub const MAX_BODY_BYTES: usize = 4 * 1024 * 1024;

pub type NowFn = Arc<dyn Fn() -> String + Send + Sync>;

pub type UtcNowFn = Arc<dyn Fn() -> f64 + Send + Sync>;

fn default_brain_dir() -> PathBuf {
    for name in ["LATTICEAI_OBSIDIAN_VAULT_DIR", "LATTICEAI_BRAIN_DIR"] {
        if let Some(value) = std::env::var(name).ok().filter(|v| !v.is_empty()) {
            return PathBuf::from(value);
        }
    }
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_default()
        .join(".ltcai-brain")
}

#[derive(Clone)]
pub struct BrainState {
    auth: Arc<AuthState>,
    config: RuntimeConfig,
    store: Arc<Store>,
    graph: Option<GraphWriter>,
    seam: Option<WorkerSeamClient>,
    text_models: TextModels,
    enable_graph: bool,
    now: NowFn,
    zone: Zone,
    now_utc: UtcNowFn,
    active_model: Option<NowFn>,
    brain_dir: PathBuf,
    synthesis_pending: Arc<AtomicI64>,
    state_writer: Option<Arc<dyn crate::state::wsos::StateWriter>>,
}

impl std::fmt::Debug for BrainState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("BrainState")
            .field("data_dir", &self.config.data_dir())
            .field("enable_graph", &self.enable_graph)
            .field("seam", &self.seam.as_ref().map(WorkerSeamClient::origin))
            .finish()
    }
}

impl BrainState {
    pub fn new(auth: Arc<AuthState>, config: RuntimeConfig, store: Arc<Store>) -> Self {
        Self {
            auth,
            config,
            store,
            graph: None,
            seam: None,
            text_models: TextModels::none(),
            enable_graph: true,
            now: Arc::new(now_iso),
            zone: Zone::System,
            now_utc: Arc::new(now_utc_secs),
            active_model: None,
            brain_dir: default_brain_dir(),
            synthesis_pending: Arc::new(AtomicI64::new(0)),
            state_writer: None,
        }
    }

    pub fn with_state_writer(mut self, writer: Arc<dyn crate::state::wsos::StateWriter>) -> Self {
        self.state_writer = Some(writer);
        self
    }

    pub fn state_writer(&self) -> Option<&dyn crate::state::wsos::StateWriter> {
        self.state_writer.as_deref()
    }

    pub fn with_brain_dir(mut self, dir: impl Into<PathBuf>) -> Self {
        self.brain_dir = dir.into();
        self
    }

    pub fn with_synthesis_pending(self, pending: i64) -> Self {
        self.synthesis_pending.store(pending, Ordering::Relaxed);
        self
    }

    pub fn brain_dir(&self) -> &Path {
        &self.brain_dir
    }

    pub fn synthesis_trigger(&self) -> (i64, i64, i64) {
        let threshold = 25;
        let pending = self.synthesis_pending.load(Ordering::Relaxed);
        (threshold, pending, threshold - pending)
    }

    pub fn with_graph(mut self, graph: GraphWriter) -> Self {
        self.graph = Some(graph);
        self
    }

    pub fn with_seam(mut self, seam: WorkerSeamClient) -> Self {
        self.seam = Some(seam);
        self
    }

    pub fn graph(&self) -> Option<&GraphWriter> {
        self.graph.as_ref()
    }

    pub fn with_clock(mut self, now: NowFn) -> Self {
        self.now = now;
        self.zone = Zone::UTC;
        self
    }

    /// Sets where the person is, for "today" and the days they read.
    pub fn with_zone(mut self, zone: Zone) -> Self {
        self.zone = zone;
        self
    }

    pub fn zone(&self) -> Zone {
        self.zone
    }

    pub fn active_model(&self) -> String {
        self.active_model
            .as_ref()
            .map(|getter| getter())
            .unwrap_or_default()
    }

    pub fn now(&self) -> String {
        (self.now)()
    }

    pub fn with_utc_clock(mut self, now_utc: UtcNowFn) -> Self {
        self.now_utc = now_utc;
        self
    }

    pub fn now_utc(&self) -> f64 {
        (self.now_utc)()
    }

    pub fn data_dir(&self) -> &Path {
        self.config.data_dir()
    }

    pub fn graph_enabled(&self) -> bool {
        self.enable_graph
    }

    pub fn auth(&self) -> &Arc<AuthState> {
        &self.auth
    }

    pub fn store(&self) -> &Arc<Store> {
        &self.store
    }

    pub fn seam(&self) -> Option<&WorkerSeamClient> {
        self.seam.as_ref()
    }

    pub fn with_text_models(mut self, models: TextModels) -> Self {
        self.text_models = models;
        self
    }

    pub fn text_models(&self) -> &TextModels {
        &self.text_models
    }

    pub fn require_user(&self, headers: &HeaderMap) -> Result<Identity, Response> {
        self.auth.require_user(headers)
    }

    pub fn gate_read(
        &self,
        headers: &HeaderMap,
        query: Option<&str>,
        user: &str,
    ) -> Result<Option<String>, Response> {
        self.gate(headers, query, user, ScopeMode::Read)
    }

    pub fn gate_write(
        &self,
        headers: &HeaderMap,
        query: Option<&str>,
        user: &str,
    ) -> Result<Option<String>, Response> {
        self.gate(headers, query, user, ScopeMode::Write)
    }

    fn gate(
        &self,
        headers: &HeaderMap,
        query: Option<&str>,
        user: &str,
        mode: ScopeMode,
    ) -> Result<Option<String>, Response> {
        let resolver = wsos::Resolver::new(&self.store, self.data_dir(), self.account(user));
        lattice_auth::resolve_workspace_scope(
            headers,
            query,
            None,
            user,
            Some(&resolver),
            mode,
            false,
        )
    }

    fn account(&self, user: &str) -> Option<String> {
        self.auth.users().load().user_id_for_email(Some(user))
    }

    pub fn graph_viewer(&self, user: &str) -> Option<String> {
        self.auth.graph_viewer(user)
    }

    pub fn scoped_workspace(
        &self,
        workspace_id: Option<&str>,
        user: &str,
    ) -> Option<BTreeSet<String>> {
        let viewer = self.graph_viewer(user);
        match workspace_id.filter(|id| !id.is_empty()) {
            Some(id) => lattice_graph_store::workspace_scope(Some(id), viewer.as_deref()),
            None => viewer.and_then(|v| self.allowed_workspaces(&v)),
        }
    }

    pub fn allowed_workspaces(&self, user: &str) -> Option<BTreeSet<String>> {
        let state = wsos::load(&self.store, self.data_dir());
        let identity = self.account(user);
        let mut allowed = BTreeSet::new();
        for id in wsos::workspace_ids(&state) {
            if wsos::has_permission(&state, &id, identity.as_deref(), "read") {
                allowed.insert(id);
            }
        }
        if allowed.is_empty() && identity.is_none() {
            return None;
        }
        Some(lattice_graph_store::with_viewer(
            allowed,
            self.graph_viewer(user).as_deref(),
        ))
    }

    pub async fn read<T, F>(&self, work: F) -> Result<T, Response>
    where
        T: Send + 'static,
        F: FnOnce(&Connection) -> Result<T, CoreError> + Send + 'static,
    {
        self.store.read(work).await.map_err(store_failed)
    }

    pub async fn mutate(&self, op: &str, args: Value) -> Result<Value, Response> {
        self.mutate_detailed(op, args)
            .await
            .map_err(SeamRefusal::into_response)
    }

    pub async fn mutate_detailed(&self, op: &str, args: Value) -> Result<Value, SeamRefusal> {
        let Some(graph) = self.graph.clone() else {
            return Err(SeamRefusal {
                status: 503,
                detail: WRITE_ENGINE_UNCONFIGURED.to_string(),
            });
        };
        if graph_native::is_writer_op(op) {
            let op = op.to_string();
            return tokio::task::spawn_blocking(move || graph_native::dispatch(&graph, &op, &args))
                .await
                .map_err(|error| SeamRefusal {
                    status: 500,
                    detail: error.to_string(),
                })?
                .map_err(|error| SeamRefusal {
                    status: graph_native::status_for(&error),
                    detail: error.to_string(),
                });
        }
        Err(SeamRefusal {
            status: 400,
            detail: format!("unknown graph mutation op: {op}"),
        })
    }
}

pub const WRITE_ENGINE_UNCONFIGURED: &str =
    "the knowledge-graph write engine is not configured on this host";

#[derive(Debug, Clone)]
pub struct SeamRefusal {
    pub status: u16,
    pub detail: String,
}

impl SeamRefusal {
    pub fn into_response(self) -> Response {
        detail_response(self.status, &self.detail)
    }
}

pub fn now_iso() -> String {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64;
    local_iso(secs).unwrap_or_else(|| "1970-01-01T00:00:00".to_string())
}

pub fn now_utc_secs() -> f64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|value| value.as_secs_f64())
        .unwrap_or_default()
}

fn local_iso(utc_secs: i64) -> Option<String> {
    lattice_graph_store::graph_write::clock::local_iso_for(utc_secs)
}

pub fn lang_of(headers: &HeaderMap) -> &'static str {
    lattice_base::messages::resolve_language_from_headers(
        headers
            .iter()
            .filter_map(|(k, v)| v.to_str().ok().map(|v| (k.as_str(), v))),
    )
}

pub fn ok_json<T: Serialize>(body: &T) -> Response {
    match serde_json::to_string(body) {
        Ok(text) => lattice_auth::response::json_response(StatusCode::OK, &text, None),
        Err(error) => detail_response(500, &format!("could not render the answer: {error}")),
    }
}

pub fn detail_response(status: u16, detail: &str) -> Response {
    let mut body = OrderedMap::new();
    body.insert("detail", Value::String(detail.to_string()));
    let text = serde_json::to_string(&body).unwrap_or_else(|_| "{\"detail\":\"\"}".to_string());
    lattice_auth::response::json_response(status_of(status), &text, None)
}

pub fn message_response(status: u16, id: &str, lang: &str, args: &[(&str, &str)]) -> Response {
    detail_response(status, &lattice_base::messages::text(id, lang, args))
}

pub fn validation_response(kind: &str, loc: Value, msg: &str, input: Value) -> Response {
    let mut entry = OrderedMap::new();
    entry.insert("type", Value::String(kind.to_string()));
    entry.insert("loc", loc);
    entry.insert("msg", Value::String(msg.to_string()));
    entry.insert("input", input);
    let mut body = OrderedMap::new();
    body.insert("detail", serde_json::json!([entry]));
    let text = serde_json::to_string(&body).unwrap_or_default();
    lattice_auth::response::json_response(StatusCode::UNPROCESSABLE_ENTITY, &text, None)
}

pub fn missing_query(field: &str) -> Response {
    validation_response(
        "missing",
        serde_json::json!(["query", field]),
        "Field required",
        Value::Null,
    )
}

pub fn missing_body(field: &str, input: &Value) -> Response {
    validation_response(
        "missing",
        serde_json::json!(["body", field]),
        "Field required",
        input.clone(),
    )
}

fn store_failed(error: CoreError) -> Response {
    detail_response(500, &format!("knowledge store read failed: {error}"))
}

fn status_of(status: u16) -> StatusCode {
    StatusCode::from_u16(status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR)
}

#[path = "request_parse.rs"]
mod request_parse;
pub use request_parse::*;

pub const SORT_BY_EXPECTED: &str = "'relevance', 'newest' or 'auto'";

pub fn literal_error(
    source: &str,
    name: &str,
    expected: &str,
    input: &str,
) -> axum::response::Response {
    let mut entry = lattice_base::pyjson::OrderedMap::new();
    entry.insert("type", serde_json::json!("literal_error"));
    entry.insert("loc", serde_json::json!([source, name]));
    entry.insert(
        "msg",
        serde_json::json!(format!("Input should be {expected}")),
    );
    entry.insert("input", serde_json::json!(input));
    entry.insert("ctx", serde_json::json!({ "expected": expected }));
    let rendered = serde_json::to_string(&entry).unwrap_or_default();
    lattice_auth::response::json_response(
        axum::http::StatusCode::UNPROCESSABLE_ENTITY,
        &format!("{{\"detail\":[{rendered}]}}"),
        None,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_language_comes_off_the_headers_the_catalog_names() {
        let mut headers = HeaderMap::new();
        assert_eq!(lang_of(&headers), "ko");
        headers.insert("x-lattice-language", "en".parse().expect("header"));
        assert_eq!(lang_of(&headers), "en");
    }
}

use std::collections::BTreeSet;
use std::sync::Arc;

use axum::http::HeaderMap;
use axum::response::Response;
use lattice_auth::{AuthState, Identity};
use lattice_base::store::{RuntimeConfig, Store};
use lattice_egress::text_models::TextModels;
use lattice_egress::worker::WorkerSeamClient;
use lattice_graph_store::graph_write::GraphWriter;

use lattice_search::service::Scope;

pub const MOUNTED: &[(&str, &str)] = &[
    ("GET", "/api/embeddings/status"),
    ("POST", "/api/search/global"),
    ("GET", "/api/graph"),
    ("GET", "/api/graph/node"),
    ("POST", "/api/graph/node"),
    ("GET", "/api/graph/relationship"),
    ("POST", "/api/graph/relationship"),
    ("POST", "/api/search/graph"),
    ("GET", "/api/search/hybrid"),
    ("POST", "/api/search/hybrid"),
    ("GET", "/api/search/image-query"),
    ("GET", "/api/search/keyword"),
    ("POST", "/api/search/keyword"),
    ("GET", "/api/search/vector"),
    ("POST", "/api/search/vector"),
];

pub const GRAPH_DISABLED_DETAIL: &str =
    "지식 그래프가 비활성화되어 있습니다. LATTICEAI_ENABLE_GRAPH=true 설정 후 다시 시도해 주세요.";

pub const IMAGE_FUSION_UNAVAILABLE: &str = "no shared-space vision model is configured, so a typed question cannot be scored against image vectors; pictures are still found through their OCR text and captions";
pub const IMAGE_FUSION_DISABLED: &str = "automatic image fusion is off for this install (LATTICEAI_TEXT_IMAGE_FUSION); the caller may still supply an image vector";
pub const TEXT_IMAGE_FUSION_ENV: &str = "LATTICEAI_TEXT_IMAGE_FUSION";
pub const DEFAULT_IMAGE_FUSION_WEIGHT: f64 = 0.5;
pub const IMAGE_FUSION_GATE_DETAIL: &str = "Typed questions can also be scored against the image index when a shared-space vision model is configured.";

pub trait AllowedScopes: Send + Sync {
    fn allowed_scopes(&self, user: &str) -> BTreeSet<String>;
}

#[derive(Clone)]
pub struct RetrievalApiState {
    auth: Arc<AuthState>,
    store: Option<Arc<Store>>,
    config: RuntimeConfig,
    graph: Option<GraphWriter>,
    seam: Option<WorkerSeamClient>,
    text_models: TextModels,
    scopes: Option<Arc<dyn AllowedScopes>>,
    pub(crate) collection_runs: Arc<crate::collections_api::CompletedRuns>,
    pub(crate) graph_layout: Arc<lattice_search::graph_layout::LayoutCache>,
    pub(crate) spatial_graphs: Arc<crate::knowledge_graph_api::SpatialCache>,
}

impl std::fmt::Debug for RetrievalApiState {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("RetrievalApiState")
            .field("graph_enabled", &self.store.is_some())
            .field("seam", &self.seam.as_ref().map(WorkerSeamClient::origin))
            .field("scoped", &self.scopes.is_some())
            .finish()
    }
}

impl RetrievalApiState {
    pub fn new(auth: Arc<AuthState>, store: Option<Arc<Store>>, config: RuntimeConfig) -> Self {
        Self {
            auth,
            store,
            config,
            graph: None,
            seam: None,
            text_models: TextModels::none(),
            scopes: None,
            graph_layout: Arc::default(),
            spatial_graphs: Arc::default(),
            collection_runs: Arc::default(),
        }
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

    pub fn with_scopes(mut self, scopes: Arc<dyn AllowedScopes>) -> Self {
        self.scopes = Some(scopes);
        self
    }

    pub fn auth(&self) -> &Arc<AuthState> {
        &self.auth
    }

    pub fn config(&self) -> &RuntimeConfig {
        &self.config
    }

    pub fn require_graph(&self) -> Result<&Arc<Store>, Response> {
        self.store.as_ref().ok_or_else(graph_disabled)
    }

    pub fn scope_for(&self, identity: &Identity) -> Scope {
        Scope {
            allowed_workspaces: self.allowed_workspaces(identity),
            include_legacy_global: false,
        }
    }

    /// What `email` may read in one workspace, or nothing when that person has no access to it.
    pub fn scope_in(&self, email: &str, workspace: &str) -> Option<Scope> {
        if lattice_graph_store::viewer_scope::is_viewer_entry(workspace) {
            return None;
        }
        let viewer = self.auth.graph_viewer(email);
        let all = viewer.as_ref().and_then(|viewer| {
            let resolver = self.scopes.as_ref()?;
            Some(resolver.allowed_scopes(viewer))
        });
        if all.is_some_and(|all| !all.contains(workspace)) {
            return None;
        }
        Some(Scope {
            allowed_workspaces: lattice_graph_store::workspace_scope(
                Some(workspace),
                viewer.as_deref(),
            ),
            include_legacy_global: false,
        })
    }

    pub(crate) fn collection_scope(&self, identity: &Identity) -> Scope {
        let allowed_workspaces = lattice_graph_store::viewer_scope::normalize_viewer(
            &identity.email,
        )
        .and_then(|viewer| {
            self.scopes.as_ref().map(|resolver| {
                lattice_graph_store::with_viewer(resolver.allowed_scopes(&viewer), Some(&viewer))
            })
        });
        Scope {
            allowed_workspaces,
            include_legacy_global: false,
        }
    }

    pub fn allowed_workspaces(&self, identity: &Identity) -> Option<BTreeSet<String>> {
        let viewer = self.auth.graph_viewer(&identity.email)?;
        self.scopes.as_ref().map(|resolver| {
            lattice_graph_store::with_viewer(resolver.allowed_scopes(&viewer), Some(&viewer))
        })
    }

    pub fn guard(&self, headers: &HeaderMap) -> Result<(Identity, Scope), Response> {
        let identity = self.auth.require_user(headers)?;
        let scope = self.scope_for(&identity);
        Ok((identity, scope))
    }

    pub fn spatial_scope(
        &self,
        headers: &HeaderMap,
        query: Option<&str>,
        requested: Option<&str>,
    ) -> Result<(Identity, Scope, Option<String>), Response> {
        let (identity, mut scope) = self.guard(headers)?;
        let workspace = lattice_auth::requested_workspace(headers, query, requested)?;
        if let Some(id) = workspace.as_deref() {
            if lattice_graph_store::viewer_scope::is_viewer_entry(id)
                || scope
                    .allowed_workspaces
                    .as_ref()
                    .is_some_and(|set| !set.contains(id))
            {
                return Err(axum::response::IntoResponse::into_response(
                    axum::http::StatusCode::FORBIDDEN,
                ));
            }
            scope.allowed_workspaces = lattice_graph_store::workspace_scope(
                Some(id),
                lattice_graph_store::viewer_scope::scope_viewer(scope.allowed_workspaces.as_ref()),
            );
        }
        Ok((identity, scope, workspace))
    }

    pub fn guard_admin(&self, headers: &HeaderMap) -> Result<Identity, Response> {
        self.auth.require_admin(headers)
    }
}

pub mod embeddings_status;
pub(crate) mod global;
pub(crate) mod graph;
pub(crate) mod hybrid;
pub(crate) mod kit;
pub(crate) mod temporal_params;

pub use kit::{
    detail, engine_error, graph_disabled, http_error, http_error_with, language, literal_error, ok,
    optional, required, FieldSpec, Kind, Model, Query,
};

#[cfg(test)]
use graph::{image_report, RELATIONSHIP_REQUEST};
#[cfg(test)]
use hybrid::{pinned_weights, HYBRID_REQUEST, SEARCH_REQUEST};

pub(crate) mod handlers {
    pub(crate) use super::hybrid::{hybrid_report, HybridRequest};
}

use axum::routing::{get, post};
use axum::Router;
use graph::*;
use hybrid::*;
use lattice_base::store::CoreError;

pub fn router(state: Arc<RetrievalApiState>) -> Router {
    Router::new()
        .route(
            "/api/embeddings/status",
            get(embeddings_status::embeddings_status),
        )
        .route("/api/search/hybrid", get(hybrid_get).post(hybrid_post))
        .route("/api/search/keyword", get(keyword_get).post(keyword_post))
        .route("/api/search/vector", get(vector_get).post(vector_post))
        .route("/api/search/graph", post(graph_search_post))
        .route("/api/search/global", post(global::global_post))
        .route("/api/search/image-query", get(image_query))
        .route("/api/graph", get(graph_view))
        .route("/api/graph/node", get(node_get).post(node_post))
        .route(
            "/api/graph/relationship",
            get(relationship_get).post(relationship_post),
        )
        .with_state(state)
}

async fn run<T, F>(state: &RetrievalApiState, work: F) -> Result<T, Response>
where
    T: Send + 'static,
    F: FnOnce(&rusqlite::Connection) -> Result<T, CoreError> + Send + 'static,
{
    let store = state.require_graph()?;
    store.read(work).await.map_err(engine_error)
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::StatusCode;
    use axum::response::Response;
    use lattice_base::store::CoreError;
    use serde_json::json;

    fn body_of(response: Response) -> String {
        let (_, body) = response.into_parts();
        tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap()
            .block_on(async move {
                String::from_utf8(axum::body::to_bytes(body, 1 << 20).await.unwrap().to_vec())
                    .unwrap()
            })
    }

    #[test]
    fn the_route_table_has_no_duplicates() {
        let mut seen: Vec<(&str, &str)> = MOUNTED.to_vec();
        seen.sort_unstable();
        let before = seen.len();
        seen.dedup();
        assert_eq!(before, seen.len(), "a (method, path) is mounted twice");
        assert_eq!(MOUNTED.len(), 15);
    }

    #[test]
    fn a_missing_query_parameter_is_fastapis_422() {
        let query = Query::parse(Some("limit=5"));
        let refusal = query.require_str("q").unwrap_err();
        assert_eq!(refusal.status(), StatusCode::UNPROCESSABLE_ENTITY);
        assert_eq!(
            body_of(refusal),
            r#"{"detail":[{"type":"missing","loc":["query","q"],"msg":"Field required","input":null}]}"#
        );
    }

    #[test]
    fn query_values_are_percent_decoded_and_last_wins() {
        let query = Query::parse(Some("q=%ED%9A%8C%EC%9D%98%EB%A1%9D&q=second&limit=+7"));
        assert_eq!(query.raw("q"), Some("second"));
        assert_eq!(query.int_or("limit", 30).unwrap(), 7);
        let korean = Query::parse(Some("q=%ED%9A%8C%EC%9D%98%EB%A1%9D"));
        assert_eq!(korean.raw("q"), Some("회의록"));
        assert_eq!(Query::parse(Some("q=100%")).raw("q"), Some("100%"));
    }

    #[test]
    fn bool_parsing_follows_pydantics_vocabulary() {
        let query = Query::parse(Some("a=True&b=off&c=maybe"));
        assert!(query.bool_or("a", false).unwrap());
        assert!(!query.bool_or("b", true).unwrap());
        assert!(query.bool_or("missing", true).unwrap());
        let refusal = query.bool_or("c", false).unwrap_err();
        assert_eq!(refusal.status(), StatusCode::UNPROCESSABLE_ENTITY);
        assert!(body_of(refusal).contains("bool_parsing"));
    }

    #[test]
    fn int_and_float_parsing_report_the_raw_input() {
        let query = Query::parse(Some("limit=x&min_score=y"));
        assert!(body_of(query.int_or("limit", 30).unwrap_err()).contains(r#""input":"x""#));
        assert!(body_of(query.float_or("min_score", 0.0).unwrap_err()).contains("float_parsing"));
    }

    #[test]
    fn a_missing_body_field_reports_the_whole_body_as_input() {
        let refusal = Model::parse(br#"{"limit": 5}"#, SEARCH_REQUEST).unwrap_err();
        assert_eq!(
            body_of(refusal),
            r#"{"detail":[{"type":"missing","loc":["body","query"],"msg":"Field required","input":{"limit":5}}]}"#
        );
    }

    #[test]
    fn an_empty_body_is_an_empty_object() {
        let model = Model::parse(b"", RELATIONSHIP_REQUEST).unwrap();
        assert_eq!(model.str("query"), "");
        assert_eq!(model.int("limit", 30), 30);
    }

    #[test]
    fn a_blank_required_string_is_string_too_short() {
        let refusal = Model::parse(br#"{"query": ""}"#, SEARCH_REQUEST).unwrap_err();
        let body = body_of(refusal);
        assert!(body.contains("string_too_short"), "{body}");
        assert!(body.contains(r#""min_length":1"#), "{body}");
    }

    #[test]
    fn body_types_coerce_the_way_pydantic_does() {
        let model = Model::parse(
            br#"{"query":"x","limit":"5","min_score":1,"weights":{"keyword":1.0}}"#,
            &[
                required("query", Kind::Str(1)),
                optional("limit", Kind::Int),
                optional("min_score", Kind::Float),
                optional("weights", Kind::Object),
            ],
        )
        .unwrap();
        assert_eq!(model.int("limit", 0), 5);
        assert_eq!(model.float("min_score", 0.0), 1.0);
        assert!(model.get("weights").unwrap().is_object());
        let refusal = Model::parse(br#"{"query":"x","limit":[1]}"#, SEARCH_REQUEST);
        assert!(body_of(refusal.unwrap_err()).contains("int_type"));
    }

    #[test]
    fn a_non_object_body_refuses_the_way_pydantic_does() {
        let refusal = Model::parse(b"[1,2]", SEARCH_REQUEST).unwrap_err();
        assert!(body_of(refusal).contains("model_attributes_type"));
        let broken = Model::parse(b"{nope", SEARCH_REQUEST).unwrap_err();
        assert!(body_of(broken).contains("json_invalid"));
    }

    #[test]
    fn an_explicit_null_optional_stays_absent() {
        let model = Model::parse(br#"{"query":"x","weights":null}"#, HYBRID_REQUEST).unwrap();
        assert!(model.get("weights").is_none());
        assert_eq!(pinned_weights(model.get("weights")).len(), 3);
    }

    #[test]
    fn pinned_weights_default_when_the_caller_sent_nothing_usable() {
        let defaults = pinned_weights(None);
        assert_eq!(defaults["keyword"], json!(0.35));
        assert_eq!(defaults["vector"], json!(0.40));
        assert_eq!(defaults["graph"], json!(0.25));
        assert_eq!(pinned_weights(Some(&json!({}))).len(), 3);
        let pinned = pinned_weights(Some(&json!({"keyword": 0.5})));
        assert_eq!(pinned.len(), 1);
    }

    #[test]
    fn the_graph_disabled_refusal_is_pythons_literal() {
        let refusal = graph_disabled();
        assert_eq!(refusal.status(), StatusCode::NOT_FOUND);
        let body = body_of(refusal);
        assert!(body.contains("LATTICEAI_ENABLE_GRAPH=true"), "{body}");
    }

    #[test]
    fn an_engine_value_error_is_a_404_carrying_its_message() {
        let refusal = engine_error(CoreError::InvalidRequest(
            "graph node not found: x".to_string(),
        ));
        assert_eq!(refusal.status(), StatusCode::NOT_FOUND);
        assert_eq!(body_of(refusal), r#"{"detail":"graph node not found: x"}"#);
        let failure = engine_error(CoreError::DimensionMismatch { left: 1, right: 2 });
        assert_eq!(failure.status(), StatusCode::INTERNAL_SERVER_ERROR);
    }

    #[test]
    fn the_image_report_names_the_reason_it_could_not_run() {
        let report = image_report();
        assert_eq!(report["requested"], json!(true));
        assert_eq!(report["applied"], json!(false));
        assert_eq!(report["weight"], json!(0.5));
        assert!(report["detail"]
            .as_str()
            .unwrap()
            .contains("LATTICEAI_TEXT_IMAGE_FUSION"));
    }
}

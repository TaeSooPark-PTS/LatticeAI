mod preparation;
use preparation::{prepare_model, prepare_model_stream};
mod generation;
use generation::{agent_llm, person_of, worker_llm_stream};
mod in_process;
pub use in_process::RuntimeRoutes;
mod perception;
use perception::{worker_asr, worker_extract, worker_parse};
use std::collections::HashMap;
use std::convert::Infallible;
use std::path::PathBuf;
use std::sync::Arc;

use axum::body::Body;
use axum::extract::rejection::JsonRejection;
use axum::extract::{Path as AxumPath, Query, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, post};
use axum::{Json, Router};
use base64::Engine as _;
use lattice_auth::{AuthState, Identity};
use lattice_backends::pdf::PdfiumParser;
use lattice_backends::runtime::discovery::DiscoverySettingsPatch;
use lattice_backends::runtime::fit_api::FitApiRequest;
use lattice_backends::runtime::load::LoadRequest;
use lattice_backends::runtime::mlx::{MlxClient, OriginProbe, WORKER_TOKEN_ENV};
use lattice_backends::runtime::progress::ProgressSink;
use lattice_backends::runtime::servers::HostFacts;
use lattice_backends::runtime::{
    Generation, ModelRuntime, ReadyProbe, RuntimeConfig, RuntimeError, SharedEnv,
};
use lattice_backends::speech::{selected_whisper_model, whisper_dir, WhisperTranscriber};
use lattice_base::resource::tenants;
use lattice_harness_api::perception::{
    DocumentParseOptions, DocumentParseRequest, DocumentParser, Transcriber, TranscriptionRequest,
};
use lattice_knowledge::extract::llm::{llm_extract, CompletionFuture, LlmCompleter};
use lattice_knowledge::extract::ExtractKind;
use serde::Deserialize;
use serde_json::{json, Value};

use crate::VERSION;

pub const MOUNTED: &[(&str, &str)] = &[
    ("GET", "/health"),
    ("GET", "/models"),
    ("POST", "/models/load"),
    ("POST", "/models/fit"),
    ("POST", "/models/unload"),
    ("DELETE", "/models/unload/*model_id"),
    ("POST", "/models/local/rescan"),
    ("GET", "/models/local/settings"),
    ("POST", "/models/local/settings"),
    ("POST", "/engines/prepare-model"),
    ("POST", "/engines/prepare-model/stream"),
    ("POST", "/agent/llm"),
    ("POST", "/worker/llm/stream"),
    ("GET", "/worker/sysinfo"),
    ("POST", "/worker/asr"),
    ("POST", "/worker/extract"),
    ("POST", "/worker/parse"),
];

pub struct NativeRuntime {
    pub auth: Arc<AuthState>,
    pub models: Arc<ModelRuntime>,
    pub whisper: Arc<WhisperTranscriber>,
    pub pdfium: Arc<PdfiumParser>,
}

impl NativeRuntime {
    pub fn new(
        auth: Arc<AuthState>,
        data_dir: PathBuf,
        client: lattice_egress::Client,
        mlx_origin: OriginProbe,
        mlx_ready: ReadyProbe,
    ) -> Self {
        Self::with_worker_token(auth, data_dir, client, mlx_origin, mlx_ready, None)
    }

    pub fn with_worker_token(
        auth: Arc<AuthState>,
        data_dir: PathBuf,
        client: lattice_egress::Client,
        mlx_origin: OriginProbe,
        mlx_ready: ReadyProbe,
        worker_token: Option<Arc<str>>,
    ) -> Self {
        let scratch_dir = data_dir.join("scratch");
        let whisper_model =
            selected_whisper_model(std::env::var("LATTICEAI_WHISPER_MODEL").ok().as_deref());
        let whisper = Arc::new(WhisperTranscriber::new(
            whisper_model,
            &whisper_dir(&data_dir),
        ));
        let pdfium = Arc::new(PdfiumParser::new(&data_dir.join("pdfium")));
        let capability_dir = data_dir.clone();
        let home = std::env::var_os("HOME")
            .map(PathBuf::from)
            .filter(|path| !path.as_os_str().is_empty())
            .unwrap_or(data_dir);
        let env: SharedEnv = Arc::new(|name| std::env::var(name).ok());
        let ram_bytes =
            Some(crate::worker_gateway::settings::physical_memory_mb().saturating_mul(1024 * 1024));
        let host = HostFacts::current(ram_bytes);
        let token: Arc<str> = worker_token
            .unwrap_or_else(|| std::env::var(WORKER_TOKEN_ENV).unwrap_or_default().into());
        let mlx = MlxClient::new(client.clone(), mlx_origin, token);
        let models = Arc::new(ModelRuntime::new(
            RuntimeConfig {
                home,
                scratch_dir,
                env,
                host,
                mlx_ready,
                user_keys: None,
            },
            client,
            mlx,
        ));
        if crate::worker_gateway::settings::flag_from_env() {
            install_runtime_gateway_with_data_dir(&models, Some(&capability_dir));
        }
        Self {
            auth,
            models,
            whisper,
            pdfium,
        }
    }
}

pub fn install_runtime_gateway_with_data_dir(
    models: &Arc<ModelRuntime>,
    data_dir: Option<&std::path::Path>,
) -> bool {
    use lattice_backends::runtime::delegate::{RuntimeModelBackend, RuntimeRouter};
    use lattice_harness::capability_store::CapabilityStore;
    use lattice_harness::model_gateway::{GatewayMetadata, InferenceGateway, MetadataProvider};
    use lattice_harness::reasoning::ReasoningPlanner;
    use lattice_harness::template::derive_stop_strings;
    use lattice_harness_api::model::{ModelBackend, ModelRouter};

    let backend: Arc<dyn ModelBackend> = Arc::new(RuntimeModelBackend::new(Arc::downgrade(models)));
    let router: Arc<dyn ModelRouter> = Arc::new(RuntimeRouter::new(backend));
    let weak = Arc::downgrade(models);
    let capability_store = data_dir.map(|dir| Arc::new(CapabilityStore::new(dir)));
    let provider: MetadataProvider = Arc::new(move |model_id| {
        let loaded = weak
            .upgrade()
            .and_then(|runtime| runtime.model_metadata(model_id.as_str()));
        let profile = capability_store
            .as_ref()
            .and_then(|store| store.get_by_model(model_id.as_str()).ok().flatten());
        if loaded.is_none() && profile.is_none() {
            return None;
        }
        let thinking_delimiters = loaded
            .as_ref()
            .and_then(|m| m.chat_template.as_deref())
            .and_then(ReasoningPlanner::detect_from_template);
        let derived_stop_strings = loaded
            .as_ref()
            .and_then(|m| m.chat_template.as_deref())
            .map(derive_stop_strings)
            .unwrap_or_default();
        let recommended_sampling = loaded
            .as_ref()
            .and_then(|m| m.recommended_sampling.clone())
            .or_else(|| {
                profile
                    .as_ref()
                    .and_then(|p| p.recommended_sampling.clone())
            });
        Some(GatewayMetadata {
            model_digest: loaded.map(|m| m.model_digest).unwrap_or_default(),
            plan_hash: profile
                .as_ref()
                .map(|p| p.plan_hash.clone())
                .unwrap_or_default(),
            recommended_sampling,
            estimated_decode_tps: profile.and_then(|p| p.measured_decode_tps),
            thinking_delimiters,
            derived_stop_strings,
            ..GatewayMetadata::default()
        })
    });
    models.install_inference(Arc::new(
        InferenceGateway::new(router).with_metadata_provider(provider),
    ))
}

struct ModelCompleter(Arc<ModelRuntime>);

impl ModelCompleter {
    fn model_id(&self) -> Option<String> {
        if !lattice_backends::runtime::lattice_extraction_enabled(self.0.env()) {
            return None;
        }
        self.0.model_on_this_device()
    }
}

impl LlmCompleter for ModelCompleter {
    fn ready(&self) -> bool {
        self.model_id().is_some()
    }

    fn complete<'a>(
        &'a self,
        prompt: String,
        max_tokens: u32,
        temperature: f32,
    ) -> CompletionFuture<'a> {
        Box::pin(async move {
            let mut request = Generation::chat(prompt);
            request.model_id = Some(self.model_id().ok_or("no local model for extraction")?);
            request.max_tokens = max_tokens;
            request.temperature = f64::from(temperature);
            request.cite_sources = false;
            request.document = true;
            self.0
                .generate_checked(&request, None, true)
                .await
                .map_err(|error| error.message())
        })
    }
}

pub fn router(state: Arc<NativeRuntime>) -> Router {
    Router::new()
        .route("/health", get(health))
        .route("/models", get(list_models))
        .route("/models/load", post(load_model))
        .route("/models/fit", post(fit_model))
        .route("/models/unload", post(unload_model_body))
        .route("/models/unload/{*model_id}", delete(unload_model))
        .route("/models/local/rescan", post(rescan_local_models))
        .route(
            "/models/local/settings",
            get(get_local_settings).post(update_local_settings),
        )
        .route("/engines/prepare-model", post(prepare_model))
        .route("/engines/prepare-model/stream", post(prepare_model_stream))
        .route("/agent/llm", post(agent_llm))
        .route("/worker/llm/stream", post(worker_llm_stream))
        .route("/worker/sysinfo", get(worker_sysinfo))
        .route("/worker/asr", post(worker_asr))
        .route("/worker/extract", post(worker_extract))
        .route("/worker/parse", post(worker_parse))
        .with_state(state)
}

fn runtime_error_response(error: &RuntimeError) -> Response {
    let status = StatusCode::from_u16(error.status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
    (status, Json(json!({"detail": error.detail}))).into_response()
}

fn require_model_admin(
    state: &NativeRuntime,
    headers: &HeaderMap,
    claimed: Option<&str>,
) -> Result<Option<String>, Box<Response>> {
    let identity = state.auth.require_user(headers).map_err(Box::new)?;
    let user = identity.email;
    if state.auth.config().require_auth {
        if let Some(email) = claimed.map(str::trim).filter(|email| !email.is_empty()) {
            if !email.eq_ignore_ascii_case(&user) {
                return Err(Box::new(
                    (
                        StatusCode::FORBIDDEN,
                        Json(json!({"detail": "cannot use another user's credentials"})),
                    )
                        .into_response(),
                ));
            }
        }
        state.auth.require_admin(headers).map_err(Box::new)?;
        return Ok(Some(user));
    }
    Ok(claimed
        .map(str::trim)
        .filter(|email| !email.is_empty())
        .map(str::to_string)
        .or_else(|| (!user.is_empty()).then_some(user)))
}

async fn health(State(state): State<Arc<NativeRuntime>>) -> Response {
    let current = state.models.current_model().map(|id| {
        id.split_once("::")
            .map_or_else(|| id.clone(), |(name, _)| name.to_owned())
    });
    Json(json!({
        "status": "ok",
        "version": VERSION,
        "native": true,
        "model_loaded": current.is_some(),
        "current_model": current,
        "mlx_ready": state.models.mlx_ready(),
        "auth_required": state.auth.config().require_auth,
        "access": {
            "require_auth": state.auth.config().require_auth,
            "externally_reachable": state.auth.config().externally_reachable,
        },
    }))
    .into_response()
}

fn parse_bool_param(raw: Option<&String>) -> Option<bool> {
    let text = raw?.trim().to_ascii_lowercase();
    match text.as_str() {
        "1" | "true" | "yes" | "on" => Some(true),
        "0" | "false" | "no" | "off" => Some(false),
        _ => None,
    }
}

async fn list_models(
    State(state): State<Arc<NativeRuntime>>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
) -> Response {
    if let Err(refusal) = state.auth.require_user(&headers) {
        return refusal;
    }
    let rescan = parse_bool_param(query.get("rescan")).unwrap_or(false);
    let include_downloads = parse_bool_param(query.get("include_downloads"));
    Json(
        state
            .models
            .models_body_with_discovery(rescan, include_downloads)
            .await,
    )
    .into_response()
}

#[derive(Deserialize)]
struct LoadBody {
    model_id: String,
    #[serde(default)]
    engine: Option<String>,
    #[serde(default)]
    user_email: Option<String>,
    #[serde(default)]
    draft_model_id: Option<String>,
    #[serde(default)]
    allow_download: bool,
    #[serde(default)]
    path: Option<String>,
}

async fn load_model(
    State(state): State<Arc<NativeRuntime>>,
    headers: HeaderMap,
    Json(body): Json<LoadBody>,
) -> Response {
    let owner = match require_model_admin(&state, &headers, body.user_email.as_deref()) {
        Ok(owner) => owner,
        Err(refusal) => return *refusal,
    };
    let request = LoadRequest {
        model_id: body.model_id,
        engine: body.engine,
        owner,
        allow_download: body.allow_download,
        draft_model_id: body.draft_model_id,
        local_path: body.path,
    };
    match state.models.prepare_and_load(&request, None).await {
        Ok(reply) => Json(reply).into_response(),
        Err(error) => runtime_error_response(&error),
    }
}

async fn fit_model(
    State(state): State<Arc<NativeRuntime>>,
    headers: HeaderMap,
    body: Result<Json<FitApiRequest>, JsonRejection>,
) -> Response {
    if let Err(refusal) = state.auth.require_user(&headers) {
        return refusal;
    }
    let Json(body) = match body {
        Ok(body) => body,
        Err(rejection) => {
            return (
                StatusCode::BAD_REQUEST,
                Json(json!({"detail": {
                    "code": "invalid_request",
                    "detail": rejection.body_text(),
                }})),
            )
                .into_response()
        }
    };
    match state.models.fit_model(body).await {
        Ok(reply) => Json(reply).into_response(),
        Err(error) => runtime_error_response(&error),
    }
}

async fn unload_model(
    State(state): State<Arc<NativeRuntime>>,
    headers: HeaderMap,
    AxumPath(model_id): AxumPath<String>,
) -> Response {
    let owner = match require_model_admin(&state, &headers, None) {
        Ok(owner) => owner,
        Err(refusal) => return *refusal,
    };
    let target = if state.models.registry().contains(&model_id) {
        model_id.as_str()
    } else {
        model_id.trim_start_matches('/')
    };
    Json(state.models.unload_for(target, owner.as_deref()).await).into_response()
}

#[derive(Deserialize)]
struct UnloadBody {
    model_id: String,
    #[serde(default)]
    user_email: Option<String>,
}

async fn unload_model_body(
    State(state): State<Arc<NativeRuntime>>,
    headers: HeaderMap,
    Json(body): Json<UnloadBody>,
) -> Response {
    let owner = match require_model_admin(&state, &headers, body.user_email.as_deref()) {
        Ok(owner) => owner,
        Err(refusal) => return *refusal,
    };
    Json(
        state
            .models
            .unload_for(&body.model_id, owner.as_deref())
            .await,
    )
    .into_response()
}

#[derive(Default, Deserialize)]
struct RescanBody {
    #[serde(default)]
    include_downloads: Option<bool>,
}

async fn rescan_local_models(
    State(state): State<Arc<NativeRuntime>>,
    headers: HeaderMap,
    body: Option<Json<RescanBody>>,
) -> Response {
    if let Err(refusal) = state.auth.require_user(&headers) {
        return refusal;
    }
    let include_downloads = body.and_then(|Json(parsed)| parsed.include_downloads);
    Json(state.models.rescan_local_models(include_downloads).await).into_response()
}

async fn get_local_settings(
    State(state): State<Arc<NativeRuntime>>,
    headers: HeaderMap,
) -> Response {
    if let Err(refusal) = state.auth.require_user(&headers) {
        return refusal;
    }
    Json(state.models.discovery_settings_json()).into_response()
}

async fn update_local_settings(
    State(state): State<Arc<NativeRuntime>>,
    headers: HeaderMap,
    body: Result<Json<DiscoverySettingsPatch>, JsonRejection>,
) -> Response {
    if let Err(refusal) = require_model_admin(&state, &headers, None) {
        return *refusal;
    }
    let Json(patch) = match body {
        Ok(patch) => patch,
        Err(rejection) => {
            return (
                StatusCode::BAD_REQUEST,
                Json(json!({"detail": rejection.body_text()})),
            )
                .into_response();
        }
    };
    match state.models.update_discovery_settings(patch).await {
        Ok(reply) => Json(reply).into_response(),
        Err(error) => runtime_error_response(&error),
    }
}

async fn worker_sysinfo(State(state): State<Arc<NativeRuntime>>, headers: HeaderMap) -> Response {
    if let Err(refusal) = state.auth.require_user(&headers) {
        return refusal;
    }
    Json(state.models.sysinfo().await).into_response()
}

struct ReceiverStream(tokio::sync::mpsc::Receiver<Result<String, Infallible>>);

impl futures_core::Stream for ReceiverStream {
    type Item = Result<String, Infallible>;

    fn poll_next(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<Option<Self::Item>> {
        self.0.poll_recv(cx)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::Request;

    #[test]
    fn the_default_runtime_routes_generation_through_the_gateway_once() {
        let dir = tempfile::tempdir().unwrap();
        let state = test_state(dir.path());
        assert_eq!(
            state.models.inference_installed(),
            crate::worker_gateway::settings::flag_from_env()
        );
        assert!(
            !install_runtime_gateway_with_data_dir(&state.models, None)
                || !crate::worker_gateway::settings::flag_from_env()
        );
        assert!(state.models.inference_installed());
    }
    use lattice_auth::AuthConfig;
    use tower::ServiceExt;

    fn test_state(dir: &std::path::Path) -> Arc<NativeRuntime> {
        let config = AuthConfig {
            data_dir: dir.to_path_buf(),
            require_auth: false,
            ..AuthConfig::default()
        };
        let auth = AuthState::new(config);
        Arc::new(NativeRuntime::new(
            auth,
            dir.to_path_buf(),
            lattice_egress::http_client::HttpClientSpec::new(
                lattice_egress::http_client::HttpPurpose::LocalService,
            )
            .build()
            .expect("client"),
            Arc::new(|| None),
            Arc::new(|| false),
        ))
    }

    #[tokio::test]
    async fn a_saved_local_boundary_blocks_both_generation_routes_and_health_hides_owners() {
        use lattice_backends::runtime::{providers::Endpoint, registry::LoadedModel};
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("network_boundary.json"),
            r#"{"default":"local_only"}"#,
        )
        .unwrap();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let state = test_state(dir.path());
        let remote = LoadedModel::Remote {
            provider: "openai".into(),
            model: "mock".into(),
            endpoint: Endpoint {
                provider: "openai".into(),
                local_server: false,
                base_url: format!("http://{addr}/v1"),
                api_key: None,
            },
        };
        state
            .models
            .registry()
            .insert("openai:mock::global", remote.clone());
        state
            .models
            .registry()
            .insert("openai:mock::owner@example.test", remote);
        let app = router(state);
        let res = app
            .clone()
            .oneshot(Request::get("/health").body(Body::empty()).unwrap())
            .await
            .unwrap();
        let body = axum::body::to_bytes(res.into_body(), 65536).await.unwrap();
        let value: Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(value["current_model"], "openai:mock");
        assert!(!value.to_string().contains("owner@example.test"));
        for route in ["/agent/llm", "/worker/llm/stream"] {
            let req = Request::post(route)
                .header("content-type", "application/json")
                .body(Body::from(
                    r#"{"message":"synthetic","model_id":"openai:mock","local_only":false}"#,
                ))
                .unwrap();
            let answer = async {
                let res = app.clone().oneshot(req).await.unwrap();
                let body = axum::body::to_bytes(res.into_body(), 65536).await.unwrap();
                let text = String::from_utf8(body.to_vec()).unwrap();
                assert!(text.contains("error") || text.contains("detail"), "{text}");
            };
            tokio::select! {
                _ = listener.accept() => panic!("unexpected egress from {route}"),
                () = answer => {}
            }
        }
        assert!(
            tokio::time::timeout(std::time::Duration::from_millis(50), listener.accept())
                .await
                .is_err()
        );
    }

    #[tokio::test]
    async fn health_models_and_sysinfo_answer_natively_without_python() {
        let dir = tempfile::tempdir().expect("dir");
        let app = router(test_state(dir.path()));

        let res = app
            .clone()
            .oneshot(Request::get("/health").body(Body::empty()).expect("req"))
            .await
            .expect("res");
        assert_eq!(res.status(), StatusCode::OK);
        let body = axum::body::to_bytes(res.into_body(), 65536)
            .await
            .expect("bytes");
        let parsed: Value = serde_json::from_slice(&body).expect("json");
        assert_eq!(parsed["native"], true);
        assert_eq!(parsed["status"], "ok");

        let res = app
            .clone()
            .oneshot(Request::get("/models").body(Body::empty()).expect("req"))
            .await
            .expect("res");
        assert_eq!(res.status(), StatusCode::OK);
        let body = axum::body::to_bytes(res.into_body(), 1024 * 1024)
            .await
            .expect("bytes");
        let parsed: Value = serde_json::from_slice(&body).expect("json");
        assert!(parsed["engines"].is_array());
        assert!(parsed["recommended"].is_array());

        let res = app
            .oneshot(
                Request::get("/worker/sysinfo")
                    .body(Body::empty())
                    .expect("req"),
            )
            .await
            .expect("res");
        assert_eq!(res.status(), StatusCode::OK);
        let body = axum::body::to_bytes(res.into_body(), 65536)
            .await
            .expect("bytes");
        let parsed: Value = serde_json::from_slice(&body).expect("json");
        assert_eq!(parsed["mlx_available"], false);
        assert_eq!(parsed["capabilities"]["llm_extraction_ready"], false);
    }

    #[tokio::test]
    async fn model_fit_is_read_only_and_reports_400_and_404() {
        let dir = tempfile::tempdir().expect("dir");
        let app = router(test_state(dir.path()));
        let post_fit = |body: &'static str| {
            Request::post("/models/fit")
                .header("content-type", "application/json")
                .body(Body::from(body))
                .expect("req")
        };
        let res = app
            .clone()
            .oneshot(post_fit(
                r#"{"model_id":"llamacpp:nonexistent-org/Uninstalled-Test-Model-GGUF"}"#,
            ))
            .await
            .expect("res");
        assert_eq!(res.status(), StatusCode::NOT_FOUND);
        let body = axum::body::to_bytes(res.into_body(), 65536)
            .await
            .expect("bytes");
        let parsed: Value = serde_json::from_slice(&body).expect("json");
        assert_eq!(parsed["detail"]["code"], "model_not_installed");

        for invalid in [
            r#"{"model_id":""}"#,
            r#"{"workload":"chat"}"#,
            r#"not json"#,
        ] {
            let res = app.clone().oneshot(post_fit(invalid)).await.expect("res");
            assert_eq!(res.status(), StatusCode::BAD_REQUEST, "{invalid}");
        }
        assert!(MOUNTED.contains(&("POST", "/models/fit")));
    }

    #[tokio::test]
    async fn extract_and_asr_report_clean_unavailable_when_engines_are_off() {
        let dir = tempfile::tempdir().expect("dir");
        let app = router(test_state(dir.path()));

        let res = app
            .clone()
            .oneshot(
                Request::post("/worker/extract")
                    .header("content-type", "application/json")
                    .body(Body::from(
                        r#"{"text":"Rust powers Lattice","kind":"message"}"#,
                    ))
                    .expect("req"),
            )
            .await
            .expect("res");
        assert_eq!(res.status(), StatusCode::SERVICE_UNAVAILABLE);

        let res = app
            .oneshot(
                Request::post("/worker/asr")
                    .header("content-type", "application/json")
                    .body(Body::from(r#"{"audio_b64":"AAAA","filename":"memo.wav"}"#))
                    .expect("req"),
            )
            .await
            .expect("res");
        assert_eq!(res.status(), StatusCode::OK);
        let body = axum::body::to_bytes(res.into_body(), 65536)
            .await
            .expect("bytes");
        let parsed: Value = serde_json::from_slice(&body).expect("json");
        assert_eq!(parsed["status"], "unavailable");
    }

    #[tokio::test]
    async fn a_parsed_document_keeps_the_merged_cells_of_its_tables() {
        let dir = tempfile::tempdir().unwrap();
        let page = "<table><tr><td rowspan=2>서울<td>1<tr><td>2</table>";
        let request = Request::builder()
            .method("POST")
            .uri("/worker/parse")
            .header("content-type", "application/json")
            .body(Body::from(
                json!({
                    "filename": "a.html",
                    "content_b64": base64::engine::general_purpose::STANDARD.encode(page),
                })
                .to_string(),
            ))
            .unwrap();
        let response = router(test_state(dir.path()))
            .oneshot(request)
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .unwrap();
        let answer: Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(answer["table_blocks"][0]["cells"][0]["row_span"], 2);
        assert_eq!(answer["table_issues"], json!([]));
    }

    #[tokio::test]
    async fn local_model_discovery_settings_rescan_and_unload_routes_work() {
        let dir = tempfile::tempdir().expect("dir");
        let custom = tempfile::tempdir().expect("custom");
        let app = router(test_state(dir.path()));

        let res = app
            .clone()
            .oneshot(Request::get("/models").body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::OK);
        let body = axum::body::to_bytes(res.into_body(), 1024 * 1024)
            .await
            .unwrap();
        let models_json: Value = serde_json::from_slice(&body).unwrap();
        assert!(models_json["local_models"].is_array());
        assert!(models_json["local_discovery"].is_object());
        assert_eq!(models_json["local_discovery"]["include_downloads"], false);
        assert!(models_json["memory"].is_object());
        assert!(models_json["memory"]["budget_bytes"].is_u64());
        assert!(models_json["memory"]["used_bytes"].is_u64());
        assert!(models_json["memory"]["resident_models"].is_array());

        let bad_req = Request::post("/models/local/settings")
            .header("content-type", "application/json")
            .body(Body::from(r#"{"add_dir":"relative/dir"}"#))
            .unwrap();
        let bad_res = app.clone().oneshot(bad_req).await.unwrap();
        assert_eq!(bad_res.status(), StatusCode::BAD_REQUEST);

        let add_req = Request::post("/models/local/settings")
            .header("content-type", "application/json")
            .body(Body::from(
                json!({
                    "add_dir": custom.path().to_string_lossy(),
                    "include_downloads": false
                })
                .to_string(),
            ))
            .unwrap();
        let add_res = app.clone().oneshot(add_req).await.unwrap();
        assert_eq!(add_res.status(), StatusCode::OK);
        let add_bytes = axum::body::to_bytes(add_res.into_body(), 1024 * 1024)
            .await
            .unwrap();
        let add_json: Value = serde_json::from_slice(&add_bytes).unwrap();
        assert_eq!(add_json["status"], "ok");
        assert_eq!(add_json["custom_dirs"].as_array().map(Vec::len), Some(1));

        let get_res = app
            .clone()
            .oneshot(
                Request::get("/models/local/settings")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(get_res.status(), StatusCode::OK);

        let rescan_res = app
            .clone()
            .oneshot(
                Request::post("/models/local/rescan")
                    .header("content-type", "application/json")
                    .body(Body::from(r#"{"include_downloads":false}"#))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(rescan_res.status(), StatusCode::OK);
        let rescan_bytes = axum::body::to_bytes(rescan_res.into_body(), 1024 * 1024)
            .await
            .unwrap();
        let rescan_json: Value = serde_json::from_slice(&rescan_bytes).unwrap();
        assert_eq!(rescan_json["status"], "ok");
        assert!(rescan_json["local_models"].is_array());
        assert!(rescan_json["memory"].is_object());

        let unload_res = app
            .clone()
            .oneshot(
                Request::post("/models/unload")
                    .header("content-type", "application/json")
                    .body(Body::from(r#"{"model_id":"llamacpp:/nonexistent.gguf"}"#))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(unload_res.status(), StatusCode::OK);
        let unload_bytes = axum::body::to_bytes(unload_res.into_body(), 65536)
            .await
            .unwrap();
        let unload_json: Value = serde_json::from_slice(&unload_bytes).unwrap();
        assert_eq!(unload_json["status"], "ok");
        assert_eq!(unload_json["is_loaded"], false);
        assert!(unload_json["memory"].is_object());
    }
}

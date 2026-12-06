use std::convert::Infallible;
use std::path::PathBuf;
use std::sync::Arc;

use axum::body::Body;
use axum::extract::{Path as AxumPath, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, post};
use axum::{Json, Router};
use base64::Engine as _;
use lattice_auth::AuthState;
use lattice_backends::pdf::PdfiumParser;
use lattice_backends::runtime::load::LoadRequest;
use lattice_backends::runtime::mlx::{MlxClient, OriginProbe, WORKER_TOKEN_ENV};
use lattice_backends::runtime::progress::ProgressSink;
use lattice_backends::runtime::servers::HostFacts;
use lattice_backends::runtime::{
    Generation, ModelRuntime, ReadyProbe, RuntimeConfig, RuntimeError, SharedEnv,
};
use lattice_backends::speech::{selected_whisper_model, whisper_dir, WhisperTranscriber};
use lattice_extract::llm::{llm_extract, CompletionFuture, LlmCompleter};
use lattice_extract::ExtractKind;
use lattice_harness_api::perception::{
    DocumentParseOptions, DocumentParseRequest, DocumentParser, Transcriber, TranscriptionRequest,
};
use serde::Deserialize;
use serde_json::{json, Value};

use crate::VERSION;

pub const MOUNTED: &[(&str, &str)] = &[
    ("GET", "/health"),
    ("GET", "/models"),
    ("POST", "/models/load"),
    ("DELETE", "/models/unload/*model_id"),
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
        client: reqwest::Client,
        mlx_origin: OriginProbe,
        mlx_ready: ReadyProbe,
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
        let ram_bytes = Some(crate::settings::physical_memory_mb().saturating_mul(1024 * 1024));
        let host = HostFacts::current(ram_bytes);
        let token = std::env::var(WORKER_TOKEN_ENV).unwrap_or_default();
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
        if crate::settings::flag_from_env() {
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

pub fn install_runtime_gateway(models: &Arc<ModelRuntime>) -> bool {
    install_runtime_gateway_with_data_dir(models, None)
}

pub fn install_runtime_gateway_with_data_dir(
    models: &Arc<ModelRuntime>,
    data_dir: Option<&std::path::Path>,
) -> bool {
    use lattice_backends::runtime::delegate::{RuntimeModelBackend, RuntimeRouter};
    use lattice_harness::capability_store::CapabilityStore;
    use lattice_harness::gateway::{GatewayMetadata, InferenceGateway, MetadataProvider};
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

impl LlmCompleter for ModelCompleter {
    fn ready(&self) -> bool {
        lattice_backends::runtime::lattice_extraction_enabled(self.0.env()) && self.0.llm_ready()
    }

    fn complete<'a>(
        &'a self,
        prompt: String,
        max_tokens: u32,
        temperature: f32,
    ) -> CompletionFuture<'a> {
        let models = Arc::clone(&self.0);
        Box::pin(async move {
            let mut request = Generation::chat(prompt);
            request.max_tokens = max_tokens;
            request.temperature = f64::from(temperature);
            request.cite_sources = false;
            request.document = true;
            models
                .generate(&request)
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
        .route("/models/unload/{*model_id}", delete(unload_model))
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
    let current = state.models.current_model();
    Json(json!({
        "status": "ok",
        "version": VERSION,
        "native": true,
        "model_loaded": current.is_some(),
        "current_model": current,
        "mlx_ready": state.models.mlx_ready(),
        "auth_required": state.auth.config().require_auth,
    }))
    .into_response()
}

async fn list_models(State(state): State<Arc<NativeRuntime>>, headers: HeaderMap) -> Response {
    if let Err(refusal) = state.auth.require_user(&headers) {
        return refusal;
    }
    Json(state.models.models_body().await).into_response()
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
    };
    match state.models.prepare_and_load(&request, None).await {
        Ok(reply) => Json(reply).into_response(),
        Err(error) => runtime_error_response(&error),
    }
}

async fn unload_model(
    State(state): State<Arc<NativeRuntime>>,
    headers: HeaderMap,
    AxumPath(model_id): AxumPath<String>,
) -> Response {
    if let Err(refusal) = require_model_admin(&state, &headers, None) {
        return *refusal;
    }
    let clean = model_id.trim_start_matches('/');
    Json(state.models.unload(clean).await).into_response()
}

#[derive(Deserialize)]
struct PrepareBody {
    model: String,
    #[serde(default)]
    engine: Option<String>,
    #[serde(default)]
    user_email: Option<String>,
    #[serde(default)]
    allow_download: bool,
}

async fn prepare_model(
    State(state): State<Arc<NativeRuntime>>,
    headers: HeaderMap,
    Json(body): Json<PrepareBody>,
) -> Response {
    let owner = match require_model_admin(&state, &headers, body.user_email.as_deref()) {
        Ok(owner) => owner,
        Err(refusal) => return *refusal,
    };
    let request = LoadRequest {
        model_id: body.model,
        engine: body.engine,
        owner,
        allow_download: body.allow_download,
        draft_model_id: None,
    };
    match state.models.prepare_and_load(&request, None).await {
        Ok(reply) => Json(reply).into_response(),
        Err(error) => runtime_error_response(&error),
    }
}

fn sse_frame(event: &str, payload: &Value) -> String {
    let data = serde_json::to_string(payload).unwrap_or_else(|_| "{}".into());
    format!("event: {event}\ndata: {data}\n\n")
}

async fn prepare_model_stream(
    State(state): State<Arc<NativeRuntime>>,
    headers: HeaderMap,
    Json(body): Json<PrepareBody>,
) -> Response {
    let owner = match require_model_admin(&state, &headers, body.user_email.as_deref()) {
        Ok(owner) => owner,
        Err(refusal) => return *refusal,
    };
    let request = LoadRequest {
        model_id: body.model,
        engine: body.engine,
        owner,
        allow_download: body.allow_download,
        draft_model_id: None,
    };
    let (tx, rx) = tokio::sync::mpsc::channel::<Result<String, Infallible>>(64);
    let models = Arc::clone(&state.models);
    lattice_resource::tasks::spawn("runtime.stream", async move {
        let progress_tx = tx.clone();
        let sink: ProgressSink = Arc::new(move |payload| {
            let _ = progress_tx.try_send(Ok(sse_frame("progress", &payload)));
        });
        match models.prepare_and_load(&request, Some(sink)).await {
            Ok(result) => {
                let _ = tx.send(Ok(sse_frame("complete", &result))).await;
            }
            Err(error) => {
                let _ = tx
                    .send(Ok(sse_frame(
                        "error",
                        &json!({"status": error.status, "detail": error.detail}),
                    )))
                    .await;
            }
        }
    });
    let stream = ReceiverStream(rx);
    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, "text/event-stream")
        .header("x-accel-buffering", "no")
        .body(Body::from_stream(stream))
        .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response())
}

#[derive(Deserialize)]
struct AgentLlmBody {
    message: String,
    #[serde(default)]
    model_id: Option<String>,
    #[serde(default)]
    context: Option<String>,
    #[serde(default = "default_max_tokens")]
    max_tokens: u32,
    #[serde(default = "default_temperature")]
    temperature: f64,
    #[serde(default)]
    stop: Vec<String>,
    #[serde(default)]
    prefix: Option<String>,
    #[serde(default)]
    image_data: Option<String>,
    #[serde(default)]
    cite_sources: Option<bool>,
    #[serde(default)]
    mode: Option<String>,
    #[serde(default)]
    history: Vec<lattice_backends::runtime::remote::WireMessage>,
}

fn default_max_tokens() -> u32 {
    4096
}

fn default_temperature() -> f64 {
    0.2
}

async fn agent_llm(
    State(state): State<Arc<NativeRuntime>>,
    headers: HeaderMap,
    Json(body): Json<AgentLlmBody>,
) -> Response {
    if let Err(refusal) = state.auth.require_user(&headers) {
        return refusal;
    }
    let request = Generation {
        model_id: body.model_id,
        message: body.message,
        context: body.context,
        messages: Vec::new(),
        max_tokens: body.max_tokens,
        temperature: body.temperature,
        stop: body.stop,
        prefix: body.prefix,
        image_data: body.image_data,
        cite_sources: body.cite_sources.unwrap_or(false),
        document: body.mode.as_deref() == Some("document"),
        sampling: None,
        context_in_turn: false,
    }
    .with_turns(body.history);
    match state.models.generate(&request).await {
        Ok(text) => Json(json!({
            "text": text,
            "model": state.models.current_model(),
        }))
        .into_response(),
        Err(error) => runtime_error_response(&error),
    }
}

#[derive(Deserialize)]
struct StreamLlmBody {
    #[serde(default)]
    model_id: Option<String>,
    message: String,
    #[serde(default)]
    context: Option<String>,
    #[serde(default = "default_max_tokens")]
    max_tokens: u32,
    #[serde(default = "default_temperature")]
    temperature: f64,
    #[serde(default)]
    image_data: Option<String>,
    #[serde(default)]
    mode: Option<String>,
    #[serde(default)]
    messages: Vec<lattice_backends::runtime::remote::WireMessage>,
    #[serde(default)]
    layout: Option<String>,
}

fn stream_generation(body: StreamLlmBody) -> Generation {
    let document = body.mode.as_deref() == Some("document");
    let context_in_turn =
        !document && body.layout.as_deref() == Some(lattice_base::chat_layout::TURN_CONTEXT_LAYOUT);
    Generation {
        model_id: body.model_id,
        message: body.message,
        context: body.context,
        messages: if context_in_turn {
            body.messages
        } else {
            Vec::new()
        },
        max_tokens: body.max_tokens,
        temperature: body.temperature,
        stop: Vec::new(),
        prefix: None,
        image_data: body.image_data,
        cite_sources: true,
        document,
        sampling: None,
        context_in_turn,
    }
}

struct FrameQueue {
    tx: tokio::sync::mpsc::Sender<Result<String, Infallible>>,
    pending: std::collections::VecDeque<String>,
    closed: bool,
}

impl FrameQueue {
    fn new(tx: tokio::sync::mpsc::Sender<Result<String, Infallible>>) -> Self {
        Self {
            tx,
            pending: std::collections::VecDeque::new(),
            closed: false,
        }
    }

    fn push(&mut self, frame: String) -> bool {
        if self.closed {
            return false;
        }
        self.pending.push_back(frame);
        while let Some(next) = self.pending.pop_front() {
            match self.tx.try_send(Ok(next)) {
                Ok(()) => {}
                Err(tokio::sync::mpsc::error::TrySendError::Full(Ok(next))) => {
                    self.pending.push_front(next);
                    return true;
                }
                Err(tokio::sync::mpsc::error::TrySendError::Closed(_)) => {
                    self.pending.clear();
                    self.closed = true;
                    return false;
                }
            }
        }
        true
    }

    async fn finish(mut self, tail: Vec<String>) {
        if self.closed {
            return;
        }
        self.pending.extend(tail);
        while let Some(frame) = self.pending.pop_front() {
            if self.tx.send(Ok(frame)).await.is_err() {
                return;
            }
        }
    }
}

async fn worker_llm_stream(
    State(state): State<Arc<NativeRuntime>>,
    headers: HeaderMap,
    Json(body): Json<StreamLlmBody>,
) -> Response {
    if let Err(refusal) = state.auth.require_user(&headers) {
        return refusal;
    }
    let request = stream_generation(body);
    let (tx, rx) = tokio::sync::mpsc::channel::<Result<String, Infallible>>(128);
    let models = Arc::clone(&state.models);
    lattice_resource::tasks::spawn("runtime.stream", async move {
        let mut queue = FrameQueue::new(tx);
        let outcome = models
            .stream(&request, |chunk| {
                queue.push(format!(
                    "data: {}\n\n",
                    serde_json::to_string(&json!({"text": chunk})).unwrap_or_else(|_| "{}".into())
                ))
            })
            .await;
        let mut tail = Vec::new();
        if let Err(error) = outcome {
            tail.push(format!(
                "data: {}\n\n",
                serde_json::to_string(&json!({"error": error.message()}))
                    .unwrap_or_else(|_| "{}".into())
            ));
        }
        tail.push("data: [DONE]\n\n".to_string());
        queue.finish(tail).await;
    });
    let stream = ReceiverStream(rx);
    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, "text/event-stream")
        .header("x-accel-buffering", "no")
        .body(Body::from_stream(stream))
        .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response())
}

async fn worker_sysinfo(State(state): State<Arc<NativeRuntime>>, headers: HeaderMap) -> Response {
    if let Err(refusal) = state.auth.require_user(&headers) {
        return refusal;
    }
    Json(state.models.sysinfo().await).into_response()
}

#[derive(Deserialize)]
struct AsrBody {
    audio_b64: String,
    #[serde(default)]
    mime: Option<String>,
    #[serde(default)]
    filename: Option<String>,
    #[serde(default)]
    language: Option<String>,
}

async fn worker_asr(
    State(state): State<Arc<NativeRuntime>>,
    headers: HeaderMap,
    Json(body): Json<AsrBody>,
) -> Response {
    if let Err(refusal) = state.auth.require_user(&headers) {
        return refusal;
    }
    let audio = match base64::engine::general_purpose::STANDARD.decode(body.audio_b64.trim()) {
        Ok(bytes) => bytes,
        Err(error) => {
            return (
                StatusCode::BAD_REQUEST,
                Json(json!({"detail": format!("invalid base64 audio payload: {error}")})),
            )
                .into_response();
        }
    };
    let request = TranscriptionRequest {
        audio,
        filename: body.filename,
        mime: body.mime,
        language: body.language,
    };
    match state.whisper.transcribe(request).await {
        Ok(transcript) => Json(json!({
            "status": "ok",
            "text": transcript.text,
            "segments": transcript.segments,
            "language": transcript.language,
            "model_id": transcript.model_id,
            "provider": transcript.provider,
            "duration_ms": transcript.duration_ms,
        }))
        .into_response(),
        Err(error) => Json(json!({
            "status": "unavailable",
            "text": "",
            "provider": state.whisper.provider(),
            "detail": error.to_string(),
        }))
        .into_response(),
    }
}

#[derive(Deserialize)]
struct ExtractBody {
    #[serde(default)]
    text: String,
    #[serde(default = "default_extract_kind")]
    kind: String,
}

fn default_extract_kind() -> String {
    "message".into()
}

async fn worker_extract(
    State(state): State<Arc<NativeRuntime>>,
    headers: HeaderMap,
    Json(body): Json<ExtractBody>,
) -> Response {
    if let Err(refusal) = state.auth.require_user(&headers) {
        return refusal;
    }
    let kind = match body.kind.trim().to_ascii_lowercase().as_str() {
        "message" => ExtractKind::Message,
        "document" => ExtractKind::Document,
        other => {
            return (
                StatusCode::BAD_REQUEST,
                Json(json!({"detail": format!("'{other}' is not a valid extraction kind")})),
            )
                .into_response();
        }
    };
    let completer = ModelCompleter(Arc::clone(&state.models));
    match llm_extract(&completer, &body.text, kind).await {
        Ok(reply) => Json(reply).into_response(),
        Err(_) => (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({"detail": "A model is unavailable for concept extraction."})),
        )
            .into_response(),
    }
}

#[derive(Deserialize)]
struct ParseBody {
    filename: String,
    content_b64: String,
}

async fn worker_parse(
    State(state): State<Arc<NativeRuntime>>,
    headers: HeaderMap,
    Json(body): Json<ParseBody>,
) -> Response {
    if let Err(refusal) = state.auth.require_user(&headers) {
        return refusal;
    }
    let bytes = match base64::engine::general_purpose::STANDARD.decode(body.content_b64.trim()) {
        Ok(bytes) => bytes,
        Err(error) => {
            return (
                StatusCode::BAD_REQUEST,
                Json(json!({"detail": format!("invalid base64 content payload: {error}")})),
            )
                .into_response();
        }
    };
    if state.pdfium.accepts(
        std::path::Path::new(&body.filename)
            .extension()
            .and_then(|ext| ext.to_str())
            .unwrap_or(""),
    ) && state.pdfium.ready().await
    {
        let request = DocumentParseRequest {
            filename: body.filename.clone(),
            bytes: bytes.clone(),
            options: DocumentParseOptions {
                include_layout: true,
                include_chars: false,
                max_pages: None,
            },
        };
        if let Ok(parsed) = state.pdfium.parse(request).await {
            let preview: String = parsed.text.chars().take(500).collect();
            let chars = parsed.text.chars().count();
            return Json(json!({
                "filename": parsed.filename,
                "ext": parsed.ext,
                "parser": parsed.parser,
                "content": parsed.text,
                "preview": preview,
                "chars": chars,
                "pages": parsed.pages,
                "metadata": parsed.metadata,
                "tables": parsed.tables,
            }))
            .into_response();
        }
    }
    match lattice_ingest_core::parse::native_parse(&body.filename, &bytes).await {
        Ok(Some(object)) => Json(Value::Object(object)).into_response(),
        Ok(None) => (
            StatusCode::UNPROCESSABLE_ENTITY,
            Json(json!({"detail": format!("unsupported document format: {}", body.filename)})),
        )
            .into_response(),
        Err(error) => (
            StatusCode::UNPROCESSABLE_ENTITY,
            Json(json!({"detail": error.to_string()})),
        )
            .into_response(),
    }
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

    #[tokio::test]
    async fn a_slow_stream_reader_receives_every_frame_in_order() {
        let (tx, mut rx) = tokio::sync::mpsc::channel(1);
        let mut queue = FrameQueue::new(tx);
        for index in 0..5 {
            assert!(queue.push(format!("frame {index}")));
        }
        let finish = tokio::spawn(queue.finish(vec!["done".into()]));
        let mut received = Vec::new();
        while let Some(Ok(frame)) = rx.recv().await {
            received.push(frame);
        }
        finish.await.unwrap();
        let expected: Vec<String> = (0..5)
            .map(|index| format!("frame {index}"))
            .chain(["done".to_string()])
            .collect();
        assert_eq!(received, expected);
    }

    #[tokio::test]
    async fn a_closed_stream_stops_generation() {
        let (tx, rx) = tokio::sync::mpsc::channel(1);
        let mut queue = FrameQueue::new(tx);
        drop(rx);
        assert!(!queue.push("frame".into()));
        assert!(!queue.push("next".into()));
        queue.finish(vec!["done".into()]).await;
    }

    #[test]
    fn the_default_runtime_routes_generation_through_the_gateway_once() {
        let dir = tempfile::tempdir().unwrap();
        let state = test_state(dir.path());
        assert_eq!(
            state.models.inference_installed(),
            crate::settings::flag_from_env()
        );
        assert!(!install_runtime_gateway(&state.models) || !crate::settings::flag_from_env());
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
            reqwest::Client::new(),
            Arc::new(|| None),
            Arc::new(|| false),
        ))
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

    #[test]
    fn worker_stream_body_selects_the_turn_context_layout_only_for_chat() {
        let parse = |body: Value| -> Generation {
            stream_generation(serde_json::from_value(body).expect("body"))
        };
        let turn = parse(json!({
            "message": "q2",
            "context": "[1] doc",
            "layout": "turn_context",
            "messages": [{"role": "user", "content": "q1"}, {"role": "assistant", "content": "a1"}],
        }));
        assert!(turn.context_in_turn);
        assert_eq!(turn.messages.len(), 2);
        let document = parse(json!({
            "message": "q2",
            "context": "system",
            "layout": "turn_context",
            "mode": "document",
            "messages": [{"role": "user", "content": "q1"}],
        }));
        assert!(!document.context_in_turn);
        assert!(document.messages.is_empty());
        let legacy = parse(json!({"message": "q2", "context": "[1] doc"}));
        assert!(!legacy.context_in_turn);
        assert!(legacy.messages.is_empty());
    }
}

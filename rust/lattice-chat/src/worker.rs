use std::sync::Arc;
use std::time::Duration;

use lattice_base::chat_layout::{compose_turn, turn_system, HistoryMessage, TURN_CONTEXT_LAYOUT};
use lattice_base::resource::kv::{ServerSlots, SlotLease};
use lattice_base::resource::tenants::{self, Grant};
use lattice_egress::llm_http::{Completion, LlmHttp, LlmStream, Provider, TransportError};
use lattice_egress::worker::{SseUpstream, WorkerSeamClient, WorkerSeamError};
use lattice_harness_api::model::TaskClass;
use serde_json::{json, Value};

use crate::inference::{on_slot, ChatCaller, ChatInference, ChatRoute, GatewayStream};
use lattice_harness_api::coverage::{CallPath, GatewayCoverage};

pub const LLM_STREAM_PATH: &str = "/worker/llm/stream";
pub const MODELS_PATH: &str = "/models";

#[derive(Debug, Clone, Default, PartialEq)]
pub struct ModelSnapshot {
    pub loaded: Vec<String>,
    pub current: Option<String>,
}

impl ModelSnapshot {
    pub fn is_loaded(&self, model_id: &str) -> bool {
        self.loaded.iter().any(|id| id == model_id)
    }
}

struct NativePrompt<'a> {
    system: &'a str,
    history: &'a [HistoryMessage],
    user: &'a str,
    max_tokens: i64,
    temperature: f64,
    image_data: Option<&'a str>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocalEndpoint {
    pub provider: String,
    pub base_url: String,
    pub api_key: String,
    pub model: Option<String>,
    /// The slots of the server at `base_url`, when this program started it.
    pub slots: Option<ServerSlots>,
}

pub type LocalEndpointResolver = Arc<dyn Fn() -> Option<LocalEndpoint> + Send + Sync>;

#[derive(Clone)]
pub struct ChatWorker {
    client: WorkerSeamClient,
    inference: Option<Arc<ChatInference>>,
    caller: ChatCaller,
    coverage: Arc<GatewayCoverage>,
    local_endpoint: Option<LocalEndpointResolver>,
    confirmed_ollama: Option<String>,
}

impl std::fmt::Debug for ChatWorker {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ChatWorker")
            .field("client", &self.client)
            .field("inference", &self.inference)
            .field("caller", &self.caller)
            .field("coverage", &self.coverage)
            .field("has_local_endpoint", &self.local_endpoint.is_some())
            .finish()
    }
}

struct LocalLlm {
    transport: LlmHttp,
    provider: String,
    model: Option<String>,
    slots: Option<ServerSlots>,
}

fn text(value: Option<&Value>) -> Option<String> {
    match value {
        Some(Value::String(text)) if !text.is_empty() => Some(text.clone()),
        _ => None,
    }
}

#[derive(Debug, Clone, Copy)]
pub enum ChatLayout<'a> {
    Legacy,
    TurnContext(&'a [HistoryMessage]),
}

fn history_json(history: &[HistoryMessage]) -> Value {
    Value::Array(
        history
            .iter()
            .map(|message| json!({"role": message.role.as_str(), "content": message.content}))
            .collect(),
    )
}

pub enum ChatUpstream {
    Worker(SseUpstream, Option<Grant>),
    Native(Box<LlmStream>, Option<SlotLease>, Option<Grant>),
    Gateway(Box<GatewayStream>),
}

fn text_frame(piece: String) -> bytes::Bytes {
    bytes::Bytes::from(format!("data: {}\n\n", json!({"text": piece})))
}

impl ChatUpstream {
    /// Whether this source says when an answer is complete. The others report a cut as an error.
    pub fn marks_the_end(&self) -> bool {
        matches!(self, Self::Worker(..))
    }

    pub async fn chunk(&mut self) -> Result<Option<bytes::Bytes>, WorkerSeamError> {
        match self {
            Self::Worker(worker, _) => worker.chunk().await,
            Self::Native(native, ..) => native
                .next_text()
                .await
                .map(|piece| piece.map(text_frame))
                .map_err(native_error),
            Self::Gateway(gateway) => gateway
                .next_text()
                .await
                .map(|piece| piece.map(text_frame))
                .map_err(WorkerSeamError::Client),
        }
    }
}

fn native_error(error: TransportError) -> WorkerSeamError {
    WorkerSeamError::Client(error.to_string())
}

fn build_local_llm(
    provider: String,
    url: &str,
    key: String,
    model: Option<String>,
    timeout: Duration,
) -> Result<LocalLlm, WorkerSeamError> {
    let mut endpoint =
        lattice_egress::Url::parse(url).map_err(|_| native_error(TransportError::Endpoint))?;
    match endpoint.host_str() {
        Some("localhost") => endpoint
            .set_host(Some("127.0.0.1"))
            .map_err(|_| native_error(TransportError::Endpoint))?,
        Some(host)
            if host
                .trim_matches(['[', ']'])
                .parse::<std::net::IpAddr>()
                .is_ok_and(|ip| ip.is_loopback()) => {}
        _ => return Err(native_error(TransportError::Endpoint)),
    }
    if endpoint.path() == "/" {
        endpoint.set_path("/v1");
    }
    let transport = LlmHttp::new(Provider::OpenAi, endpoint.as_str(), key)
        .map_err(native_error)?
        .with_deadlines(timeout, timeout);
    Ok(LocalLlm {
        transport,
        provider,
        model,
        slots: None,
    })
}

fn configured_endpoint() -> Option<LocalEndpoint> {
    let read = |name: &str| {
        std::env::var(name)
            .ok()
            .filter(|value| !value.trim().is_empty())
    };
    let name = read("LATTICEAI_LLM_PROVIDER")?;
    let name = name.trim().to_ascii_lowercase();
    let url_key = match name.as_str() {
        "ollama" | "llamacpp" | "lmstudio" | "omlx" | "vllm" => {
            format!("{}_BASE_URL", name.to_uppercase())
        }
        "openai_compatible" | "openai-compatible" => "OPENAI_BASE_URL".into(),
        _ => return None,
    };
    let api_key_var = if matches!(name.as_str(), "openai_compatible" | "openai-compatible") {
        "OPENAI_API_KEY".into()
    } else {
        format!("{}_API_KEY", name.to_uppercase())
    };
    let url = read("LATTICEAI_LLM_BASE_URL")
        .or_else(|| read(&url_key))
        .unwrap_or_else(|| Provider::default_base_url(&name).unwrap_or_default().into());
    let key = read("LATTICEAI_LLM_API_KEY")
        .or_else(|| read(&api_key_var))
        .unwrap_or_default();
    Some(LocalEndpoint {
        provider: name,
        base_url: url,
        api_key: key,
        model: read("LATTICEAI_LLM_MODEL"),
        slots: None,
    })
}

impl ChatWorker {
    pub fn new(origin: impl AsRef<str>) -> Result<Self, WorkerSeamError> {
        Ok(Self {
            client: WorkerSeamClient::new(origin)?,
            inference: None,
            caller: ChatCaller::local(),
            coverage: Arc::default(),
            local_endpoint: None,
            confirmed_ollama: None,
        })
    }

    pub fn with_client(client: lattice_egress::Client, origin: impl AsRef<str>) -> Self {
        Self {
            client: WorkerSeamClient::with_client(client, origin),
            inference: None,
            caller: ChatCaller::local(),
            coverage: Arc::default(),
            local_endpoint: None,
            confirmed_ollama: None,
        }
    }

    pub fn with_local_endpoint(mut self, resolver: LocalEndpointResolver) -> Self {
        self.local_endpoint = Some(Arc::new(move || resolver().or_else(configured_endpoint)));
        self
    }

    fn endpoint(&self) -> Option<LocalEndpoint> {
        self.local_endpoint
            .as_ref()
            .map_or_else(configured_endpoint, |resolve| resolve())
    }

    pub(crate) fn pin_local_endpoint(&mut self) {
        self.confirmed_ollama = None;
        let endpoint = self.endpoint();
        self.local_endpoint = Some(Arc::new(move || endpoint.clone()));
    }

    fn resolve_local(&self) -> Result<Option<LocalLlm>, WorkerSeamError> {
        if let Some(endpoint) = self.endpoint() {
            let local = build_local_llm(
                endpoint.provider,
                &endpoint.base_url,
                endpoint.api_key,
                endpoint.model,
                self.client.timeout(),
            )?;
            return Ok(Some(LocalLlm {
                slots: endpoint.slots,
                ..local
            }));
        }
        Ok(None)
    }

    /// Whether answers come from a server of this device that the chat calls itself.
    pub fn has_local_endpoint(&self) -> bool {
        self.direct_locality("").unwrap_or(false)
    }

    pub(crate) async fn confirm_ollama(&mut self, model: &str) {
        if !self
            .endpoint()
            .is_some_and(|ep| ep.provider.eq_ignore_ascii_case("ollama"))
        {
            return;
        }
        self.confirmed_ollama = None;
        if let Ok(Some(local)) = self.resolve_local() {
            if local.transport.ollama_answers_here(model).await {
                self.confirmed_ollama = Some(model.to_owned());
            }
        }
    }

    pub(crate) fn direct_locality(&self, model: &str) -> Option<bool> {
        match self.resolve_local() {
            Ok(Some(local)) if local.provider.eq_ignore_ascii_case("ollama") => {
                Some(self.confirmed_ollama.as_deref() == Some(model))
            }
            Ok(Some(_)) => Some(true),
            Ok(None) => None,
            Err(_) => Some(false),
        }
    }

    pub fn with_inference(mut self, inference: Arc<ChatInference>) -> Self {
        self.inference = Some(inference);
        self
    }

    pub fn with_coverage(mut self, coverage: Arc<GatewayCoverage>) -> Self {
        self.coverage = coverage;
        self
    }

    pub fn coverage(&self) -> &Arc<GatewayCoverage> {
        &self.coverage
    }

    pub fn inference(&self) -> Option<&Arc<ChatInference>> {
        self.inference.as_ref()
    }

    pub fn for_caller(&self, caller: ChatCaller) -> Self {
        Self {
            caller,
            ..self.clone()
        }
    }

    pub fn caller(&self) -> &ChatCaller {
        &self.caller
    }

    pub fn client(&self) -> &WorkerSeamClient {
        &self.client
    }

    pub fn origin(&self) -> &str {
        self.client.origin()
    }

    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        self.client = self.client.with_timeout(timeout);
        self
    }

    pub async fn models(&self) -> Result<ModelSnapshot, WorkerSeamError> {
        if let Some(LocalLlm {
            transport, model, ..
        }) = self.resolve_local()?
        {
            let mut loaded = transport.models().await.map_err(native_error)?;
            if let Some(model) = model.as_ref() {
                if !loaded.contains(model) {
                    loaded.push(model.clone());
                }
            }
            return Ok(ModelSnapshot {
                current: model.or_else(|| loaded.first().cloned()),
                loaded,
            });
        }
        let payload = self.client.get_json(MODELS_PATH).await?;
        Ok(ModelSnapshot {
            loaded: payload
                .get("loaded")
                .and_then(Value::as_array)
                .map(|ids| {
                    ids.iter()
                        .filter_map(|id| id.as_str().map(str::to_string))
                        .collect()
                })
                .unwrap_or_default(),
            current: text(payload.get("current")),
        })
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn llm_stream(
        &self,
        model_id: Option<&str>,
        message: &str,
        context: &str,
        max_tokens: i64,
        temperature: f64,
        image_data: Option<&str>,
        layout: ChatLayout<'_>,
    ) -> Result<ChatUpstream, WorkerSeamError> {
        if let Some(local) = self.resolve_local()? {
            let default_model = local.model.clone();
            let model = model_id.or(default_model.as_deref());
            let task = if context.is_empty() {
                TaskClass::Chat
            } else {
                TaskClass::GroundedAnswer
            };
            return match layout {
                ChatLayout::Legacy => {
                    self.native_stream(
                        local,
                        task,
                        model,
                        NativePrompt {
                            system: context,
                            history: &[],
                            user: message,
                            max_tokens,
                            temperature,
                            image_data,
                        },
                    )
                    .await
                }
                ChatLayout::TurnContext(history) => {
                    let system = turn_system(true);
                    let user = compose_turn(context, message);
                    self.native_stream(
                        local,
                        task,
                        model,
                        NativePrompt {
                            system: &system,
                            history,
                            user: &user,
                            max_tokens,
                            temperature,
                            image_data,
                        },
                    )
                    .await
                }
            };
        }
        let mut body = json!({
            "model_id": model_id,
            "message": message,
            "context": context,
            "max_tokens": max_tokens,
            "temperature": temperature,
            "image_data": image_data,
            "mode": "chat",
            "asker": self.caller.asker(),
        });
        if let ChatLayout::TurnContext(history) = layout {
            body["layout"] = json!(TURN_CONTEXT_LAYOUT);
            body["messages"] = history_json(history);
        }
        let turn = self.turn(&body, max_tokens).await?;
        self.client
            .stream_sse(LLM_STREAM_PATH, &body)
            .await
            .map(|upstream| ChatUpstream::Worker(upstream, turn))
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn document_stream(
        &self,
        model_id: Option<&str>,
        message: &str,
        system_prompt: &str,
        max_tokens: i64,
        temperature: f64,
    ) -> Result<ChatUpstream, WorkerSeamError> {
        if let Some(local) = self.resolve_local()? {
            let default_model = local.model.clone();
            return self
                .native_stream(
                    local,
                    TaskClass::Chat,
                    model_id.or(default_model.as_deref()),
                    NativePrompt {
                        system: system_prompt,
                        history: &[],
                        user: message,
                        max_tokens,
                        temperature,
                        image_data: None,
                    },
                )
                .await;
        }
        let body = json!({
            "model_id": model_id,
            "message": message,
            "context": system_prompt,
            "max_tokens": max_tokens,
            "temperature": temperature,
            "image_data": Value::Null,
            "mode": "document",
            "asker": self.caller.asker(),
        });
        let turn = self.turn(&body, max_tokens).await?;
        self.client
            .stream_sse(LLM_STREAM_PATH, &body)
            .await
            .map(|upstream| ChatUpstream::Worker(upstream, turn))
    }

    /// Waits until the caller's tenant may have an answer. The governor of the inference port
    /// does this for the answers that go through it.
    async fn turn(
        &self,
        prompt: &Value,
        max_tokens: i64,
    ) -> Result<Option<Grant>, WorkerSeamError> {
        let caller = self.caller.principal();
        let person = (!caller.local_user).then_some(caller.subject.as_str());
        let tokens = prompt.to_string().len() as u64 / 3 + u64::try_from(max_tokens).unwrap_or(0);
        tenants::turn_at_the_model(person, tokens.saturating_mul(tenants::BYTES_PER_TOKEN))
            .await
            .map_err(|refusal| WorkerSeamError::Client(refusal.to_string()))
    }

    async fn native_stream(
        &self,
        local: LocalLlm,
        task: TaskClass,
        model: Option<&str>,
        prompt: NativePrompt<'_>,
    ) -> Result<ChatUpstream, WorkerSeamError> {
        let model = model.ok_or_else(|| native_error(TransportError::Model))?;
        if local.provider.eq_ignore_ascii_case("ollama")
            && self.confirmed_ollama.as_deref() == Some(model)
            && !local.transport.ollama_answers_here(model).await
        {
            return Err(native_error(TransportError::Model));
        }
        let completion = Completion {
            model,
            user: prompt.user,
            system: prompt.system,
            history: prompt.history,
            max_tokens: prompt.max_tokens,
            temperature: prompt.temperature,
            image_data: prompt.image_data,
        };
        self.coverage
            .record(CallPath::routed(self.inference.is_some()));
        if let Some(inference) = self.inference.as_ref() {
            let route = ChatRoute::local(local.transport, &local.provider).with_slots(local.slots);
            return inference
                .open(route, completion, task, &self.caller)
                .await
                .map(|stream| ChatUpstream::Gateway(Box::new(stream)))
                .map_err(WorkerSeamError::Client);
        }
        let asked = json!([prompt.system, prompt.user, history_json(prompt.history)]);
        let turn = self.turn(&asked, prompt.max_tokens).await?;
        let mut lease = match &local.slots {
            Some(slots) => Some(slots.lease("").await),
            None => None,
        };
        let stream = on_slot(local.transport, lease.as_ref())
            .stream(completion)
            .await
            .map_err(native_error)?;
        if let Some(lease) = &mut lease {
            lease.accepted();
        }
        Ok(ChatUpstream::Native(Box::new(stream), lease, turn))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DataFrame {
    Payload(String),
    Done,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LlmFrame {
    Text(String),
    Error(String),
    Done,
}

#[derive(Debug, Default)]
pub struct FrameReader {
    buffer: String,
}

impl FrameReader {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn push_data(&mut self, chunk: &[u8]) -> Vec<DataFrame> {
        self.buffer.push_str(&String::from_utf8_lossy(chunk));
        let mut frames = Vec::new();
        while let Some(index) = self.buffer.find("\n\n") {
            let raw: String = self.buffer.drain(..index + 2).collect();
            if let Some(frame) = Self::split(&raw) {
                frames.push(frame);
            }
        }
        frames
    }

    pub fn finish_data(&mut self) -> Option<DataFrame> {
        let rest = std::mem::take(&mut self.buffer);
        Self::split(&rest)
    }

    pub fn push(&mut self, chunk: &[u8]) -> Vec<LlmFrame> {
        self.push_data(chunk)
            .into_iter()
            .filter_map(Self::interpret)
            .collect()
    }

    pub fn finish(&mut self) -> Option<LlmFrame> {
        self.finish_data().and_then(Self::interpret)
    }

    fn split(raw: &str) -> Option<DataFrame> {
        let mut data = String::new();
        let mut seen = false;
        for line in raw.lines() {
            let line = line.trim_start();
            if let Some(rest) = line.strip_prefix("data:") {
                if seen {
                    data.push('\n');
                }
                seen = true;
                data.push_str(rest.strip_prefix(' ').unwrap_or(rest));
            }
        }
        if !seen {
            return None;
        }
        if data.trim() == "[DONE]" {
            return Some(DataFrame::Done);
        }
        Some(DataFrame::Payload(data))
    }

    fn interpret(frame: DataFrame) -> Option<LlmFrame> {
        let DataFrame::Payload(payload) = frame else {
            return Some(LlmFrame::Done);
        };
        let parsed: Value = serde_json::from_str(&payload).ok()?;
        if let Some(error) = text(parsed.get("error")) {
            return Some(LlmFrame::Error(error));
        }
        text(parsed.get("text"))
            .or_else(|| text(parsed.get("chunk")))
            .map(LlmFrame::Text)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_model_snapshot_answers_membership() {
        let snapshot = ModelSnapshot {
            loaded: vec!["a".into()],
            current: Some("a".into()),
        };
        assert!(snapshot.is_loaded("a"));
        assert!(!snapshot.is_loaded("b"));
        assert_eq!(ModelSnapshot::default().current, None);
    }

    #[test]
    fn frames_split_on_the_blank_line_and_honour_the_sentinel() {
        let mut reader = FrameReader::new();
        assert!(reader.push(b"data: {\"text\":\"he").is_empty());
        let frames = reader.push(b"llo\"}\n\ndata: [DONE]\n\n");
        assert_eq!(frames, vec![LlmFrame::Text("hello".into()), LlmFrame::Done]);
        assert!(reader.finish().is_none());
    }

    #[test]
    fn raw_frames_keep_their_payload_uninterpreted() {
        let mut reader = FrameReader::new();
        assert_eq!(
            reader.push_data(b"data: {\"choices\":[]}\n\nevent: x\ndata: \n\n"),
            vec![
                DataFrame::Payload("{\"choices\":[]}".into()),
                DataFrame::Payload(String::new()),
            ],
            "an empty data line is still a frame"
        );
        assert!(reader.finish_data().is_none());
    }

    #[test]
    fn malformed_frames_are_skipped_and_errors_surface() {
        let mut reader = FrameReader::new();
        let frames = reader.push(b": comment\n\ndata: not json\n\ndata: {\"error\":\"boom\"}\n\n");
        assert_eq!(frames, vec![LlmFrame::Error("boom".into())]);
        assert!(reader.push(b"data: {\"other\":1}\n\n").is_empty());
        assert_eq!(
            reader.push(b"data: {\"chunk\":\"c\"}\n\n"),
            vec![LlmFrame::Text("c".into())]
        );
    }

    #[test]
    fn a_body_that_ends_without_a_blank_line_still_yields_its_frame() {
        let mut reader = FrameReader::new();
        assert!(reader.push(b"data: {\"text\":\"tail\"}").is_empty());
        assert_eq!(reader.finish(), Some(LlmFrame::Text("tail".into())));
        let mut reader = FrameReader::new();
        assert_eq!(
            reader.push(b"data: {\"text\":\n data: \"two\"}\n\n"),
            vec![LlmFrame::Text("two".into())]
        );
    }

    #[test]
    fn the_client_exposes_its_origin_and_timeout_knob() {
        let worker = ChatWorker::new("http://127.0.0.1:9/").expect("client");
        assert_eq!(worker.origin(), "http://127.0.0.1:9");
        assert_eq!(worker.client().origin(), "http://127.0.0.1:9");
        let worker = worker.with_timeout(Duration::from_secs(3));
        assert_eq!(worker.client().timeout(), Duration::from_secs(3));
        assert!(format!("{worker:?}").contains("ChatWorker"));
    }

    #[tokio::test]
    async fn a_gated_native_turn_yields_the_same_frames_as_the_direct_one() {
        use axum::response::IntoResponse;
        let app = axum::Router::new().fallback(|| async {
            let body = "data: {\"choices\":[{\"delta\":{\"content\":\"a\"}}]}\n\ndata: {\"choices\":[{\"delta\":{\"content\":\"b\"}}]}\n\ndata: [DONE]\n\n";
            ([("content-type", "text/event-stream")], body).into_response()
        });
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}/v1", listener.local_addr().unwrap());
        tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        let local = || LocalLlm {
            transport: LlmHttp::new(Provider::OpenAi, &base, "").unwrap(),
            slots: None,
            provider: "llamacpp".into(),
            model: None,
        };
        let prompt = || NativePrompt {
            system: "ctx",
            history: &[],
            user: "q",
            max_tokens: 16,
            temperature: 0.2,
            image_data: None,
        };
        let gate = Arc::new(ChatInference::new(Arc::new(
            lattice_harness::gateway_factory::GatewayFactory::new(),
        )));
        let direct = ChatWorker::new("http://127.0.0.1:9").unwrap();
        let gated = direct
            .clone()
            .with_inference(Arc::clone(&gate))
            .for_caller(ChatCaller::new(Some("a@example.com"), Some("ws")));
        assert_eq!(
            gated.caller(),
            &ChatCaller::new(Some("a@example.com"), Some("ws"))
        );
        assert!(gated.inference().is_some() && direct.inference().is_none());
        let mut frames = Vec::new();
        for worker in [&direct, &gated] {
            let mut upstream = worker
                .native_stream(local(), TaskClass::Chat, Some("m"), prompt())
                .await
                .unwrap();
            let mut seen = Vec::new();
            while let Some(chunk) = upstream.chunk().await.unwrap() {
                seen.push(chunk);
            }
            frames.push(seen);
        }
        assert_eq!(frames[0], frames[1]);
        assert_eq!(frames[0].len(), 2);
        assert_eq!(gate.events().len(), 1);
        assert_eq!(direct.coverage().snapshot().direct, 1);
        assert_eq!(gated.coverage().snapshot().gateway, 1);
        let missing = gated
            .native_stream(local(), TaskClass::Chat, None, prompt())
            .await
            .map(|_| ())
            .unwrap_err();
        assert_eq!(
            missing.to_string(),
            native_error(TransportError::Model).to_string()
        );
    }

    #[tokio::test]
    async fn local_endpoint_resolver_serves_models_and_rejects_remote_hosts() {
        let app = axum::Router::new().route(
            "/v1/models",
            axum::routing::get(|| async { axum::Json(json!({"data": [{"id": "muse-1.5"}]})) }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}/v1", listener.local_addr().unwrap());
        tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        let endpoint = std::sync::Mutex::new(Some(base));
        let mut worker = ChatWorker::new("http://127.0.0.1:9")
            .unwrap()
            .with_local_endpoint(Arc::new(move || {
                Some(LocalEndpoint {
                    provider: "llamacpp".into(),
                    base_url: endpoint.lock().unwrap().take()?,
                    api_key: String::new(),
                    model: Some("muse-1.5".into()),
                    slots: None,
                })
            }));
        worker.pin_local_endpoint();
        assert!(worker.has_local_endpoint());
        let snapshot = worker.models().await.unwrap();
        assert_eq!(snapshot.current.as_deref(), Some("muse-1.5"));
        assert!(snapshot.is_loaded("muse-1.5"));

        let remote = ChatWorker::new("http://127.0.0.1:9")
            .unwrap()
            .with_local_endpoint(Arc::new(|| {
                Some(LocalEndpoint {
                    provider: "llamacpp".into(),
                    base_url: "http://example.com/v1".into(),
                    api_key: String::new(),
                    model: Some("muse-1.5".into()),
                    slots: None,
                })
            }));
        assert!(!remote.has_local_endpoint());
        assert!(remote.models().await.is_err());
    }
}

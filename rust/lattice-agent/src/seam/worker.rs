use serde_json::{json, Value};

use super::interruptions::Ticket;

pub const SEAM_ENV: &str = "LATTICEAI_AGENT_TOOL_SEAM";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkerError(pub String);

impl std::fmt::Display for WorkerError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.0)
    }
}

impl std::error::Error for WorkerError {}

#[derive(Debug, Clone, PartialEq)]
pub enum ToolOutcome {
    Result(Value),
    Error(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TurnRole {
    User,
    Assistant,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct TurnMessage {
    pub role: TurnRole,
    pub content: String,
}

impl TurnMessage {
    pub fn user(content: impl Into<String>) -> Self {
        Self {
            role: TurnRole::User,
            content: content.into(),
        }
    }

    pub fn assistant(content: impl Into<String>) -> Self {
        Self {
            role: TurnRole::Assistant,
            content: content.into(),
        }
    }

    pub fn role_name(&self) -> &'static str {
        match self.role {
            TurnRole::User => "user",
            TurnRole::Assistant => "assistant",
        }
    }
}

#[derive(Debug, Clone)]
pub struct Completion<'a> {
    pub model_id: Option<&'a str>,
    pub message: &'a str,
    pub context: &'a str,
    pub history: &'a [TurnMessage],
    pub max_tokens: u32,
    pub temperature: f64,
    pub stop: &'a [&'a str],
    pub prefix: &'a str,
}

impl From<&Completion<'_>> for lattice_harness_api::exec::InferenceRequest {
    fn from(value: &Completion<'_>) -> Self {
        use lattice_harness_api::context::{ContextCategory, PromptSegment, Stability};
        use lattice_harness_api::ids::ModelId;
        use lattice_harness_api::model::{
            ChatMessage, Role, SamplingIntent, SamplingParams, TaskClass,
        };

        let mut segments = Vec::with_capacity(value.history.len() + 2);
        if !value.context.is_empty() {
            segments.push(PromptSegment {
                category: ContextCategory::SystemPolicy,
                stability: Stability::Static,
                message: ChatMessage::text(Role::System, value.context),
            });
        }
        for (index, turn) in value.history.iter().enumerate() {
            let (category, stability, role) = match turn.role {
                TurnRole::User if index == 0 => (
                    ContextCategory::ProceduralMemory,
                    Stability::SessionStable,
                    Role::User,
                ),
                TurnRole::User => (ContextCategory::ToolResults, Stability::History, Role::User),
                TurnRole::Assistant => (
                    ContextCategory::History,
                    Stability::History,
                    Role::Assistant,
                ),
            };
            segments.push(PromptSegment {
                category,
                stability,
                message: ChatMessage::text(role, turn.content.as_str()),
            });
        }
        segments.push(PromptSegment {
            category: ContextCategory::UserTurn,
            stability: if value.history.is_empty() {
                Stability::Turn
            } else {
                Stability::TurnVolatile
            },
            message: ChatMessage::text(Role::User, value.message),
        });
        let stops: Vec<String> = value
            .stop
            .iter()
            .copied()
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .collect();
        let mut req = Self::new(TaskClass::AgentAction, segments);
        req.model = value
            .model_id
            .filter(|id| !id.trim().is_empty())
            .map(ModelId::new);
        req.max_tokens = value.max_tokens;
        req.stop = stops.clone();
        req.prefill = value.prefix.to_string();
        req.sampling = SamplingIntent::Override(SamplingParams {
            temperature: value.temperature as f32,
            max_tokens: value.max_tokens,
            stop: stops,
            ..SamplingParams::default()
        });
        req
    }
}

pub type CompletionFuture<'a> =
    std::pin::Pin<Box<dyn std::future::Future<Output = Result<String, WorkerError>> + Send + 'a>>;

pub trait CompletionTransport: std::fmt::Debug + Send + Sync {
    fn label(&self) -> String;
    fn complete<'a>(&'a self, request: Completion<'a>) -> CompletionFuture<'a>;

    fn complete_within<'a>(
        &'a self,
        scope: Option<&'a lattice_harness_api::exec::ExecContext>,
        request: Completion<'a>,
    ) -> CompletionFuture<'a> {
        let _ = scope;
        self.complete(request)
    }

    /// Like [`Self::complete_within`], with a GBNF grammar the answer should follow. A transport
    /// that can't hold its model to one answers freely, so the caller has to read the answer
    /// strictly either way.
    fn constrained<'a>(
        &'a self,
        scope: Option<&'a lattice_harness_api::exec::ExecContext>,
        request: Completion<'a>,
        grammar: &'a str,
    ) -> CompletionFuture<'a> {
        let _ = grammar;
        self.complete_within(scope, request)
    }

    fn for_run(
        &self,
        _scope: &lattice_harness_api::exec::ExecContext,
        _models: &[Option<&str>],
        _network_mode: Option<&str>,
    ) -> Result<Option<std::sync::Arc<dyn CompletionTransport>>, WorkerError> {
        Ok(None)
    }

    fn local_only(&self, _scope: Option<&lattice_harness_api::exec::ExecContext>) -> bool {
        false
    }

    fn available(&self, model_id: Option<&str>) -> bool {
        let _ = model_id;
        true
    }
}

pub const DIRECT_ENDPOINT_ENV: &str = "LATTICEAI_AGENT_LLM_ENDPOINT";
pub const DIRECT_MODEL_ENV: &str = "LATTICEAI_AGENT_LLM_MODEL";
pub const DIRECT_KEY_ENV: &str = "LATTICEAI_AGENT_LLM_API_KEY";

pub fn apply_prefix(prefix: &str, text: &str) -> String {
    if prefix.is_empty() {
        return text.to_string();
    }
    let stripped = text.trim_start();
    if stripped.starts_with(prefix) {
        return stripped.to_string();
    }
    format!("{prefix}{text}")
}

#[derive(Clone)]
pub struct OpenAiCompatTransport {
    endpoint: String,
    model: String,
    api_key: Option<String>,
    client: lattice_egress::Client,
}

impl std::fmt::Debug for OpenAiCompatTransport {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("OpenAiCompatTransport")
            .field("endpoint", &self.endpoint)
            .field("model", &self.model)
            .field("api_key", &self.api_key.as_ref().map(|_| "[redacted]"))
            .finish()
    }
}

impl OpenAiCompatTransport {
    pub fn new(
        endpoint: &str,
        model: &str,
        api_key: Option<String>,
    ) -> Result<Self, lattice_egress::http_client::HttpClientError> {
        let client = lattice_egress::http_client::HttpClientSpec::new(
            lattice_egress::http_client::HttpPurpose::ModelProvider,
        )
        .build()?
        .for_origin(endpoint.trim());
        Ok(Self {
            endpoint: endpoint.trim().trim_end_matches('/').to_string(),
            model: model.trim().to_string(),
            api_key: api_key.filter(|key| !key.trim().is_empty()),
            client,
        })
    }

    pub fn from_env() -> Option<Self> {
        let endpoint = std::env::var(DIRECT_ENDPOINT_ENV).ok()?;
        let model = std::env::var(DIRECT_MODEL_ENV).ok()?;
        if endpoint.trim().is_empty() || model.trim().is_empty() {
            return None;
        }
        Self::new(&endpoint, &model, std::env::var(DIRECT_KEY_ENV).ok()).ok()
    }

    pub(crate) fn body(&self, request: &Completion<'_>) -> Value {
        let mut messages = Vec::with_capacity(request.history.len() + 3);
        messages.push(json!({"role": "system", "content": request.context}));
        messages.extend(
            request
                .history
                .iter()
                .map(|turn| json!({"role": turn.role_name(), "content": turn.content})),
        );
        messages.push(json!({"role": "user", "content": request.message}));
        if !request.prefix.is_empty() {
            messages.push(json!({"role": "assistant", "content": request.prefix}));
        }
        let mut body = json!({
            "model": request.model_id.filter(|id| !id.trim().is_empty()).unwrap_or(&self.model),
            "messages": messages,
            "max_tokens": request.max_tokens,
            "temperature": request.temperature,
            "stream": false,
        });
        let stops: Vec<&str> = request
            .stop
            .iter()
            .copied()
            .filter(|s| !s.is_empty())
            .collect();
        if !stops.is_empty() {
            body["stop"] = json!(stops);
        }
        body
    }
}

impl CompletionTransport for OpenAiCompatTransport {
    fn label(&self) -> String {
        format!("openai-compat:{}", self.model)
    }

    fn complete<'a>(&'a self, request: Completion<'a>) -> CompletionFuture<'a> {
        Box::pin(async move {
            let url = format!("{}/chat/completions", self.endpoint);
            let payload = serde_json::to_vec(&self.body(&request))
                .map_err(|error| WorkerError(error.to_string()))?;
            let mut call = self
                .client
                .post(&url)
                .header("content-type", "application/json")
                .body(payload);
            if let Some(key) = &self.api_key {
                call = call.bearer_auth(key);
            }
            let response = call
                .send()
                .await
                .map_err(|error| WorkerError(format!("direct completion unreachable: {error}")))?;
            let status = response.status().as_u16();
            let bytes = response
                .bytes()
                .await
                .map_err(|error| WorkerError(format!("direct completion unreadable: {error}")))?;
            let value: Value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
            if status != 200 {
                return Err(WorkerError(format!(
                    "direct completion answered {status}: {}",
                    detail_of(&value)
                )));
            }
            let text = value["choices"][0]["message"]["content"]
                .as_str()
                .ok_or_else(|| {
                    WorkerError("direct completion returned no message content".into())
                })?;
            Ok(apply_prefix(request.prefix, text))
        })
    }
}

#[derive(Debug, Clone)]
pub struct WorkerClient {
    transport: lattice_egress::worker::WorkerSeamClient,
    stream: Option<tokio::sync::mpsc::Sender<String>>,
    direct: Option<std::sync::Arc<dyn CompletionTransport>>,
    exec: Option<lattice_harness_api::exec::ExecContext>,
    ticket: Option<Ticket>,
}

impl WorkerClient {
    pub fn new(origin: impl AsRef<str>) -> Self {
        Self::with_seam(
            lattice_egress::worker::WorkerSeamClient::new(origin)
                .expect("default worker transport configuration"),
        )
    }

    pub fn with_client(origin: impl AsRef<str>, client: lattice_egress::Client) -> Self {
        Self::with_seam(lattice_egress::worker::WorkerSeamClient::with_client(
            client, origin,
        ))
    }

    pub fn with_seam(transport: lattice_egress::worker::WorkerSeamClient) -> Self {
        Self {
            transport,
            stream: None,
            direct: None,
            exec: None,
            ticket: None,
        }
    }

    pub fn with_direct_completion(
        mut self,
        transport: std::sync::Arc<dyn CompletionTransport>,
    ) -> Self {
        self.direct = Some(transport);
        self
    }

    pub fn with_inference(
        self,
        label: impl Into<String>,
        port: std::sync::Arc<dyn lattice_harness_api::exec::InferencePort>,
    ) -> Self {
        self.with_direct_completion(std::sync::Arc::new(
            super::gateway_wire::GatewayCompletionTransport::new(label, port),
        ))
    }

    pub fn within(mut self, exec: lattice_harness_api::exec::ExecContext) -> Self {
        if let Some(port) = &exec.ports().inference {
            self = self.with_inference("agent", std::sync::Arc::clone(port));
        }
        self.exec = Some(exec);
        self
    }

    /// Ends the run as soon as its owner interrupts it.
    pub fn interruptible(mut self, ticket: Ticket) -> Self {
        self.ticket = Some(ticket);
        self
    }

    fn is_interrupted(&self) -> bool {
        self.ticket.as_ref().is_some_and(Ticket::is_over)
    }

    pub fn exec(&self) -> Option<&lattice_harness_api::exec::ExecContext> {
        self.exec.as_ref()
    }

    pub fn with_direct_completion_from_env(self) -> Self {
        match OpenAiCompatTransport::from_env() {
            Some(transport) => self.with_direct_completion(std::sync::Arc::new(transport)),
            None => self,
        }
    }

    pub fn completion_route(&self) -> String {
        match &self.direct {
            Some(transport) => format!("direct:{}", transport.label()),
            None => "worker:/agent/llm".into(),
        }
    }

    pub(crate) fn with_stream(mut self, stream: tokio::sync::mpsc::Sender<String>) -> Self {
        self.stream = Some(stream);
        self
    }

    pub(crate) fn disconnected(&self) -> bool {
        self.stream
            .as_ref()
            .is_some_and(tokio::sync::mpsc::Sender::is_closed)
            || self.is_interrupted()
    }

    pub(crate) async fn until_disconnect<T>(
        &self,
        wait: impl std::future::Future<Output = T>,
    ) -> Option<T> {
        let ended = async {
            match &self.exec {
                Some(exec) => match exec.deadline() {
                    Some(deadline) => tokio::select! {
                        _ = exec.cancelled() => (),
                        _ = tokio::time::sleep_until(deadline.into()) => (),
                    },
                    None => exec.cancelled().await,
                },
                None => std::future::pending::<()>().await,
            }
        };
        let interrupted = async {
            match &self.ticket {
                Some(ticket) => ticket.over().await,
                None => std::future::pending().await,
            }
        };
        let cancelled = async {
            tokio::select! {
                () = ended => (),
                () = interrupted => (),
            }
        };
        if let Some(stream) = &self.stream {
            tokio::select! {
                biased;
                _ = stream.closed() => None,
                _ = cancelled => None,
                result = wait => Some(result),
            }
        } else {
            tokio::select! {
                biased;
                _ = cancelled => None,
                result = wait => Some(result),
            }
        }
    }

    pub(crate) fn check_run(&self) -> Result<(), WorkerError> {
        if self.is_interrupted() {
            return Err(WorkerError(super::interruptions::INTERRUPTED.into()));
        }
        if let Some(exec) = &self.exec {
            if exec.is_cancelled() {
                return Err(WorkerError("Agent run was cancelled.".into()));
            }
            exec.check()
                .map_err(|error| WorkerError(error.to_string()))?;
        }
        Ok(())
    }

    fn interrupted(&self) -> WorkerError {
        self.check_run()
            .err()
            .unwrap_or_else(|| WorkerError("Agent stream disconnected.".into()))
    }

    pub(crate) async fn check_fallback(&self, models: &[Option<&str>]) -> Result<(), WorkerError> {
        let Some(direct) = &self.direct else {
            return Ok(());
        };
        if direct.available(None) || !direct.local_only(self.exec.as_ref()) {
            return Ok(());
        }
        let Ok(snapshot) = self.transport.get_json("/models").await else {
            return Ok(());
        };
        let Some(external) = snapshot["external_models"].as_array() else {
            return Ok(());
        };
        for requested in models {
            let selected = requested
                .map(str::trim)
                .filter(|id| !id.is_empty())
                .or_else(|| snapshot["current"].as_str());
            if let Some(id) = selected {
                let prefix = format!("{id}::");
                if external
                    .iter()
                    .filter_map(Value::as_str)
                    .any(|key| key == id || key.starts_with(&prefix))
                {
                    return Err(WorkerError(
                        "The network policy does not permit this request to an external model."
                            .into(),
                    ));
                }
            }
        }
        Ok(())
    }

    pub fn origin(&self) -> &str {
        self.transport.origin()
    }

    async fn post(&self, path: &str, body: Value) -> Result<(u16, Value), String> {
        self.transport
            .post_json_status(path, &body)
            .await
            .map_err(|error| error.to_string())
    }

    /// Asks for an answer that follows a GBNF grammar where the model's engine can hold it to one.
    /// Whoever calls this has to read the answer strictly, because not every engine can.
    pub async fn constrained(
        &self,
        request: Completion<'_>,
        grammar: &str,
    ) -> Result<String, WorkerError> {
        let direct = self
            .direct
            .as_ref()
            .filter(|direct| direct.available(request.model_id));
        let Some(direct) = direct else {
            return self.llm(request).await;
        };
        self.check_run()?;
        self.until_disconnect(direct.constrained(self.exec.as_ref(), request, grammar))
            .await
            .ok_or_else(|| self.interrupted())?
    }

    pub async fn llm(&self, request: Completion<'_>) -> Result<String, WorkerError> {
        self.check_run()?;
        if let Some(direct) = self
            .direct
            .as_ref()
            .filter(|direct| direct.available(request.model_id))
        {
            return self
                .until_disconnect(direct.complete_within(self.exec.as_ref(), request))
                .await
                .ok_or_else(|| self.interrupted())?;
        }
        let mut body = json!({
            "message": request.message,
            "context": request.context,
            "max_tokens": request.max_tokens,
            "temperature": request.temperature,
        });
        if self
            .direct
            .as_ref()
            .is_some_and(|direct| direct.local_only(self.exec.as_ref()))
        {
            body["local_only"] = json!(true);
        }
        if let Some(model_id) = request.model_id {
            body["model_id"] = json!(model_id);
        }
        if !request.stop.is_empty() {
            body["stop"] = json!(request.stop);
        }
        if !request.prefix.is_empty() {
            body["prefix"] = json!(request.prefix);
        }
        if !request.history.is_empty() {
            body["history"] = json!(request.history);
        }
        let (status, value) = self
            .until_disconnect(self.post("/agent/llm", body))
            .await
            .ok_or_else(|| self.interrupted())?
            .map_err(WorkerError)?;
        if status != 200 {
            return Err(WorkerError(format!(
                "worker seam /agent/llm answered {status}: {}",
                detail_of(&value)
            )));
        }
        match value.get("text") {
            Some(Value::String(text)) => Ok(text.clone()),
            Some(other) => Ok(lattice_base::pystr::py_str(other)),
            None => Err(WorkerError(
                "worker seam /agent/llm returned no text field".into(),
            )),
        }
    }
}

fn detail_of(value: &Value) -> String {
    match value.get("detail") {
        Some(detail) => lattice_base::pystr::py_str(detail),
        None => lattice_base::pystr::py_str(value),
    }
}

#[cfg(test)]
#[path = "worker_scope_tests.rs"]
mod scope_tests;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_origin_is_normalised_once() {
        assert_eq!(
            WorkerClient::new("http://127.0.0.1:4825/").origin(),
            "http://127.0.0.1:4825"
        );
        assert_eq!(
            WorkerClient::new("http://127.0.0.1:4825").origin(),
            "http://127.0.0.1:4825"
        );
    }

    #[tokio::test]
    async fn an_unreachable_worker_is_an_outcome_not_a_panic() {
        let client = WorkerClient::new("http://127.0.0.1:1");
        assert!(client
            .llm(Completion {
                model_id: None,
                message: "m",
                context: "c",
                history: &[],
                max_tokens: 16,
                temperature: 0.1,
                stop: &[],
                prefix: "",
            })
            .await
            .is_err());
    }

    #[tokio::test]
    async fn the_optional_fields_are_sent_only_when_they_carry_something() {
        use std::sync::{Arc, Mutex};
        let seen: Arc<Mutex<Vec<Value>>> = Arc::new(Mutex::new(Vec::new()));
        let sink = Arc::clone(&seen);
        let app = axum::Router::new().route(
            "/agent/llm",
            axum::routing::post(move |axum::Json(body): axum::Json<Value>| {
                let sink = Arc::clone(&sink);
                async move {
                    sink.lock().expect("lock").push(body);
                    axum::Json(json!({"text": "ok"}))
                }
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind");
        let origin = format!("http://{}", listener.local_addr().expect("addr"));
        tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        let client = WorkerClient::new(&origin);

        let bare = Completion {
            model_id: None,
            message: "m",
            context: "c",
            history: &[],
            max_tokens: 16,
            temperature: 0.1,
            stop: &[],
            prefix: "",
        };
        client.llm(bare.clone()).await.expect("bare");
        client
            .llm(Completion {
                model_id: Some("some/model"),
                stop: &["\n"],
                prefix: "{\"thoughts\": \"",
                ..bare
            })
            .await
            .expect("full");
        let turns = vec![
            TurnMessage::user("User request: write"),
            TurnMessage::assistant("{\"action\":\"list_dir\"}"),
        ];
        client
            .llm(Completion {
                history: &turns,
                ..bare
            })
            .await
            .expect("staged");

        let bodies = seen.lock().expect("lock").clone();
        assert_eq!(bodies[0].get("history"), None, "an empty history is absent");
        assert_eq!(
            bodies[2]["history"],
            json!([
                {"role": "user", "content": "User request: write"},
                {"role": "assistant", "content": "{\"action\":\"list_dir\"}"},
            ])
        );
        assert_eq!(bodies[0].get("prefix"), None, "an empty prefix is absent");
        assert_eq!(bodies[0].get("stop"), None);
        assert_eq!(bodies[0].get("model_id"), None);
        assert_eq!(bodies[1]["prefix"], json!("{\"thoughts\": \""));
        assert_eq!(bodies[1]["stop"], json!(["\n"]));
        assert_eq!(bodies[1]["model_id"], json!("some/model"));
    }

    #[test]
    fn a_fastapi_detail_is_preferred_over_the_raw_body() {
        assert_eq!(detail_of(&json!({"detail": "blocked"})), "blocked");
        assert_eq!(detail_of(&json!({"other": 1})), "{'other': 1}");
        assert_eq!(detail_of(&Value::Null), "None");
    }

    #[test]
    fn a_prefix_is_applied_once_the_way_the_python_router_applies_it() {
        assert_eq!(apply_prefix("", "x"), "x");
        assert_eq!(apply_prefix("{\"a", "  {\"a\": 1}"), "{\"a\": 1}");
        assert_eq!(apply_prefix("{\"a", "\": 1}"), "{\"a\": 1}");
        let transport =
            OpenAiCompatTransport::new("http://h/v1/", "m", Some("k".into())).expect("transport");
        assert!(!format!("{transport:?}").contains("\"k\""));
        assert_eq!(transport.label(), "openai-compat:m");
    }

    #[tokio::test]
    async fn a_direct_transport_answers_without_ever_calling_agent_llm() {
        use std::sync::{Arc, Mutex};
        let seen: Arc<Mutex<Vec<(String, Value)>>> = Arc::new(Mutex::new(Vec::new()));
        let sink = Arc::clone(&seen);
        let app = axum::Router::new()
            .route(
                "/v1/chat/completions",
                axum::routing::post(
                    move |headers: axum::http::HeaderMap, axum::Json(body): axum::Json<Value>| {
                        let sink = Arc::clone(&sink);
                        async move {
                            let auth = headers
                                .get("authorization")
                                .and_then(|v| v.to_str().ok())
                                .unwrap_or_default()
                                .to_string();
                            sink.lock().expect("lock").push((auth, body));
                            axum::Json(json!({"choices": [{"message": {"content": "\"done\"}"}}]}))
                        }
                    },
                ),
            )
            .route(
                "/agent/llm",
                axum::routing::post(|| async { (axum::http::StatusCode::IM_A_TEAPOT, "no") }),
            );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind");
        let origin = format!("http://{}", listener.local_addr().expect("addr"));
        tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        let transport = OpenAiCompatTransport::new(
            &format!("{origin}/v1"),
            "local-model",
            Some("sk-test".into()),
        )
        .expect("transport");
        let client = WorkerClient::new(&origin).with_direct_completion(Arc::new(transport));
        assert_eq!(
            client.completion_route(),
            "direct:openai-compat:local-model"
        );
        let text = client
            .llm(Completion {
                model_id: None,
                message: "m",
                context: "sys",
                history: &[],
                max_tokens: 32,
                temperature: 0.1,
                stop: &["\n\n"],
                prefix: "{\"thoughts\": ",
            })
            .await
            .expect("direct");
        assert_eq!(text, "{\"thoughts\": \"done\"}");
        let (auth, body) = seen.lock().expect("lock")[0].clone();
        assert_eq!(auth, "Bearer sk-test");
        assert_eq!(body["model"], "local-model");
        assert_eq!(body["messages"][2]["role"], "assistant");
        assert_eq!(body["stop"], json!(["\n\n"]));
        assert_eq!(
            WorkerClient::new(&origin).completion_route(),
            "worker:/agent/llm"
        );
    }

    #[test]
    fn the_seam_env_name_is_the_one_the_host_injects() {
        assert_eq!(SEAM_ENV, "LATTICEAI_AGENT_TOOL_SEAM");
    }

    #[test]
    fn completion_converts_into_inference_request_preserving_wire_fields() {
        let completion = Completion {
            model_id: Some("local-9b"),
            message: "Execute the next step.",
            context: "System rules",
            history: &[],
            max_tokens: 512,
            temperature: 0.15,
            stop: &["\n\n", ""],
            prefix: "{",
        };
        let req = lattice_harness_api::exec::InferenceRequest::from(&completion);
        assert_eq!(req.model.as_ref().map(|m| m.as_str()), Some("local-9b"));
        assert_eq!(req.segments.len(), 2);
        assert_eq!(req.segments[0].message.joined_text(), "System rules");
        assert_eq!(
            req.segments[1].message.joined_text(),
            "Execute the next step."
        );
        assert_eq!(req.max_tokens, 512);
        assert_eq!(req.stop, vec!["\n\n".to_string()]);
        assert_eq!(req.prefill, "{");
    }
}

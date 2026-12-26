use std::future::Future;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use lattice_egress::http_client::{HttpClientSpec, HttpPurpose};
use lattice_egress::{Client, RequestBuilder, Response, StatusCode};
use lattice_harness_api::ids::{ModelId, ToolCallId};
use lattice_harness_api::model::{
    Constraint, GenerationResponse, ModelCapabilityProfile, StopReason, TokenSink, TokenUsage,
    ToolCall, ToolSpec,
};
use lattice_harness_api::security::{ProcessRole, SecretRef, SecretStore, SecretValue};
use lattice_harness_api::{HarnessError, HarnessResult};
use serde_json::{Map, Value};

const ERROR_BODY_CHARS: usize = 300;

#[derive(Clone)]
pub struct ApiKey {
    pub store: Arc<dyn SecretStore>,
    pub secret: SecretRef,
}

impl ApiKey {
    pub fn new(store: Arc<dyn SecretStore>, secret: SecretRef) -> Self {
        Self { store, secret }
    }

    pub async fn resolve(&self) -> HarnessResult<SecretValue> {
        self.store
            .get(ProcessRole::ModelBackend, &self.secret)
            .await
    }
}

#[derive(Clone)]
pub struct HttpBackendConfig {
    pub base_url: String,
    pub wire_model: String,
    pub profile: ModelCapabilityProfile,
    pub api_key: Option<ApiKey>,
    pub connect_timeout_ms: u64,
    pub context_tokens: Option<u32>,
}

impl HttpBackendConfig {
    pub fn new(base_url: impl Into<String>, profile: ModelCapabilityProfile) -> Self {
        Self {
            base_url: base_url.into(),
            wire_model: profile.model_id.as_str().to_string(),
            profile,
            api_key: None,
            connect_timeout_ms: 5_000,
            context_tokens: None,
        }
    }

    pub fn with_wire_model(mut self, wire_model: impl Into<String>) -> Self {
        self.wire_model = wire_model.into();
        self
    }

    pub fn with_api_key(mut self, api_key: ApiKey) -> Self {
        self.api_key = Some(api_key);
        self
    }

    pub fn with_context_tokens(mut self, tokens: u32) -> Self {
        self.context_tokens = (tokens > 0).then_some(tokens);
        self
    }
}

pub struct HttpCore {
    pub backend: &'static str,
    pub client: Client,
    pub base_url: String,
}

impl HttpCore {
    pub fn new(
        backend: &'static str,
        base_url: &str,
        connect_timeout_ms: u64,
    ) -> HarnessResult<Self> {
        let client = build_client(HttpPurpose::ModelProvider, connect_timeout_ms)?;
        Ok(Self {
            backend,
            client: client.for_origin(base_url),
            base_url: base_url.trim_end_matches('/').to_string(),
        })
    }

    /// A core that only reads files, from the hosts its caller checks.
    pub fn for_downloads(backend: &'static str, connect_timeout_ms: u64) -> HarnessResult<Self> {
        Ok(Self {
            backend,
            client: build_client(HttpPurpose::ModelDownload, connect_timeout_ms)?,
            base_url: String::new(),
        })
    }

    pub fn url(&self, path: &str) -> String {
        format!("{}{}", self.base_url, path)
    }

    pub async fn send(
        &self,
        builder: RequestBuilder,
        constraint_fields: &[&str],
    ) -> HarnessResult<Response> {
        let response = builder
            .send()
            .await
            .map_err(|error| transport_error(self.backend, &error))?;
        let status = response.status();
        if status.is_success() {
            return Ok(response);
        }
        let body = response.text().await.unwrap_or_default();
        Err(status_error(self.backend, status, &body, constraint_fields))
    }

    pub async fn json(
        &self,
        builder: RequestBuilder,
        constraint_fields: &[&str],
    ) -> HarnessResult<Value> {
        let response = self.send(builder, constraint_fields).await?;
        read_json(self.backend, response).await
    }
}

fn build_client(purpose: HttpPurpose, connect_timeout_ms: u64) -> HarnessResult<Client> {
    HttpClientSpec::new(purpose)
        .connect_timeout(Duration::from_millis(connect_timeout_ms.max(1)))
        .build()
        .map_err(|error| HarnessError::internal(error.to_string()))
}

pub async fn read_json(backend: &str, response: Response) -> HarnessResult<Value> {
    let bytes = response
        .bytes()
        .await
        .map_err(|error| transport_error(backend, &error.into()))?;
    serde_json::from_slice(&bytes).map_err(|error| {
        HarnessError::backend(backend, format!("response is not JSON: {error}"), false)
    })
}

pub fn transport_error(backend: &str, error: &lattice_egress::Error) -> HarnessError {
    if let Some(denied) = error.denied() {
        return HarnessError::denied("egress", denied.to_string());
    }
    if error.is_builder() {
        return HarnessError::invalid(format!("{backend} request: {error}"));
    }
    if error.is_decode() {
        return HarnessError::backend(backend, format!("undecodable response: {error}"), false);
    }
    let kind = if error.is_timeout() {
        "timed out"
    } else if error.is_connect() {
        "connection failed"
    } else {
        "transport failure"
    };
    HarnessError::backend(backend, format!("{kind}: {error}"), true)
}

pub fn status_error(
    backend: &str,
    status: StatusCode,
    body: &str,
    constraint_fields: &[&str],
) -> HarnessError {
    let snippet: String = body.chars().take(ERROR_BODY_CHARS).collect();
    let code = status.as_u16();
    if matches!(code, 400 | 422 | 501) && !constraint_fields.is_empty() {
        let lower = body.to_ascii_lowercase();
        if let Some(field) = constraint_fields
            .iter()
            .find(|field| lower.contains(*field))
        {
            return HarnessError::unsupported(format!(
                "{backend} rejected the output constraint ({field}): HTTP {code} {snippet}"
            ));
        }
    }
    let transient = code == 408 || code == 429 || status.is_server_error();
    HarnessError::backend(backend, format!("HTTP {code}: {snippet}"), transient)
}

pub async fn with_deadline<T, F>(operation: &str, timeout_ms: u64, future: F) -> HarnessResult<T>
where
    F: Future<Output = HarnessResult<T>>,
{
    if timeout_ms == 0 {
        return future.await;
    }
    match tokio::time::timeout(Duration::from_millis(timeout_ms), future).await {
        Ok(result) => result,
        Err(_) => Err(HarnessError::Timeout {
            operation: operation.to_string(),
            millis: timeout_ms,
        }),
    }
}

pub fn elapsed_ms(started: Instant) -> u64 {
    u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX)
}

pub fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX))
        .unwrap_or(0)
}

pub fn ensure_prefill(prefill: &str, text: String) -> String {
    if prefill.is_empty() || text.starts_with(prefill) {
        text
    } else {
        format!("{prefill}{text}")
    }
}

pub fn parse_arguments(raw: &Value) -> HarnessResult<Value> {
    match raw {
        Value::Object(_) => Ok(raw.clone()),
        Value::Null => Ok(Value::Object(Map::new())),
        Value::String(text) if text.trim().is_empty() => Ok(Value::Object(Map::new())),
        Value::String(text) => match serde_json::from_str::<Value>(text) {
            Ok(parsed) if parsed.is_object() => Ok(parsed),
            Ok(_) => Err(HarnessError::ModelOutput {
                detail: "tool call arguments are not a JSON object".to_string(),
            }),
            Err(error) => Err(HarnessError::ModelOutput {
                detail: format!("tool call arguments are not valid JSON: {error}"),
            }),
        },
        _ => Err(HarnessError::ModelOutput {
            detail: "tool call arguments are not a JSON object".to_string(),
        }),
    }
}

pub fn tool_call(
    id: Option<&str>,
    index: usize,
    name: &str,
    raw: &Value,
) -> HarnessResult<ToolCall> {
    let name = name.trim();
    if name.is_empty() {
        return Err(HarnessError::ModelOutput {
            detail: "tool call without a name".to_string(),
        });
    }
    let id = id
        .map(str::trim)
        .filter(|id| !id.is_empty())
        .map_or_else(|| format!("call_{index}"), str::to_string);
    Ok(ToolCall {
        id: ToolCallId::new(id),
        name: name.to_string(),
        arguments: parse_arguments(raw)?,
    })
}

pub fn data_url(handle: &str) -> Option<(String, String)> {
    let rest = handle.strip_prefix("data:")?;
    let (meta, payload) = rest.split_once(',')?;
    let media = meta.strip_suffix(";base64")?;
    if media.is_empty() || payload.is_empty() {
        return None;
    }
    Some((media.to_string(), payload.to_string()))
}

pub fn image_unsupported(backend: &str) -> HarnessError {
    HarnessError::unsupported(format!(
        "{backend} needs images as base64 data URLs; unresolved image handles are not sent"
    ))
}

pub fn u64_at(value: &Value, path: &[&str]) -> u64 {
    let mut current = value;
    for key in path {
        match current.get(key) {
            Some(next) => current = next,
            None => return 0,
        }
    }
    current.as_u64().unwrap_or(0)
}

pub struct LineBuffer {
    pending: Vec<u8>,
}

impl LineBuffer {
    pub fn new() -> Self {
        Self {
            pending: Vec::new(),
        }
    }

    pub fn push(&mut self, chunk: &[u8]) -> Vec<String> {
        self.pending.extend_from_slice(chunk);
        let mut lines = Vec::new();
        while let Some(position) = self.pending.iter().position(|byte| *byte == b'\n') {
            let line: Vec<u8> = self.pending.drain(..=position).collect();
            let text = String::from_utf8_lossy(&line[..line.len() - 1]);
            lines.push(text.trim_end_matches('\r').to_string());
        }
        lines
    }

    pub fn finish(&mut self) -> Option<String> {
        if self.pending.is_empty() {
            return None;
        }
        let text = String::from_utf8_lossy(&self.pending).trim().to_string();
        self.pending.clear();
        (!text.is_empty()).then_some(text)
    }
}

impl Default for LineBuffer {
    fn default() -> Self {
        Self::new()
    }
}

pub async fn for_each_line<F>(
    backend: &str,
    mut response: Response,
    mut on_line: F,
) -> HarnessResult<()>
where
    F: FnMut(&str) -> HarnessResult<bool>,
{
    let mut buffer = LineBuffer::new();
    loop {
        let chunk = response
            .chunk()
            .await
            .map_err(|error| transport_error(backend, &error.into()))?;
        let Some(chunk) = chunk else {
            break;
        };
        for line in buffer.push(&chunk) {
            if !on_line(&line)? {
                return Ok(());
            }
        }
    }
    if let Some(line) = buffer.finish() {
        on_line(&line)?;
    }
    Ok(())
}

pub fn sse_data(line: &str) -> Option<&str> {
    line.strip_prefix("data:").map(str::trim)
}

pub struct Outcome {
    pub text: String,
    pub tool_calls: Vec<ToolCall>,
    pub stop_reason: StopReason,
    pub usage: TokenUsage,
}

impl Outcome {
    pub fn into_response(
        self,
        model: ModelId,
        prefill: &str,
        started: Instant,
    ) -> GenerationResponse {
        let stop_reason = if self.tool_calls.is_empty() {
            self.stop_reason
        } else {
            StopReason::ToolUse
        };
        GenerationResponse {
            model,
            text: ensure_prefill(prefill, self.text),
            tool_calls: self.tool_calls,
            stop_reason,
            usage: self.usage,
            latency_ms: elapsed_ms(started),
        }
    }
}

pub fn emit_prefill(sink: Option<&Arc<dyn TokenSink>>, prefill: &str) {
    if let Some(sink) = sink {
        if !prefill.is_empty() {
            sink.on_text(prefill);
        }
    }
}

pub fn require_prefill_support(
    backend: &str,
    profile: &ModelCapabilityProfile,
    prefill: &str,
) -> HarnessResult<()> {
    if prefill.is_empty() || profile.supports_prefill {
        Ok(())
    } else {
        Err(HarnessError::unsupported(format!(
            "{backend} profile for {} does not support assistant prefill",
            profile.model_id
        )))
    }
}

pub fn require_native_tools(
    backend: &str,
    profile: &ModelCapabilityProfile,
    tools: &[ToolSpec],
) -> HarnessResult<()> {
    if tools.is_empty() || profile.native_tool_calling {
        Ok(())
    } else {
        Err(HarnessError::unsupported(format!(
            "{backend} profile for {} does not support native tool calling",
            profile.model_id
        )))
    }
}

pub fn constraint_label(constraint: &Constraint) -> &'static str {
    match constraint {
        Constraint::None => "none",
        Constraint::JsonSchema { .. } => "json_schema",
        Constraint::Gbnf { .. } => "gbnf",
        Constraint::Regex { .. } => "regex",
    }
}

pub fn unsupported_constraint(backend: &str, constraint: &Constraint) -> HarnessError {
    HarnessError::unsupported(format!(
        "{backend} cannot honour a {} output constraint",
        constraint_label(constraint)
    ))
}

pub fn constraint_fields<'a>(constraint: &Constraint, fields: &'a [&'a str]) -> &'a [&'a str] {
    if matches!(constraint, Constraint::None) {
        &[]
    } else {
        fields
    }
}

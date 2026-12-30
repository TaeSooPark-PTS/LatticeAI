use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Arc;
use std::time::Instant;

use lattice_egress::header::HeaderName;
use lattice_egress::RequestBuilder;
use lattice_harness_api::model::{
    BackendHealth, ChatMessage, Constraint, ContentPart, GenerationRequest, GenerationResponse,
    GrammarKind, ModelBackend, ModelCapabilityProfile, PrewarmReport, PromptCaching, Role,
    StopReason, TokenSink, TokenUsage,
};
use lattice_harness_api::{BoxFuture, HarnessError, HarnessResult};
use serde_json::{json, Map, Value};

use crate::http::{
    constraint_fields, data_url, elapsed_ms, emit_prefill, for_each_line, image_unsupported,
    require_native_tools, require_prefill_support, sse_data, tool_call, u64_at,
    unsupported_constraint, with_deadline, ApiKey, HttpBackendConfig, HttpCore, Outcome,
};
use crate::openai_compat::InFlight;
use crate::render::{coalesce, observation_text, prepare_messages, text_of, with_prefill};

const BACKEND: &str = "anthropic";
const API_VERSION_HEADER: &str = "2023-06-01";
const CONSTRAINT_FIELDS: &[&str] = &["output_config", "output_format", "format", "schema"];

pub struct AnthropicBackend {
    config: HttpBackendConfig,
    api_key: ApiKey,
    core: HttpCore,
    in_flight: AtomicU32,
}

fn block(part: &ContentPart) -> HarnessResult<Value> {
    Ok(match part {
        ContentPart::Text { text } => json!({"type": "text", "text": text}),
        ContentPart::Image { handle, .. } => {
            let (media, data) = data_url(handle).ok_or_else(|| image_unsupported(BACKEND))?;
            json!({"type": "image", "source": {"type": "base64", "media_type": media, "data": data}})
        }
        ContentPart::ToolCall { call } => json!({
            "type": "tool_use",
            "id": call.id.as_str(),
            "name": call.name,
            "input": call.arguments,
        }),
        ContentPart::ToolResult {
            call_id,
            content,
            is_error,
        } => json!({
            "type": "tool_result",
            "tool_use_id": call_id.as_str(),
            "content": content,
            "is_error": is_error,
        }),
    })
}

fn marks(messages: &[ChatMessage], profile: &ModelCapabilityProfile) -> Vec<bool> {
    let mut marks = vec![false; messages.len()];
    let PromptCaching::ExplicitBreakpoints { max_breakpoints } = profile.prompt_caching else {
        return marks;
    };
    let mut remaining = usize::from(max_breakpoints);
    for (index, message) in messages.iter().enumerate().rev() {
        if remaining == 0 {
            break;
        }
        if message.cache_breakpoint {
            marks[index] = true;
            remaining -= 1;
        }
    }
    marks
}

fn mark_last(blocks: &mut [Value]) {
    if let Some(last) = blocks.last_mut() {
        last["cache_control"] = json!({"type": "ephemeral"});
    }
}

pub fn wire_conversation(
    profile: &ModelCapabilityProfile,
    messages: &[ChatMessage],
) -> HarnessResult<(Vec<Value>, Vec<Value>)> {
    let leading = messages
        .iter()
        .take_while(|message| message.role == Role::System)
        .count();
    let rest: Vec<ChatMessage> = messages[leading..]
        .iter()
        .map(|message| {
            let mut mapped = message.clone();
            if mapped.role == Role::Tool || mapped.role == Role::System {
                mapped.role = Role::User;
            }
            if !profile.tool_role {
                mapped.parts = mapped
                    .parts
                    .into_iter()
                    .map(|part| match part {
                        ContentPart::ToolResult {
                            content, is_error, ..
                        } => ContentPart::Text {
                            text: observation_text(&content, is_error),
                        },
                        other => other,
                    })
                    .collect();
            }
            mapped
        })
        .collect();
    let mut ordered: Vec<ChatMessage> = messages[..leading].to_vec();
    ordered.extend(coalesce(rest));
    let flags = marks(&ordered, profile);
    let mut system = Vec::new();
    let mut conversation = Vec::new();
    for (message, cached) in ordered.iter().zip(flags) {
        let mut blocks = if message.role == Role::System {
            vec![json!({"type": "text", "text": text_of(message)})]
        } else {
            let mut blocks = Vec::new();
            for part in &message.parts {
                blocks.push(block(part)?);
            }
            blocks
        };
        if cached {
            mark_last(&mut blocks);
        }
        if message.role == Role::System {
            system.extend(blocks);
        } else {
            let role = if message.role == Role::Assistant {
                "assistant"
            } else {
                "user"
            };
            conversation.push(json!({"role": role, "content": blocks}));
        }
    }
    Ok((system, conversation))
}

fn stop_reason(reason: Option<&str>) -> StopReason {
    match reason {
        Some("tool_use") => StopReason::ToolUse,
        Some("max_tokens") => StopReason::MaxTokens,
        Some("stop_sequence") => StopReason::StopSequence,
        Some("pause_turn") => StopReason::PauseTurn,
        Some("server_timeout") => StopReason::ServerTimeout,
        Some("refusal") => StopReason::Error,
        _ => StopReason::EndTurn,
    }
}

fn is_incomplete_event(event: &Value) -> bool {
    event.get("incomplete").and_then(Value::as_bool) == Some(true)
        || event
            .get("delta")
            .and_then(|d| d.get("incomplete"))
            .and_then(Value::as_bool)
            == Some(true)
        || event
            .get("content_block")
            .and_then(|b| b.get("incomplete"))
            .and_then(Value::as_bool)
            == Some(true)
}

fn extract_resumption(event: &Value) -> Option<Value> {
    let from_delta = event
        .get("delta")
        .and_then(|d| d.get("stop_details"))
        .and_then(|details| details.get("resumption"));
    let from_root = event
        .get("stop_details")
        .and_then(|details| details.get("resumption"));
    from_delta
        .or(from_root)
        .filter(|value| !value.is_null())
        .cloned()
}

fn apply_resumption(
    body: &mut Map<String, Value>,
    resumption: Option<&Value>,
) -> HarnessResult<()> {
    let Some(token) = resumption.filter(|value| !value.is_null()) else {
        return Ok(());
    };
    if body.contains_key("output_config") {
        return Err(HarnessError::invalid(
            "anthropic resumption cannot be combined with output_config",
        ));
    }
    body.insert("resumption".into(), token.clone());
    Ok(())
}

fn usage_of(usage: &Value) -> TokenUsage {
    TokenUsage {
        input: u64_at(usage, &["input_tokens"]),
        output: u64_at(usage, &["output_tokens"]),
        cache_read: u64_at(usage, &["cache_read_input_tokens"]),
        cache_write: u64_at(usage, &["cache_creation_input_tokens"]),
    }
}

fn parse_message(value: &Value) -> HarnessResult<Outcome> {
    let mut text = String::new();
    let mut tool_calls = Vec::new();
    for item in value
        .get("content")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        match item.get("type").and_then(Value::as_str) {
            Some("text") => text.push_str(item.get("text").and_then(Value::as_str).unwrap_or("")),
            Some("tool_use") => tool_calls.push(tool_call(
                item.get("id").and_then(Value::as_str),
                tool_calls.len(),
                item.get("name").and_then(Value::as_str).unwrap_or(""),
                item.get("input").unwrap_or(&Value::Null),
            )?),
            _ => {}
        }
    }
    Ok(Outcome {
        text,
        tool_calls,
        stop_reason: stop_reason(value.get("stop_reason").and_then(Value::as_str)),
        usage: usage_of(value.get("usage").unwrap_or(&Value::Null)),
    })
}

fn stream_error(error: &Value) -> HarnessError {
    let kind = error.get("type").and_then(Value::as_str).unwrap_or("error");
    let message = error.get("message").and_then(Value::as_str).unwrap_or("");
    let transient = matches!(kind, "overloaded_error" | "api_error" | "rate_limit_error");
    HarnessError::backend(BACKEND, format!("{kind}: {message}"), transient)
}

#[derive(Default)]
struct StreamState {
    text: String,
    blocks: BTreeMap<u64, (String, String, String)>,
    stop: Option<String>,
    resumption: Option<Value>,
    usage: TokenUsage,
    failure: Option<HarnessError>,
}

impl StreamState {
    fn merge_usage(&mut self, usage: &Value) {
        let next = usage_of(usage);
        if next.input > 0 {
            self.usage.input = next.input;
        }
        if next.output > 0 {
            self.usage.output = next.output;
        }
        if next.cache_read > 0 {
            self.usage.cache_read = next.cache_read;
        }
        if next.cache_write > 0 {
            self.usage.cache_write = next.cache_write;
        }
    }

    fn feed(&mut self, event: &Value, sink: Option<&Arc<dyn TokenSink>>) -> bool {
        if is_incomplete_event(event) {
            return true;
        }
        let index = event.get("index").and_then(Value::as_u64).unwrap_or(0);
        match event.get("type").and_then(Value::as_str) {
            Some("message_start") => {
                if let Some(usage) = event
                    .get("message")
                    .and_then(|message| message.get("usage"))
                {
                    self.merge_usage(usage);
                }
            }
            Some("content_block_start") => {
                let start = event.get("content_block").cloned().unwrap_or(Value::Null);
                if start.get("type").and_then(Value::as_str) == Some("tool_use") {
                    let id = start
                        .get("id")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string();
                    let name = start
                        .get("name")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string();
                    self.blocks.insert(index, (id, name, String::new()));
                }
            }
            Some("content_block_delta") => {
                let delta = event.get("delta").cloned().unwrap_or(Value::Null);
                match delta.get("type").and_then(Value::as_str) {
                    Some("text_delta") => {
                        let piece = delta.get("text").and_then(Value::as_str).unwrap_or("");
                        self.text.push_str(piece);
                        if let (Some(sink), false) = (sink, piece.is_empty()) {
                            sink.on_text(piece);
                        }
                    }
                    Some("input_json_delta") => {
                        if let Some(entry) = self.blocks.get_mut(&index) {
                            entry.2.push_str(
                                delta
                                    .get("partial_json")
                                    .and_then(Value::as_str)
                                    .unwrap_or(""),
                            );
                        }
                    }
                    _ => {}
                }
            }
            Some("message_delta") => {
                if let Some(reason) = event
                    .get("delta")
                    .and_then(|delta| delta.get("stop_reason"))
                    .and_then(Value::as_str)
                {
                    self.stop = Some(reason.to_string());
                }
                if let Some(resumption) = extract_resumption(event) {
                    self.resumption = Some(resumption);
                }
                if let Some(usage) = event.get("usage") {
                    self.merge_usage(usage);
                }
            }
            Some("message_stop") => return false,
            Some("error") => {
                self.failure = Some(stream_error(event.get("error").unwrap_or(&Value::Null)));
                return false;
            }
            _ => {}
        }
        true
    }

    fn finish(self) -> HarnessResult<Outcome> {
        if let Some(error) = self.failure {
            return Err(error);
        }
        let mut tool_calls = Vec::new();
        for (position, (id, name, arguments)) in self.blocks.into_values().enumerate() {
            tool_calls.push(tool_call(
                Some(&id),
                position,
                &name,
                &Value::String(arguments),
            )?);
        }
        Ok(Outcome {
            text: self.text,
            tool_calls,
            stop_reason: stop_reason(self.stop.as_deref()),
            usage: self.usage,
        })
    }
}

impl AnthropicBackend {
    pub fn new(config: HttpBackendConfig) -> HarnessResult<Self> {
        let api_key = config.api_key.clone().ok_or_else(|| {
            HarnessError::invalid("the anthropic backend needs an api key reference")
        })?;
        let core = HttpCore::new(BACKEND, &config.base_url, config.connect_timeout_ms)?;
        Ok(Self {
            config,
            api_key,
            core,
            in_flight: AtomicU32::new(0),
        })
    }

    async fn request(&self, builder: RequestBuilder) -> HarnessResult<RequestBuilder> {
        let secret = self.api_key.resolve().await?;
        Ok(builder
            .secret(HeaderName::from_static("x-api-key"), "", secret.expose())
            .header("anthropic-version", API_VERSION_HEADER))
    }

    fn body(
        &self,
        request: &GenerationRequest,
        messages: &[ChatMessage],
        stream: bool,
    ) -> HarnessResult<Value> {
        self.body_with_resumption(request, messages, stream, None)
    }

    fn body_with_resumption(
        &self,
        request: &GenerationRequest,
        messages: &[ChatMessage],
        stream: bool,
        resumption: Option<&Value>,
    ) -> HarnessResult<Value> {
        let (system, conversation) = wire_conversation(&self.config.profile, messages)?;
        let mut body = Map::new();
        body.insert("model".into(), json!(self.config.wire_model));
        body.insert(
            "max_tokens".into(),
            json!(request.sampling.max_tokens.max(1)),
        );
        body.insert("messages".into(), Value::Array(conversation));
        body.insert("stream".into(), json!(stream));
        body.insert("temperature".into(), json!(request.sampling.temperature));
        if (request.sampling.top_p - 1.0).abs() > f32::EPSILON {
            body.insert("top_p".into(), json!(request.sampling.top_p));
        }
        if !system.is_empty() {
            body.insert("system".into(), Value::Array(system));
        }
        if !request.sampling.stop.is_empty() {
            body.insert("stop_sequences".into(), json!(request.sampling.stop));
        }
        if !request.tools.is_empty() {
            let tools: Vec<Value> = request
                .tools
                .iter()
                .map(|tool| json!({"name": tool.name, "description": tool.description, "input_schema": tool.parameters}))
                .collect();
            body.insert("tools".into(), Value::Array(tools));
        }
        match &request.constraint {
            Constraint::None => {}
            Constraint::JsonSchema { schema }
                if self
                    .config
                    .profile
                    .supports_grammar(GrammarKind::JsonSchema) =>
            {
                body.insert(
                    "output_config".into(),
                    json!({"format": {"type": "json_schema", "schema": schema}}),
                );
            }
            other => return Err(unsupported_constraint(BACKEND, other)),
        }
        apply_resumption(&mut body, resumption)?;
        Ok(Value::Object(body))
    }

    async fn run(
        &self,
        body: &Value,
        stream: bool,
        sink: Option<&Arc<dyn TokenSink>>,
        fields: &[&str],
    ) -> HarnessResult<Outcome> {
        let builder = self
            .request(
                self.core
                    .client
                    .post(self.core.url("/v1/messages"))
                    .json(body),
            )
            .await?;
        if !stream {
            let value = self.core.json(builder, fields).await?;
            let outcome = parse_message(&value)?;
            if let (Some(sink), false) = (sink, outcome.text.is_empty()) {
                sink.on_text(&outcome.text);
            }
            return Ok(outcome);
        }
        let response = self.core.send(builder, fields).await?;
        let mut state = StreamState::default();
        for_each_line(BACKEND, response, |line| {
            let Some(data) = sse_data(line) else {
                return Ok(true);
            };
            let event: Value = serde_json::from_str(data).map_err(|error| {
                HarnessError::backend(BACKEND, format!("stream event is not JSON: {error}"), false)
            })?;
            Ok(state.feed(&event, sink) && sink.is_none_or(|s| s.should_continue()))
        })
        .await?;
        state.finish()
    }

    async fn generate_inner(
        &self,
        request: &GenerationRequest,
        sink: Option<&Arc<dyn TokenSink>>,
        started: Instant,
    ) -> HarnessResult<GenerationResponse> {
        let profile = &self.config.profile;
        require_prefill_support(BACKEND, profile, &request.prefill)?;
        require_native_tools(BACKEND, profile, &request.tools)?;
        if request.prefill.trim_end() != request.prefill {
            return Err(HarnessError::invalid(
                "anthropic prefill must not end with whitespace",
            ));
        }
        let messages = with_prefill(
            prepare_messages(profile, &request.messages),
            &request.prefill,
        );
        let stream = sink.is_some();
        let body = self.body(request, &messages, stream)?;
        emit_prefill(sink, &request.prefill);
        let fields = constraint_fields(&request.constraint, CONSTRAINT_FIELDS);
        let outcome = self.run(&body, stream, sink, fields).await?;
        Ok(outcome.into_response(request.model.clone(), &request.prefill, started))
    }

    async fn prewarm_inner(&self, prefix: Vec<ChatMessage>) -> HarnessResult<PrewarmReport> {
        let started = Instant::now();
        if prefix.is_empty()
            || !matches!(
                self.config.profile.prompt_caching,
                PromptCaching::ExplicitBreakpoints { .. }
            )
        {
            return Ok(PrewarmReport::default());
        }
        let mut messages = prepare_messages(&self.config.profile, &prefix);
        if let Some(last) = messages.last_mut() {
            last.cache_breakpoint = true;
        }
        if messages.last().map(|message| message.role) != Some(Role::User) {
            messages.push(ChatMessage::text(Role::User, "."));
        }
        let mut request =
            GenerationRequest::new(self.config.profile.model_id.clone(), messages.clone());
        request.sampling.max_tokens = 1;
        let body = self.body(&request, &messages, false)?;
        let outcome = self.run(&body, false, None, &[]).await?;
        Ok(PrewarmReport {
            cached_tokens: outcome.usage.cache_read + outcome.usage.cache_write,
            latency_ms: elapsed_ms(started),
        })
    }

    async fn health_inner(&self) -> HarnessResult<BackendHealth> {
        let url = self
            .core
            .url(&format!("/v1/models/{}", self.config.wire_model));
        let builder = self.request(self.core.client.get(url)).await?;
        self.core.json(builder, &[]).await?;
        Ok(BackendHealth {
            loaded: true,
            resident_memory_mb: 0,
            queue_depth: self.in_flight.load(Ordering::SeqCst),
        })
    }
}

impl ModelBackend for AnthropicBackend {
    fn profile(&self) -> ModelCapabilityProfile {
        self.config.profile.clone()
    }

    fn generate<'a>(
        &'a self,
        request: GenerationRequest,
        sink: Option<Arc<dyn TokenSink>>,
    ) -> BoxFuture<'a, HarnessResult<GenerationResponse>> {
        Box::pin(async move {
            let _guard = InFlight::enter(&self.in_flight);
            let started = Instant::now();
            with_deadline(
                "anthropic.generate",
                request.timeout_ms,
                self.generate_inner(&request, sink.as_ref(), started),
            )
            .await
        })
    }

    fn prewarm<'a>(
        &'a self,
        prefix: Vec<ChatMessage>,
        _cache_key: String,
    ) -> BoxFuture<'a, HarnessResult<PrewarmReport>> {
        Box::pin(async move { self.prewarm_inner(prefix).await })
    }

    fn health<'a>(&'a self) -> BoxFuture<'a, HarnessResult<BackendHealth>> {
        Box::pin(async move { self.health_inner().await })
    }

    fn unload<'a>(&'a self) -> BoxFuture<'a, HarnessResult<()>> {
        Box::pin(async move { Ok(()) })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    struct CaptureSink(Mutex<String>);

    impl TokenSink for CaptureSink {
        fn on_text(&self, delta: &str) {
            self.0.lock().expect("sink").push_str(delta);
        }
    }

    #[test]
    fn stop_reason_distinguishes_pause_turn_and_server_timeout() {
        assert_eq!(stop_reason(Some("pause_turn")), StopReason::PauseTurn);
        assert_eq!(
            stop_reason(Some("server_timeout")),
            StopReason::ServerTimeout
        );
        assert_eq!(stop_reason(Some("end_turn")), StopReason::EndTurn);
        assert_eq!(stop_reason(Some("refusal")), StopReason::Error);
    }

    #[test]
    fn stream_state_filters_incomplete_events_and_captures_resumption() {
        let capture = Arc::new(CaptureSink(Mutex::new(String::new())));
        let sink: Arc<dyn TokenSink> = capture.clone();
        let mut state = StreamState::default();
        assert!(state.feed(
            &json!({
                "type": "content_block_delta",
                "incomplete": true,
                "delta": {"type": "text_delta", "text": "discard-me"}
            }),
            Some(&sink)
        ));
        assert!(state.feed(
            &json!({
                "type": "content_block_delta",
                "delta": {"type": "text_delta", "text": "partial-drop", "incomplete": true}
            }),
            Some(&sink)
        ));
        assert!(state.feed(
            &json!({
                "type": "content_block_delta",
                "delta": {"type": "text_delta", "text": "kept"}
            }),
            Some(&sink)
        ));
        assert!(state.feed(
            &json!({
                "type": "message_delta",
                "delta": {
                    "stop_reason": "server_timeout",
                    "stop_details": {"resumption": "res_tok_123"}
                },
                "usage": {"output_tokens": 5}
            }),
            Some(&sink)
        ));
        assert_eq!(state.resumption, Some(json!("res_tok_123")));
        assert_eq!(*capture.0.lock().expect("capture"), "kept");
        let outcome = state.finish().expect("finish");
        assert_eq!(outcome.text, "kept");
        assert_eq!(outcome.stop_reason, StopReason::ServerTimeout);
    }

    #[test]
    fn resumption_cannot_be_combined_with_output_config() {
        let mut with_output_config = Map::new();
        with_output_config.insert(
            "output_config".into(),
            json!({"format": {"type": "json_schema", "schema": {"type": "object"}}}),
        );
        let err = apply_resumption(&mut with_output_config, Some(&json!("res_tok_1")))
            .expect_err("must reject resumption + output_config");
        assert!(err.to_string().contains("output_config"));
        assert!(with_output_config.get("resumption").is_none());

        let mut plain = Map::new();
        apply_resumption(&mut plain, Some(&json!("res_tok_1"))).expect("resumption alone allowed");
        assert_eq!(plain.get("resumption"), Some(&json!("res_tok_1")));
        assert!(plain.get("output_config").is_none());
    }
}

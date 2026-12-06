use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Arc;
use std::time::Instant;

use lattice_harness_api::model::{
    BackendHealth, ChatMessage, Constraint, ContentPart, GenerationRequest, GenerationResponse,
    ModelBackend, ModelCapabilityProfile, PrewarmReport, Role, StopReason, TokenSink, TokenUsage,
    ToolCall,
};
use lattice_harness_api::{BoxFuture, HarnessError, HarnessResult};
use serde_json::{json, Map, Value};

use crate::http::{
    constraint_fields, data_url, elapsed_ms, emit_prefill, for_each_line, image_unsupported,
    require_native_tools, require_prefill_support, tool_call, u64_at, unsupported_constraint,
    with_deadline, HttpBackendConfig, HttpCore, Outcome,
};
use crate::openai_compat::InFlight;
use crate::openai_wire::wire_tools;
use crate::render::{prepare_messages, role_name, text_of, with_prefill};

const BACKEND: &str = "ollama";
const CONSTRAINT_FIELDS: &[&str] = &["format", "schema"];
const MIB: u64 = 1024 * 1024;

pub struct OllamaBackend {
    config: HttpBackendConfig,
    core: HttpCore,
    keep_alive: String,
    in_flight: AtomicU32,
}

fn wire_message(
    message: &ChatMessage,
    tool_names: &BTreeMap<String, String>,
) -> HarnessResult<Vec<Value>> {
    if message.role == Role::Tool {
        let mut out = Vec::new();
        for part in &message.parts {
            if let ContentPart::ToolResult {
                call_id, content, ..
            } = part
            {
                let mut value = json!({"role": "tool", "content": content});
                if let Some(name) = tool_names.get(call_id.as_str()) {
                    value["tool_name"] = Value::String(name.clone());
                }
                out.push(value);
            }
        }
        return Ok(out);
    }
    let mut images = Vec::new();
    for part in &message.parts {
        if let ContentPart::Image { handle, .. } = part {
            let (_, payload) = data_url(handle).ok_or_else(|| image_unsupported(BACKEND))?;
            images.push(Value::String(payload));
        }
    }
    let text_parts: Vec<ContentPart> = message
        .parts
        .iter()
        .filter(|part| {
            matches!(
                part,
                ContentPart::Text { .. } | ContentPart::ToolResult { .. }
            )
        })
        .cloned()
        .collect();
    let text = text_of(&ChatMessage {
        role: message.role,
        parts: text_parts,
        cache_breakpoint: false,
        name: None,
    });
    let mut value = json!({"role": role_name(message.role), "content": text});
    if !images.is_empty() {
        value["images"] = Value::Array(images);
    }
    let calls: Vec<Value> = message
        .tool_calls()
        .iter()
        .map(|call| json!({"function": {"name": call.name, "arguments": call.arguments}}))
        .collect();
    if !calls.is_empty() {
        value["tool_calls"] = Value::Array(calls);
    }
    Ok(vec![value])
}

pub fn wire_messages(messages: &[ChatMessage]) -> HarnessResult<Vec<Value>> {
    let mut tool_names = BTreeMap::new();
    let mut out = Vec::new();
    for message in messages {
        for call in message.tool_calls() {
            tool_names.insert(call.id.as_str().to_string(), call.name.clone());
        }
        out.extend(wire_message(message, &tool_names)?);
    }
    Ok(out)
}

fn done_reason(reason: Option<&str>) -> StopReason {
    match reason {
        Some("length") => StopReason::MaxTokens,
        _ => StopReason::EndTurn,
    }
}

fn usage_of(value: &Value) -> TokenUsage {
    TokenUsage {
        input: u64_at(value, &["prompt_eval_count"]),
        output: u64_at(value, &["eval_count"]),
        cache_read: 0,
        cache_write: 0,
    }
}

fn calls_of(message: &Value, offset: usize) -> HarnessResult<Vec<ToolCall>> {
    let mut calls = Vec::new();
    if let Some(list) = message.get("tool_calls").and_then(Value::as_array) {
        for (index, call) in list.iter().enumerate() {
            let function = call.get("function").cloned().unwrap_or(Value::Null);
            calls.push(tool_call(
                call.get("id").and_then(Value::as_str),
                offset + index,
                function.get("name").and_then(Value::as_str).unwrap_or(""),
                function.get("arguments").unwrap_or(&Value::Null),
            )?);
        }
    }
    Ok(calls)
}

impl OllamaBackend {
    pub fn new(config: HttpBackendConfig, keep_alive: impl Into<String>) -> HarnessResult<Self> {
        let core = HttpCore::new(BACKEND, &config.base_url, config.connect_timeout_ms)?;
        Ok(Self {
            config,
            core,
            keep_alive: keep_alive.into(),
            in_flight: AtomicU32::new(0),
        })
    }

    fn body(
        &self,
        request: &GenerationRequest,
        messages: &[ChatMessage],
        stream: bool,
    ) -> HarnessResult<Value> {
        let mut options = Map::new();
        options.insert("temperature".into(), json!(request.sampling.temperature));
        options.insert("top_p".into(), json!(request.sampling.top_p));
        options.insert("num_predict".into(), json!(request.sampling.max_tokens));
        if !request.sampling.stop.is_empty() {
            options.insert("stop".into(), json!(request.sampling.stop));
        }
        if let Some(seed) = request.sampling.seed {
            options.insert("seed".into(), json!(seed));
        }
        if let Some(top_k) = request.sampling.top_k {
            options.insert("top_k".into(), json!(top_k));
        }
        if let Some(min_p) = request.sampling.min_p {
            options.insert("min_p".into(), json!(min_p));
        }
        if let Some(presence_penalty) = request.sampling.presence_penalty {
            options.insert("presence_penalty".into(), json!(presence_penalty));
        }
        if let Some(repeat) = request.sampling.repeat_penalty {
            options.insert("repeat_penalty".into(), json!(repeat.penalty));
            if let Some(last_n) = repeat.last_n {
                options.insert("repeat_last_n".into(), json!(last_n));
            }
        }
        if let Some(tokens) = self.config.context_tokens {
            options.insert("num_ctx".into(), json!(tokens));
        }
        let mut body = json!({
            "model": self.config.wire_model,
            "messages": wire_messages(messages)?,
            "stream": stream,
            "options": Value::Object(options),
            "keep_alive": self.keep_alive,
        });
        if !request.tools.is_empty() {
            body["tools"] = Value::Array(wire_tools(&request.tools));
        }
        match &request.constraint {
            Constraint::None => {}
            Constraint::JsonSchema { schema } => body["format"] = schema.clone(),
            other => return Err(unsupported_constraint(BACKEND, other)),
        }
        Ok(body)
    }

    async fn run(
        &self,
        body: &Value,
        stream: bool,
        sink: Option<&Arc<dyn TokenSink>>,
        fields: &[&str],
    ) -> HarnessResult<Outcome> {
        let builder = self.core.client.post(self.core.url("/api/chat")).json(body);
        if !stream {
            let value = self.core.json(builder, fields).await?;
            if let Some(error) = value.get("error").and_then(Value::as_str) {
                return Err(HarnessError::backend(BACKEND, error, false));
            }
            let message = value.get("message").cloned().unwrap_or(Value::Null);
            let text = message
                .get("content")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            if let Some(sink) = sink {
                if !text.is_empty() {
                    sink.on_text(&text);
                }
            }
            return Ok(Outcome {
                text,
                tool_calls: calls_of(&message, 0)?,
                stop_reason: done_reason(value.get("done_reason").and_then(Value::as_str)),
                usage: usage_of(&value),
            });
        }
        let response = self.core.send(builder, fields).await?;
        let mut outcome = Outcome {
            text: String::new(),
            tool_calls: Vec::new(),
            stop_reason: StopReason::EndTurn,
            usage: TokenUsage::default(),
        };
        let mut failure: Option<HarnessError> = None;
        let mut pending_calls: Vec<Value> = Vec::new();
        for_each_line(BACKEND, response, |line| {
            if line.trim().is_empty() {
                return Ok(true);
            }
            let chunk: Value = serde_json::from_str(line).map_err(|error| {
                HarnessError::backend(BACKEND, format!("stream line is not JSON: {error}"), false)
            })?;
            if let Some(error) = chunk.get("error").and_then(Value::as_str) {
                failure = Some(HarnessError::backend(BACKEND, error, false));
                return Ok(false);
            }
            let message = chunk.get("message").cloned().unwrap_or(Value::Null);
            if let Some(text) = message.get("content").and_then(Value::as_str) {
                if !text.is_empty() {
                    outcome.text.push_str(text);
                    if let Some(sink) = sink {
                        sink.on_text(text);
                    }
                }
            }
            if let Some(calls) = message.get("tool_calls").and_then(Value::as_array) {
                pending_calls.extend(calls.iter().cloned());
            }
            if chunk.get("done").and_then(Value::as_bool) == Some(true) {
                outcome.stop_reason = done_reason(chunk.get("done_reason").and_then(Value::as_str));
                outcome.usage = usage_of(&chunk);
                return Ok(false);
            }
            Ok(sink.is_none_or(|s| s.should_continue()))
        })
        .await?;
        if let Some(error) = failure {
            return Err(error);
        }
        outcome.tool_calls = calls_of(&json!({"tool_calls": pending_calls}), 0)?;
        Ok(outcome)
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
        if prefix.is_empty() {
            return Ok(PrewarmReport::default());
        }
        let mut request = GenerationRequest::new(self.config.profile.model_id.clone(), prefix);
        request.sampling.max_tokens = 1;
        let messages = prepare_messages(&self.config.profile, &request.messages);
        let body = self.body(&request, &messages, false)?;
        let outcome = self.run(&body, false, None, &[]).await?;
        Ok(PrewarmReport {
            cached_tokens: outcome.usage.input,
            latency_ms: elapsed_ms(started),
        })
    }

    async fn health_inner(&self) -> HarnessResult<BackendHealth> {
        let listing = self
            .core
            .json(self.core.client.get(self.core.url("/api/ps")), &[])
            .await?;
        let wire = self.config.wire_model.as_str();
        let entry = listing
            .get("models")
            .and_then(Value::as_array)
            .and_then(|models| {
                models.iter().find(|model| {
                    model.get("name").and_then(Value::as_str) == Some(wire)
                        || model.get("model").and_then(Value::as_str) == Some(wire)
                })
            })
            .cloned();
        let resident = entry.as_ref().map_or(0, |model| {
            let vram = u64_at(model, &["size_vram"]);
            if vram > 0 {
                vram
            } else {
                u64_at(model, &["size"])
            }
        });
        Ok(BackendHealth {
            loaded: entry.is_some(),
            resident_memory_mb: resident / MIB,
            queue_depth: self.in_flight.load(Ordering::SeqCst),
        })
    }

    async fn unload_inner(&self) -> HarnessResult<()> {
        let body = json!({"model": self.config.wire_model, "keep_alive": 0});
        self.core
            .json(
                self.core
                    .client
                    .post(self.core.url("/api/generate"))
                    .json(&body),
                &[],
            )
            .await?;
        Ok(())
    }
}

impl ModelBackend for OllamaBackend {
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
                "ollama.generate",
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
        Box::pin(async move { self.unload_inner().await })
    }
}

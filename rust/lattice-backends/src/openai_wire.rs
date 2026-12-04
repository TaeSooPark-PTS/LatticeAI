use std::collections::BTreeMap;
use std::sync::Arc;

use lattice_harness_api::model::{
    ChatMessage, Constraint, ContentPart, GenerationRequest, ModelCapabilityProfile, Role,
    StopReason, TokenSink, TokenUsage, ToolCall, ToolSpec,
};
use lattice_harness_api::{HarnessError, HarnessResult};
use reqwest::RequestBuilder;
use serde_json::{json, Map, Value};

use crate::http::{
    data_url, for_each_line, image_unsupported, sse_data, tool_call, u64_at,
    unsupported_constraint, HttpCore, Outcome,
};
use crate::render::{role_name, text_of};

pub struct WireOptions {
    pub backend: &'static str,
    pub json_schema: bool,
    pub gbnf_field: bool,
    pub cache_prompt: bool,
    pub id_slot: Option<u32>,
    pub breakpoints: Option<u8>,
}

fn text_part(text: &str, cached: bool) -> Value {
    let mut part = json!({"type": "text", "text": text});
    if cached {
        part["cache_control"] = json!({"type": "ephemeral"});
    }
    part
}

fn content_value(backend: &str, message: &ChatMessage, cached: bool) -> HarnessResult<Value> {
    let has_image = message
        .parts
        .iter()
        .any(|part| matches!(part, ContentPart::Image { .. }));
    if !has_image && !cached {
        return Ok(Value::String(text_of(message)));
    }
    let mut parts = Vec::new();
    for part in &message.parts {
        match part {
            ContentPart::Image { handle, .. } => {
                if data_url(handle).is_none() {
                    return Err(image_unsupported(backend));
                }
                parts.push(json!({"type": "image_url", "image_url": {"url": handle}}));
            }
            ContentPart::Text { text } => parts.push(text_part(text, false)),
            other => {
                let single = ChatMessage {
                    role: message.role,
                    parts: vec![other.clone()],
                    cache_breakpoint: false,
                    name: None,
                };
                parts.push(text_part(&text_of(&single), false));
            }
        }
    }
    if cached {
        if let Some(last) = parts.iter_mut().rev().find(|part| part["type"] == "text") {
            last["cache_control"] = json!({"type": "ephemeral"});
        }
    }
    Ok(Value::Array(parts))
}

fn breakpoint_marks(messages: &[ChatMessage], limit: Option<u8>) -> Vec<bool> {
    let mut marks = vec![false; messages.len()];
    let Some(limit) = limit else {
        return marks;
    };
    let mut remaining = usize::from(limit);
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

pub fn wire_messages(
    backend: &str,
    messages: &[ChatMessage],
    breakpoints: Option<u8>,
) -> HarnessResult<Vec<Value>> {
    let marks = breakpoint_marks(messages, breakpoints);
    let mut out = Vec::new();
    for (message, cached) in messages.iter().zip(marks) {
        match message.role {
            Role::Tool => {
                let mut extra = Vec::new();
                for part in &message.parts {
                    match part {
                        ContentPart::ToolResult {
                            call_id, content, ..
                        } => out.push(json!({
                            "role": "tool",
                            "tool_call_id": call_id.as_str(),
                            "content": content,
                        })),
                        other => extra.push(other.clone()),
                    }
                }
                if !extra.is_empty() {
                    let user = ChatMessage {
                        role: Role::User,
                        parts: extra,
                        cache_breakpoint: cached,
                        name: None,
                    };
                    out.push(
                        json!({"role": "user", "content": content_value(backend, &user, cached)?}),
                    );
                }
            }
            Role::Assistant => {
                let calls: Vec<Value> = message
                    .tool_calls()
                    .iter()
                    .map(|call| {
                        json!({
                            "id": call.id.as_str(),
                            "type": "function",
                            "function": {"name": call.name, "arguments": call.arguments.to_string()},
                        })
                    })
                    .collect();
                let text_only = ChatMessage {
                    role: Role::Assistant,
                    parts: message
                        .parts
                        .iter()
                        .filter(|part| !matches!(part, ContentPart::ToolCall { .. }))
                        .cloned()
                        .collect(),
                    cache_breakpoint: message.cache_breakpoint,
                    name: message.name.clone(),
                };
                let mut value = json!({"role": "assistant"});
                value["content"] = if text_only.parts.is_empty() {
                    Value::Null
                } else {
                    content_value(backend, &text_only, cached)?
                };
                if !calls.is_empty() {
                    value["tool_calls"] = Value::Array(calls);
                }
                out.push(value);
            }
            role => {
                let mut value = json!({"role": role_name(role), "content": content_value(backend, message, cached)?});
                if let Some(name) = &message.name {
                    value["name"] = Value::String(name.clone());
                }
                out.push(value);
            }
        }
    }
    Ok(out)
}

pub fn wire_tools(tools: &[ToolSpec]) -> Vec<Value> {
    tools
        .iter()
        .map(|tool| {
            json!({
                "type": "function",
                "function": {
                    "name": tool.name,
                    "description": tool.description,
                    "parameters": tool.parameters,
                },
            })
        })
        .collect()
}

pub fn build_body(
    model: &str,
    request: &GenerationRequest,
    messages: &[ChatMessage],
    stream: bool,
    options: &WireOptions,
) -> HarnessResult<Value> {
    let mut body = Map::new();
    body.insert("model".into(), json!(model));
    body.insert(
        "messages".into(),
        Value::Array(wire_messages(
            options.backend,
            messages,
            options.breakpoints,
        )?),
    );
    body.insert("stream".into(), json!(stream));
    body.insert("temperature".into(), json!(request.sampling.temperature));
    body.insert("top_p".into(), json!(request.sampling.top_p));
    body.insert("max_tokens".into(), json!(request.sampling.max_tokens));
    if !request.sampling.stop.is_empty() {
        body.insert("stop".into(), json!(request.sampling.stop));
    }
    if let Some(seed) = request.sampling.seed {
        body.insert("seed".into(), json!(seed));
    }
    if let Some(presence_penalty) = request.sampling.presence_penalty {
        body.insert("presence_penalty".into(), json!(presence_penalty));
    }
    if options.backend == "llamacpp" {
        if let Some(top_k) = request.sampling.top_k {
            body.insert("top_k".into(), json!(top_k));
        }
        if let Some(min_p) = request.sampling.min_p {
            body.insert("min_p".into(), json!(min_p));
        }
        if let Some(repeat) = request.sampling.repeat_penalty {
            body.insert("repeat_penalty".into(), json!(repeat.penalty));
            if let Some(last_n) = repeat.last_n {
                body.insert("repeat_last_n".into(), json!(last_n));
            }
        }
        if let Some(dry) = request.sampling.dry {
            body.insert("dry_multiplier".into(), json!(dry.multiplier));
            body.insert("dry_base".into(), json!(dry.base));
            body.insert("dry_allowed_length".into(), json!(dry.allowed_length));
            if let Some(last_n) = dry.penalty_last_n {
                body.insert("dry_penalty_last_n".into(), json!(last_n));
            }
        }
    }
    if stream {
        body.insert("stream_options".into(), json!({"include_usage": true}));
    }
    if !request.tools.is_empty() {
        body.insert("tools".into(), Value::Array(wire_tools(&request.tools)));
    }
    match &request.constraint {
        Constraint::None => {}
        Constraint::JsonSchema { schema } if options.json_schema => {
            body.insert(
                "response_format".into(),
                json!({
                    "type": "json_schema",
                    "json_schema": {"name": "harness_output", "strict": true, "schema": schema},
                }),
            );
        }
        Constraint::Gbnf { grammar } if options.gbnf_field => {
            body.insert("grammar".into(), json!(grammar));
        }
        other => return Err(unsupported_constraint(options.backend, other)),
    }
    if options.cache_prompt {
        body.insert("cache_prompt".into(), json!(true));
    }
    if let Some(slot) = options.id_slot {
        body.insert("id_slot".into(), json!(slot));
    }
    Ok(Value::Object(body))
}

pub fn finish_reason(reason: Option<&str>) -> StopReason {
    match reason {
        Some("length") => StopReason::MaxTokens,
        Some("tool_calls") | Some("function_call") => StopReason::ToolUse,
        Some("content_filter") => StopReason::Error,
        _ => StopReason::EndTurn,
    }
}

pub fn usage_from(value: &Value) -> TokenUsage {
    let usage = value.get("usage").cloned().unwrap_or(Value::Null);
    let mut cache_read = u64_at(&usage, &["prompt_tokens_details", "cached_tokens"]);
    if cache_read == 0 {
        cache_read = u64_at(value, &["timings", "cache_n"]);
    }
    TokenUsage {
        input: u64_at(&usage, &["prompt_tokens"]),
        output: u64_at(&usage, &["completion_tokens"]),
        cache_read,
        cache_write: 0,
    }
}

pub fn parse_response(value: &Value) -> HarnessResult<Outcome> {
    let choice = value
        .get("choices")
        .and_then(|choices| choices.get(0))
        .ok_or_else(|| HarnessError::ModelOutput {
            detail: "response has no choices".to_string(),
        })?;
    let message = choice.get("message").cloned().unwrap_or(Value::Null);
    let text = message
        .get("content")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let mut tool_calls = Vec::new();
    if let Some(calls) = message.get("tool_calls").and_then(Value::as_array) {
        for (index, call) in calls.iter().enumerate() {
            let function = call.get("function").cloned().unwrap_or(Value::Null);
            tool_calls.push(tool_call(
                call.get("id").and_then(Value::as_str),
                index,
                function.get("name").and_then(Value::as_str).unwrap_or(""),
                function.get("arguments").unwrap_or(&Value::Null),
            )?);
        }
    }
    Ok(Outcome {
        text,
        tool_calls,
        stop_reason: finish_reason(choice.get("finish_reason").and_then(Value::as_str)),
        usage: usage_from(value),
    })
}

#[derive(Default)]
struct PendingCall {
    id: String,
    name: String,
    arguments: String,
}

#[derive(Default)]
pub struct StreamAccumulator {
    text: String,
    calls: BTreeMap<u64, PendingCall>,
    finish: Option<String>,
    usage: TokenUsage,
}

impl StreamAccumulator {
    pub fn feed(&mut self, chunk: &Value, sink: Option<&Arc<dyn TokenSink>>) {
        if chunk.get("usage").is_some_and(Value::is_object) || chunk.get("timings").is_some() {
            let usage = usage_from(chunk);
            if usage != TokenUsage::default() {
                self.usage = usage;
            }
        }
        let Some(choice) = chunk.get("choices").and_then(|choices| choices.get(0)) else {
            return;
        };
        if let Some(reason) = choice.get("finish_reason").and_then(Value::as_str) {
            self.finish = Some(reason.to_string());
        }
        let delta = choice.get("delta").cloned().unwrap_or(Value::Null);
        if let Some(text) = delta.get("content").and_then(Value::as_str) {
            if !text.is_empty() {
                self.text.push_str(text);
                if let Some(sink) = sink {
                    sink.on_text(text);
                }
            }
        }
        if let Some(calls) = delta.get("tool_calls").and_then(Value::as_array) {
            for (position, call) in calls.iter().enumerate() {
                let index = call
                    .get("index")
                    .and_then(Value::as_u64)
                    .unwrap_or(position as u64);
                let pending = self.calls.entry(index).or_default();
                if let Some(id) = call.get("id").and_then(Value::as_str) {
                    pending.id = id.to_string();
                }
                let function = call.get("function").cloned().unwrap_or(Value::Null);
                if let Some(name) = function.get("name").and_then(Value::as_str) {
                    pending.name.push_str(name);
                }
                match function.get("arguments") {
                    Some(Value::String(piece)) => pending.arguments.push_str(piece),
                    Some(Value::Object(object)) => {
                        pending.arguments = Value::Object(object.clone()).to_string();
                    }
                    _ => {}
                }
            }
        }
    }

    pub fn finish(self) -> HarnessResult<Outcome> {
        let mut tool_calls: Vec<ToolCall> = Vec::new();
        for (position, pending) in self.calls.into_values().enumerate() {
            let raw = Value::String(pending.arguments);
            let id = (!pending.id.is_empty()).then_some(pending.id.as_str());
            tool_calls.push(tool_call(id, position, &pending.name, &raw)?);
        }
        Ok(Outcome {
            text: self.text,
            tool_calls,
            stop_reason: finish_reason(self.finish.as_deref()),
            usage: self.usage,
        })
    }
}

pub async fn execute(
    core: &HttpCore,
    builder: RequestBuilder,
    stream: bool,
    sink: Option<&Arc<dyn TokenSink>>,
    constraint_fields: &[&str],
) -> HarnessResult<Outcome> {
    if !stream {
        let value = core.json(builder, constraint_fields).await?;
        let outcome = parse_response(&value)?;
        if let Some(sink) = sink {
            if !outcome.text.is_empty() {
                sink.on_text(&outcome.text);
            }
        }
        return Ok(outcome);
    }
    let response = core.send(builder, constraint_fields).await?;
    let mut accumulator = StreamAccumulator::default();
    let mut failure: Option<HarnessError> = None;
    for_each_line(core.backend, response, |line| {
        let Some(data) = sse_data(line) else {
            return Ok(true);
        };
        if data == "[DONE]" {
            return Ok(false);
        }
        match serde_json::from_str::<Value>(data) {
            Ok(chunk) => {
                if let Some(error) = chunk.get("error") {
                    failure = Some(HarnessError::backend(
                        core.backend,
                        error.to_string(),
                        false,
                    ));
                    return Ok(false);
                }
                accumulator.feed(&chunk, sink);
                Ok(sink.is_none_or(|s| s.should_continue()))
            }
            Err(error) => Err(HarnessError::backend(
                core.backend,
                format!("stream chunk is not JSON: {error}"),
                false,
            )),
        }
    })
    .await?;
    if let Some(error) = failure {
        return Err(error);
    }
    accumulator.finish()
}

pub fn wants_stream(sink: Option<&Arc<dyn TokenSink>>) -> bool {
    sink.is_some()
}

pub fn prefix_messages(
    profile: &ModelCapabilityProfile,
    prefix: &[ChatMessage],
) -> Vec<ChatMessage> {
    crate::render::prepare_messages(profile, prefix)
}

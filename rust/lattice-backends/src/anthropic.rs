use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use lattice_egress::header::HeaderName;
use lattice_egress::RequestBuilder;
use lattice_harness_api::model::{
    BackendHealth, ChatMessage, Constraint, ContentPart, GenerationRequest, GenerationResponse,
    GrammarKind, ModelBackend, ModelCapabilityProfile, PrewarmReport, PromptCaching, Role,
    StopReason, TokenSink, TokenUsage,
};
#[path = "anthropic_resumption.rs"]
mod resumption;
use lattice_harness_api::{BoxFuture, HarnessError, HarnessResult};
pub use resumption::{
    PromptCacheTtl, ResumableGenerationResponse, ResumptionCapReason, ResumptionConfig,
    ResumptionMetadata, DEFAULT_MAX_CUMULATIVE_TOKENS, DEFAULT_MAX_RESUMES,
};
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
pub const RESUMPTION_BETA_HEADER: &str = "resumption-2026-10-08";
const CONSTRAINT_FIELDS: &[&str] = &["output_config", "output_format", "format", "schema"];

pub struct AnthropicBackend {
    config: HttpBackendConfig,
    api_key: ApiKey,
    core: HttpCore,
    in_flight: AtomicU32,
    resumption: ResumptionConfig,
    last_resumption: Mutex<Option<ResumptionMetadata>>,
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

fn cache_control_value(ttl: PromptCacheTtl) -> Value {
    match ttl {
        PromptCacheTtl::Default5m => json!({"type": "ephemeral"}),
        PromptCacheTtl::OneHour => json!({"type": "ephemeral", "ttl": "1h"}),
    }
}

fn mark_last(blocks: &mut [Value], ttl: PromptCacheTtl) {
    if let Some(last) = blocks.last_mut() {
        last["cache_control"] = cache_control_value(ttl);
    }
}

pub fn wire_conversation(
    profile: &ModelCapabilityProfile,
    messages: &[ChatMessage],
) -> HarnessResult<(Vec<Value>, Vec<Value>)> {
    wire_conversation_with_ttl(profile, messages, PromptCacheTtl::Default5m)
}

fn wire_conversation_with_ttl(
    profile: &ModelCapabilityProfile,
    messages: &[ChatMessage],
    cache_ttl: PromptCacheTtl,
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
    let mut any_marked = false;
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
        if cached && !blocks.is_empty() {
            mark_last(&mut blocks, cache_ttl);
            any_marked = true;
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
    if cache_ttl == PromptCacheTtl::OneHour && !any_marked {
        if !system.is_empty() {
            mark_last(&mut system, cache_ttl);
        } else if let Some(user_blocks) = conversation
            .iter_mut()
            .rev()
            .find(|message| message.get("role").and_then(Value::as_str) == Some("user"))
            .and_then(|message| message.get_mut("content"))
            .and_then(Value::as_array_mut)
        {
            mark_last(user_blocks, cache_ttl);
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

struct SegmentOutcome {
    outcome: Outcome,
    resumption: Option<Value>,
}

fn estimate_resumption_cost_usd(
    profile: &ModelCapabilityProfile,
    usage: &TokenUsage,
    cache_ttl: PromptCacheTtl,
) -> f64 {
    let in_rate = profile.cost_per_mtok_in;
    let out_rate = profile.cost_per_mtok_out;
    let cache_write_multiplier = match cache_ttl {
        PromptCacheTtl::Default5m => 1.25,
        PromptCacheTtl::OneHour => 2.0,
    };
    (usage.input as f64 * in_rate
        + usage.output as f64 * out_rate
        + usage.cache_read as f64 * in_rate * 0.1
        + usage.cache_write as f64 * in_rate * cache_write_multiplier)
        / 1_000_000.0
}

fn cumulative_billed_tokens(usage: &TokenUsage) -> u64 {
    usage
        .input
        .saturating_add(usage.output)
        .saturating_add(usage.cache_read)
        .saturating_add(usage.cache_write)
}

fn check_resumption_caps(
    policy: &ResumptionConfig,
    resume_count: u32,
    usage: &TokenUsage,
    cumulative_cost_usd: f64,
) -> Option<ResumptionCapReason> {
    if resume_count >= policy.max_resumes {
        return Some(ResumptionCapReason::MaxResumesReached {
            resume_count,
            max_resumes: policy.max_resumes,
        });
    }
    let cumulative_tokens = cumulative_billed_tokens(usage);
    if let Some(max_tokens) = policy.max_cumulative_tokens {
        if cumulative_tokens >= max_tokens {
            return Some(ResumptionCapReason::TokenCeilingExceeded {
                cumulative_tokens,
                max_tokens,
            });
        }
    }
    if let Some(max_cost_usd) = policy.max_cumulative_cost_usd {
        if !max_cost_usd.is_finite() || max_cost_usd <= 0.0 || cumulative_cost_usd >= max_cost_usd {
            return Some(ResumptionCapReason::CostCeilingExceeded {
                cumulative_cost_usd,
                max_cost_usd,
            });
        }
    }
    None
}

fn parse_message(value: &Value) -> HarnessResult<SegmentOutcome> {
    let mut text = String::new();
    let mut tool_calls = Vec::new();
    for item in value
        .get("content")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        if is_incomplete_event(item) {
            continue;
        }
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
    Ok(SegmentOutcome {
        outcome: Outcome {
            text,
            tool_calls,
            stop_reason: stop_reason(value.get("stop_reason").and_then(Value::as_str)),
            usage: usage_of(value.get("usage").unwrap_or(&Value::Null)),
        },
        resumption: extract_resumption(value),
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
            Some("message_stop") => {
                if let Some(resumption) = extract_resumption(event) {
                    self.resumption = Some(resumption);
                }
                return false;
            }
            Some("error") => {
                self.failure = Some(stream_error(event.get("error").unwrap_or(&Value::Null)));
                return false;
            }
            _ => {}
        }
        true
    }

    fn finish_segment(self) -> HarnessResult<SegmentOutcome> {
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
        Ok(SegmentOutcome {
            outcome: Outcome {
                text: self.text,
                tool_calls,
                stop_reason: stop_reason(self.stop.as_deref()),
                usage: self.usage,
            },
            resumption: self.resumption,
        })
    }

    #[cfg(test)]
    fn finish(self) -> HarnessResult<Outcome> {
        self.finish_segment().map(|segment| segment.outcome)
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
            resumption: ResumptionConfig::default(),
            last_resumption: Mutex::new(None),
        })
    }

    pub fn with_resumption(mut self, resumption: ResumptionConfig) -> Self {
        self.resumption = resumption;
        self
    }

    pub fn resumption_config(&self) -> &ResumptionConfig {
        &self.resumption
    }

    pub fn last_resumption_metadata(&self) -> Option<ResumptionMetadata> {
        self.last_resumption
            .lock()
            .ok()
            .and_then(|guard| guard.clone())
    }

    pub async fn generate_with_resumption(
        &self,
        request: GenerationRequest,
        resumption: ResumptionConfig,
        sink: Option<Arc<dyn TokenSink>>,
    ) -> HarnessResult<ResumableGenerationResponse> {
        let _guard = InFlight::enter(&self.in_flight);
        let started = Instant::now();
        with_deadline(
            "anthropic.generate",
            request.timeout_ms,
            self.generate_resumable_inner(&request, &resumption, sink.as_ref(), started),
        )
        .await
    }

    pub async fn generate_for_task(
        &self,
        request: GenerationRequest,
        long_running_task: bool,
        sink: Option<Arc<dyn TokenSink>>,
    ) -> HarnessResult<ResumableGenerationResponse> {
        let mut policy = self.resumption.clone();
        policy.long_running_task = long_running_task;
        self.generate_with_resumption(request, policy, sink).await
    }

    async fn request(
        &self,
        builder: RequestBuilder,
        resumption_beta: bool,
    ) -> HarnessResult<RequestBuilder> {
        let secret = self.api_key.resolve().await?;
        let builder = builder
            .secret(HeaderName::from_static("x-api-key"), "", secret.expose())
            .header("anthropic-version", API_VERSION_HEADER);
        Ok(if resumption_beta {
            builder.header("anthropic-beta", RESUMPTION_BETA_HEADER)
        } else {
            builder
        })
    }

    fn body(
        &self,
        request: &GenerationRequest,
        messages: &[ChatMessage],
        stream: bool,
    ) -> HarnessResult<Value> {
        self.body_with_resumption(
            request,
            messages,
            stream,
            None,
            false,
            PromptCacheTtl::Default5m,
        )
    }

    fn body_with_resumption(
        &self,
        request: &GenerationRequest,
        messages: &[ChatMessage],
        stream: bool,
        resumption: Option<&Value>,
        resumption_active: bool,
        cache_ttl: PromptCacheTtl,
    ) -> HarnessResult<Value> {
        let (system, conversation) =
            wire_conversation_with_ttl(&self.config.profile, messages, cache_ttl)?;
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
        if resumption_active && body.contains_key("output_config") {
            return Err(HarnessError::invalid(
                "anthropic resumption cannot be combined with output_config",
            ));
        }
        apply_resumption(&mut body, resumption)?;
        Ok(Value::Object(body))
    }

    async fn run_segment(
        &self,
        body: &Value,
        stream: bool,
        sink: Option<&Arc<dyn TokenSink>>,
        fields: &[&str],
        resumption_beta: bool,
    ) -> HarnessResult<SegmentOutcome> {
        let builder = self
            .request(
                self.core
                    .client
                    .post(self.core.url("/v1/messages"))
                    .json(body),
                resumption_beta,
            )
            .await?;
        if !stream {
            let value = self.core.json(builder, fields).await?;
            let segment = parse_message(&value)?;
            if let (Some(sink), false) = (sink, segment.outcome.text.is_empty()) {
                sink.on_text(&segment.outcome.text);
            }
            return Ok(segment);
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
        state.finish_segment()
    }

    async fn generate_resumable_inner(
        &self,
        request: &GenerationRequest,
        policy: &ResumptionConfig,
        sink: Option<&Arc<dyn TokenSink>>,
        started: Instant,
    ) -> HarnessResult<ResumableGenerationResponse> {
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
        let resumption_active = policy.is_active();
        let cache_ttl = if resumption_active {
            PromptCacheTtl::OneHour
        } else {
            PromptCacheTtl::Default5m
        };
        let fields = constraint_fields(&request.constraint, CONSTRAINT_FIELDS);

        let initial_body = self.body_with_resumption(
            request,
            &messages,
            stream,
            None,
            resumption_active,
            cache_ttl,
        )?;
        emit_prefill(sink, &request.prefill);

        let mut total_text = String::new();
        let mut total_tool_calls = Vec::new();
        let mut cumulative_usage = TokenUsage::default();
        let mut last_stop_reason;
        let mut resume_count: u32 = 0;
        let mut cap_hit_reason: Option<ResumptionCapReason> = None;
        let mut current_body = initial_body;

        loop {
            let segment = self
                .run_segment(&current_body, stream, sink, fields, resumption_active)
                .await?;
            total_text.push_str(&segment.outcome.text);
            total_tool_calls.extend(segment.outcome.tool_calls);
            cumulative_usage.add(segment.outcome.usage);
            last_stop_reason = segment.outcome.stop_reason;

            let cumulative_cached_tokens = cumulative_usage
                .cache_read
                .saturating_add(cumulative_usage.cache_write);
            let cumulative_cost_usd =
                estimate_resumption_cost_usd(profile, &cumulative_usage, cache_ttl);

            if resume_count > 0 {
                tracing::info!(
                    target: "lattice_backends::anthropic",
                    backend = BACKEND,
                    model = %self.config.wire_model,
                    beta = RESUMPTION_BETA_HEADER,
                    resume_count,
                    segment_input_tokens = segment.outcome.usage.input,
                    segment_output_tokens = segment.outcome.usage.output,
                    segment_cache_read_tokens = segment.outcome.usage.cache_read,
                    segment_cache_write_tokens = segment.outcome.usage.cache_write,
                    cumulative_input_tokens = cumulative_usage.input,
                    cumulative_output_tokens = cumulative_usage.output,
                    cumulative_cached_tokens,
                    cumulative_cost_usd,
                    "anthropic resumable segment completed"
                );
            }

            if !resumption_active || sink.is_some_and(|s| !s.should_continue()) {
                break;
            }
            let Some(next_token) = segment.resumption else {
                break;
            };
            if let Some(reason) =
                check_resumption_caps(policy, resume_count, &cumulative_usage, cumulative_cost_usd)
            {
                cap_hit_reason = Some(reason);
                break;
            }
            resume_count = resume_count.saturating_add(1);
            current_body = self.body_with_resumption(
                request,
                &messages,
                stream,
                Some(&next_token),
                resumption_active,
                cache_ttl,
            )?;
        }

        let cumulative_cached_tokens = cumulative_usage
            .cache_read
            .saturating_add(cumulative_usage.cache_write);
        let cumulative_cost_usd =
            estimate_resumption_cost_usd(profile, &cumulative_usage, cache_ttl);
        let metadata = ResumptionMetadata {
            beta_header_sent: resumption_active,
            cache_ttl,
            resume_count,
            cumulative_usage,
            cumulative_cached_tokens,
            cumulative_cost_usd,
            cap_hit_reason,
        };

        if resumption_active || metadata.resume_count > 0 || metadata.cap_hit_reason.is_some() {
            if let Some(reason) = &metadata.cap_hit_reason {
                tracing::warn!(
                    target: "lattice_backends::anthropic",
                    backend = BACKEND,
                    model = %self.config.wire_model,
                    beta = RESUMPTION_BETA_HEADER,
                    resume_count = metadata.resume_count,
                    cumulative_input_tokens = metadata.cumulative_usage.input,
                    cumulative_output_tokens = metadata.cumulative_usage.output,
                    cumulative_cache_read_tokens = metadata.cumulative_usage.cache_read,
                    cumulative_cache_write_tokens = metadata.cumulative_usage.cache_write,
                    cumulative_cached_tokens = metadata.cumulative_cached_tokens,
                    cumulative_cost_usd = metadata.cumulative_cost_usd,
                    cap_hit_reason = %reason,
                    "anthropic resumption stopped at per-turn cap"
                );
            } else {
                tracing::info!(
                    target: "lattice_backends::anthropic",
                    backend = BACKEND,
                    model = %self.config.wire_model,
                    beta = RESUMPTION_BETA_HEADER,
                    resume_count = metadata.resume_count,
                    cumulative_input_tokens = metadata.cumulative_usage.input,
                    cumulative_output_tokens = metadata.cumulative_usage.output,
                    cumulative_cache_read_tokens = metadata.cumulative_usage.cache_read,
                    cumulative_cache_write_tokens = metadata.cumulative_usage.cache_write,
                    cumulative_cached_tokens = metadata.cumulative_cached_tokens,
                    cumulative_cost_usd = metadata.cumulative_cost_usd,
                    cap_hit_reason = "none",
                    "anthropic resumable turn completed"
                );
            }
        }

        if let Ok(mut guard) = self.last_resumption.lock() {
            *guard = Some(metadata.clone());
        }

        let outcome = Outcome {
            text: total_text,
            tool_calls: total_tool_calls,
            stop_reason: last_stop_reason,
            usage: cumulative_usage,
        };
        Ok(ResumableGenerationResponse {
            response: outcome.into_response(request.model.clone(), &request.prefill, started),
            resumption: metadata,
        })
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
        let segment = self.run_segment(&body, false, None, &[], false).await?;
        Ok(PrewarmReport {
            cached_tokens: segment.outcome.usage.cache_read + segment.outcome.usage.cache_write,
            latency_ms: elapsed_ms(started),
        })
    }

    async fn health_inner(&self) -> HarnessResult<BackendHealth> {
        let url = self
            .core
            .url(&format!("/v1/models/{}", self.config.wire_model));
        let builder = self.request(self.core.client.get(url), false).await?;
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
            let policy = self.resumption.clone();
            self.generate_with_resumption(request, policy, sink)
                .await
                .map(|turn| turn.response)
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
#[path = "anthropic_tests.rs"]
mod tests;

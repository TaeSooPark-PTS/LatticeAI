use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Instant;

use lattice_harness_api::model::{
    BackendHealth, ChatMessage, Constraint, GenerationRequest, GenerationResponse, GrammarKind,
    ModelBackend, ModelCapabilityProfile, PrewarmReport, StopReason, TokenSink, TokenUsage,
};
use lattice_harness_api::security::{IpcEnvelope, IpcTransport, ProcessRole};
use lattice_harness_api::{BoxFuture, HarnessError, HarnessResult, API_VERSION};
use serde_json::{json, Value};

use crate::http::{
    elapsed_ms, emit_prefill, now_ms, require_native_tools, require_prefill_support, tool_call,
    u64_at, unsupported_constraint, with_deadline, Outcome,
};
use crate::render::{prepare_messages, with_prefill};

const BACKEND: &str = "mlx";
const CONTROL_TIMEOUT_MS: u64 = 30_000;

pub const METHOD_GENERATE: &str = "model.mlx.generate";
pub const METHOD_PREWARM: &str = "model.mlx.prewarm";
pub const METHOD_HEALTH: &str = "model.mlx.health";
pub const METHOD_UNLOAD: &str = "model.mlx.unload";

pub struct MlxBridgeBackend {
    profile: ModelCapabilityProfile,
    wire_model: String,
    sender: ProcessRole,
    transport: Arc<dyn IpcTransport>,
    sequence: AtomicU64,
}

fn grammar_for(constraint: &Constraint) -> Option<GrammarKind> {
    match constraint {
        Constraint::None => None,
        Constraint::JsonSchema { .. } => Some(GrammarKind::JsonSchema),
        Constraint::Gbnf { .. } => Some(GrammarKind::Gbnf),
        Constraint::Regex { .. } => Some(GrammarKind::Regex),
    }
}

fn parse_outcome(value: &Value) -> HarnessResult<Outcome> {
    let text = value
        .get("text")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let mut tool_calls = Vec::new();
    for (index, call) in value
        .get("tool_calls")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .enumerate()
    {
        tool_calls.push(tool_call(
            call.get("id").and_then(Value::as_str),
            index,
            call.get("name").and_then(Value::as_str).unwrap_or(""),
            call.get("arguments").unwrap_or(&Value::Null),
        )?);
    }
    let stop_reason = value
        .get("stop_reason")
        .cloned()
        .and_then(|raw| serde_json::from_value::<StopReason>(raw).ok())
        .unwrap_or(StopReason::EndTurn);
    let usage = value.get("usage").cloned().unwrap_or(Value::Null);
    Ok(Outcome {
        text,
        tool_calls,
        stop_reason,
        usage: TokenUsage {
            input: u64_at(&usage, &["input"]),
            output: u64_at(&usage, &["output"]),
            cache_read: u64_at(&usage, &["cache_read"]),
            cache_write: u64_at(&usage, &["cache_write"]),
        },
    })
}

impl MlxBridgeBackend {
    pub fn new(profile: ModelCapabilityProfile, transport: Arc<dyn IpcTransport>) -> Self {
        Self {
            wire_model: profile.model_id.as_str().to_string(),
            profile,
            sender: ProcessRole::Orchestrator,
            transport,
            sequence: AtomicU64::new(0),
        }
    }

    pub fn with_wire_model(mut self, wire_model: impl Into<String>) -> Self {
        self.wire_model = wire_model.into();
        self
    }

    pub fn with_sender(mut self, sender: ProcessRole) -> Self {
        self.sender = sender;
        self
    }

    async fn call(
        &self,
        method: &str,
        payload: Value,
        timeout_ms: u64,
        request: Option<&GenerationRequest>,
    ) -> HarnessResult<Value> {
        let sequence = self.sequence.fetch_add(1, Ordering::SeqCst) + 1;
        let envelope = IpcEnvelope {
            version: API_VERSION,
            sequence,
            sender: self.sender,
            target: ProcessRole::ModelBackend,
            method: method.to_string(),
            run_id: request.and_then(|request| request.run_id.clone()),
            deadline_ms: if timeout_ms == 0 {
                0
            } else {
                now_ms().saturating_add(timeout_ms)
            },
            payload,
        };
        let reply = with_deadline(method, timeout_ms, self.transport.call(envelope)).await?;
        if reply.sequence != sequence {
            return Err(HarnessError::ipc(format!(
                "reply sequence {} does not answer request {sequence}",
                reply.sequence
            )));
        }
        reply.result
    }

    fn generate_payload(&self, request: &GenerationRequest) -> HarnessResult<Value> {
        require_prefill_support(BACKEND, &self.profile, &request.prefill)?;
        require_native_tools(BACKEND, &self.profile, &request.tools)?;
        if let Some(kind) = grammar_for(&request.constraint) {
            if !self.profile.supports_grammar(kind) {
                return Err(unsupported_constraint(BACKEND, &request.constraint));
            }
        }
        let messages = with_prefill(
            prepare_messages(&self.profile, &request.messages),
            &request.prefill,
        );
        Ok(json!({
            "model": self.wire_model,
            "messages": messages,
            "tools": request.tools,
            "constraint": request.constraint,
            "sampling": request.sampling,
            "prefill": request.prefill,
            "cache_key": request.cache_key,
            "stable_prefix_messages": request.stable_prefix_messages,
        }))
    }

    async fn generate_inner(
        &self,
        request: &GenerationRequest,
        sink: Option<&Arc<dyn TokenSink>>,
        started: Instant,
    ) -> HarnessResult<GenerationResponse> {
        let payload = self.generate_payload(request)?;
        let value = self
            .call(METHOD_GENERATE, payload, request.timeout_ms, Some(request))
            .await?;
        let outcome = parse_outcome(&value)?;
        emit_prefill(sink, &request.prefill);
        if let (Some(sink), false) = (sink, outcome.text.is_empty()) {
            let continuation = outcome
                .text
                .strip_prefix(request.prefill.as_str())
                .unwrap_or(&outcome.text);
            if !continuation.is_empty() {
                sink.on_text(continuation);
            }
        }
        Ok(outcome.into_response(request.model.clone(), &request.prefill, started))
    }
}

impl ModelBackend for MlxBridgeBackend {
    fn profile(&self) -> ModelCapabilityProfile {
        self.profile.clone()
    }

    fn generate<'a>(
        &'a self,
        request: GenerationRequest,
        sink: Option<Arc<dyn TokenSink>>,
    ) -> BoxFuture<'a, HarnessResult<GenerationResponse>> {
        Box::pin(async move {
            let started = Instant::now();
            self.generate_inner(&request, sink.as_ref(), started).await
        })
    }

    fn prewarm<'a>(
        &'a self,
        prefix: Vec<ChatMessage>,
        cache_key: String,
    ) -> BoxFuture<'a, HarnessResult<PrewarmReport>> {
        Box::pin(async move {
            let started = Instant::now();
            let payload = json!({
                "model": self.wire_model,
                "messages": prepare_messages(&self.profile, &prefix),
                "cache_key": cache_key,
            });
            let value = self
                .call(METHOD_PREWARM, payload, CONTROL_TIMEOUT_MS, None)
                .await?;
            Ok(PrewarmReport {
                cached_tokens: u64_at(&value, &["cached_tokens"]),
                latency_ms: elapsed_ms(started),
            })
        })
    }

    fn health<'a>(&'a self) -> BoxFuture<'a, HarnessResult<BackendHealth>> {
        Box::pin(async move {
            let value = self
                .call(
                    METHOD_HEALTH,
                    json!({"model": self.wire_model}),
                    CONTROL_TIMEOUT_MS,
                    None,
                )
                .await?;
            Ok(BackendHealth {
                loaded: value
                    .get("loaded")
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
                resident_memory_mb: u64_at(&value, &["resident_memory_mb"]),
                queue_depth: u32::try_from(u64_at(&value, &["queue_depth"])).unwrap_or(u32::MAX),
            })
        })
    }

    fn unload<'a>(&'a self) -> BoxFuture<'a, HarnessResult<()>> {
        Box::pin(async move {
            self.call(
                METHOD_UNLOAD,
                json!({"model": self.wire_model}),
                CONTROL_TIMEOUT_MS,
                None,
            )
            .await?;
            Ok(())
        })
    }
}

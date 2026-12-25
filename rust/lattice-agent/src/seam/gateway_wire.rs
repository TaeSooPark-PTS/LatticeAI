use std::collections::VecDeque;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use lattice_harness_api::exec::{
    BudgetCell, ExecContext, ExecContextInit, ExecIds, InferenceEvent, InferencePort,
    InferenceRequest, Ports, Principal, Priority, TraceSink, WorkspaceScope,
};
use lattice_harness_api::ids::{ModelId, RunId};
use lattice_harness_api::model::{
    BackendHealth, BackendKind, ChatMessage, Constraint, GenerationRequest, GenerationResponse,
    ModelBackend, ModelCapabilityProfile, ModelLocality, ModelRouter, ModelTier, PrewarmReport,
    PromptCaching, Role, RoutingDecision, RoutingRequest, StopReason, TokenSink, TokenUsage,
    ToolCallingMode,
};
use lattice_harness_api::{BoxFuture, HarnessError, HarnessResult};

use super::worker::{
    Completion, CompletionFuture, CompletionTransport, OpenAiCompatTransport, TurnMessage,
    WorkerError,
};

const RECENT_EVENTS: usize = 256;

#[derive(Debug, Clone, PartialEq)]
pub struct CompletionParts {
    pub context: String,
    pub history: Vec<TurnMessage>,
    pub message: String,
    pub max_tokens: u32,
    pub temperature: f64,
    pub stop: Vec<String>,
    pub prefix: String,
}

impl CompletionParts {
    pub fn from_request(request: &GenerationRequest) -> Self {
        let text_of = |role: Role, message: Option<&ChatMessage>| {
            message
                .filter(|message| message.role == role)
                .map(ChatMessage::joined_text)
                .unwrap_or_default()
        };
        let temperature = request.sampling.temperature;
        let messages = &request.messages;
        let start = usize::from(messages.first().is_some_and(|m| m.role == Role::System));
        let end = if messages.last().is_some_and(|m| m.role == Role::User) {
            messages.len() - 1
        } else {
            messages.len()
        };
        let history = messages
            .get(start..end.max(start))
            .unwrap_or_default()
            .iter()
            .filter_map(|message| match message.role {
                Role::User => Some(TurnMessage::user(message.joined_text())),
                Role::Assistant => Some(TurnMessage::assistant(message.joined_text())),
                _ => None,
            })
            .collect();
        Self {
            context: text_of(Role::System, request.messages.first()),
            history,
            message: text_of(Role::User, request.messages.last()),
            max_tokens: request.sampling.max_tokens,
            temperature: temperature
                .to_string()
                .parse::<f64>()
                .unwrap_or(f64::from(temperature)),
            stop: request.sampling.stop.clone(),
            prefix: request.prefill.clone(),
        }
    }

    pub fn completion<'a>(
        &'a self,
        model_id: Option<&'a str>,
        stop: &'a [&'a str],
    ) -> Completion<'a> {
        Completion {
            model_id,
            message: &self.message,
            context: &self.context,
            history: &self.history,
            max_tokens: self.max_tokens,
            temperature: self.temperature,
            stop,
            prefix: &self.prefix,
        }
    }

    pub fn stop_refs(&self) -> Vec<&str> {
        self.stop.iter().map(String::as_str).collect()
    }
}

#[derive(Default)]
struct BoundedTraceSink {
    events: Mutex<VecDeque<InferenceEvent>>,
}

impl BoundedTraceSink {
    fn snapshot(&self) -> Vec<InferenceEvent> {
        self.events
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .iter()
            .cloned()
            .collect()
    }
}

impl TraceSink for BoundedTraceSink {
    fn record_inference(&self, event: InferenceEvent) {
        let mut guard = self
            .events
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if guard.len() == RECENT_EVENTS {
            guard.pop_front();
        }
        guard.push_back(event);
    }
}

pub struct GatewayCompletionTransport {
    label: String,
    port: Arc<dyn InferencePort>,
    events: Arc<BoundedTraceSink>,
    runs: AtomicU64,
}

impl std::fmt::Debug for GatewayCompletionTransport {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("GatewayCompletionTransport")
            .field("label", &self.label)
            .finish()
    }
}

impl GatewayCompletionTransport {
    pub fn new(label: impl Into<String>, port: Arc<dyn InferencePort>) -> Self {
        Self {
            label: label.into(),
            port,
            events: Arc::default(),
            runs: AtomicU64::new(0),
        }
    }

    pub fn inference_events(&self) -> Vec<InferenceEvent> {
        self.events.snapshot()
    }
}

impl CompletionTransport for GatewayCompletionTransport {
    fn label(&self) -> String {
        self.label.clone()
    }

    fn complete<'a>(&'a self, request: Completion<'a>) -> CompletionFuture<'a> {
        self.complete_within(None, request)
    }

    fn complete_within<'a>(
        &'a self,
        scope: Option<&'a ExecContext>,
        request: Completion<'a>,
    ) -> CompletionFuture<'a> {
        self.infer(scope, InferenceRequest::from(&request))
    }

    fn constrained<'a>(
        &'a self,
        scope: Option<&'a ExecContext>,
        request: Completion<'a>,
        grammar: &'a str,
    ) -> CompletionFuture<'a> {
        let mut inference = InferenceRequest::from(&request);
        inference.constraint = Constraint::Gbnf {
            grammar: grammar.to_string(),
        };
        self.infer(scope, inference)
    }
}

impl GatewayCompletionTransport {
    fn infer<'a>(
        &'a self,
        scope: Option<&'a ExecContext>,
        inference: InferenceRequest,
    ) -> CompletionFuture<'a> {
        if let Some(parent) = scope {
            let port = Arc::clone(&self.port);
            return Box::pin(async move {
                port.infer(parent, inference, None)
                    .await
                    .map(|response| response.text)
                    .map_err(|error| WorkerError(error.to_string()))
            });
        }
        let run = self.runs.fetch_add(1, Ordering::Relaxed) + 1;
        let port = Arc::clone(&self.port);
        let trace: Arc<dyn TraceSink> = self.events.clone();
        let label = self.label.clone();
        Box::pin(async move {
            let init = ExecContextInit {
                ids: ExecIds {
                    run_id: RunId::new(format!("agent-direct-{run}")),
                    session_id: label.clone(),
                    label,
                },
                principal: Principal::local_owner(),
                workspace: WorkspaceScope {
                    workspace_id: "personal".into(),
                    root: None,
                },
                priority: Priority::Agent,
                deadline: None,
                budget: Arc::new(BudgetCell::unlimited()),
                trace,
                ports: Arc::new(Ports {
                    inference: Some(Arc::clone(&port)),
                    ..Ports::default()
                }),
            };
            let ctx = ExecContext::new(init);
            port.infer(&ctx, inference, None)
                .await
                .map(|response| response.text)
                .map_err(|error| WorkerError(error.to_string()))
        })
    }
}

pub struct OpenAiCompatBackend {
    transport: OpenAiCompatTransport,
    profile: ModelCapabilityProfile,
}

impl OpenAiCompatBackend {
    pub fn new(transport: OpenAiCompatTransport, model_id: impl Into<String>) -> Self {
        Self {
            transport,
            profile: ModelCapabilityProfile {
                model_id: ModelId::new(model_id),
                backend: BackendKind::OpenAiCompatible,
                tier: ModelTier::Mid,
                locality: ModelLocality::Local,
                context_window: 8192,
                max_output_tokens: 4096,
                native_tool_calling: false,
                parallel_tool_calls: false,
                grammars: Vec::new(),
                json_mode: false,
                vision: false,
                supports_prefill: true,
                tool_role: false,
                prompt_caching: PromptCaching::KvPrefix,
                measured_json_reliability: 0.0,
                resident_memory_mb: 0,
                tokens_per_second: 0.0,
                cost_per_mtok_in: 0.0,
                cost_per_mtok_out: 0.0,
                image_caption: false,
                image_generation: false,
            },
        }
    }
}

impl ModelBackend for OpenAiCompatBackend {
    fn profile(&self) -> ModelCapabilityProfile {
        self.profile.clone()
    }

    fn generate<'a>(
        &'a self,
        request: GenerationRequest,
        _sink: Option<Arc<dyn TokenSink>>,
    ) -> BoxFuture<'a, HarnessResult<GenerationResponse>> {
        Box::pin(async move {
            let started = Instant::now();
            let parts = CompletionParts::from_request(&request);
            let stops = parts.stop_refs();
            let model_override =
                (!request.model.as_str().is_empty()).then_some(request.model.as_str());
            let completion = parts.completion(model_override, &stops);
            let text = self
                .transport
                .complete(completion)
                .await
                .map_err(|error| HarnessError::backend("openai_compatible", error.0, false))?;
            Ok(GenerationResponse {
                model: request.model,
                text,
                tool_calls: Vec::new(),
                stop_reason: StopReason::EndTurn,
                usage: TokenUsage::default(),
                latency_ms: u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX),
            })
        })
    }

    fn prewarm<'a>(
        &'a self,
        _prefix: Vec<ChatMessage>,
        _cache_key: String,
    ) -> BoxFuture<'a, HarnessResult<PrewarmReport>> {
        Box::pin(async { Ok(PrewarmReport::default()) })
    }

    fn health<'a>(&'a self) -> BoxFuture<'a, HarnessResult<BackendHealth>> {
        Box::pin(async {
            Ok(BackendHealth {
                loaded: true,
                resident_memory_mb: 0,
                queue_depth: 0,
            })
        })
    }

    fn unload<'a>(&'a self) -> BoxFuture<'a, HarnessResult<()>> {
        Box::pin(async { Ok(()) })
    }
}

pub struct OpenAiCompatRouter {
    backend: Arc<dyn ModelBackend>,
}

impl OpenAiCompatRouter {
    pub fn new(backend: Arc<dyn ModelBackend>) -> Self {
        Self { backend }
    }
}

impl ModelRouter for OpenAiCompatRouter {
    fn route(&self, _request: &RoutingRequest) -> HarnessResult<RoutingDecision> {
        let profile = self.backend.profile();
        Ok(RoutingDecision {
            model: profile.model_id,
            mode: ToolCallingMode::JsonRepair,
            tier: profile.tier,
            reason: "direct agent completion backend".into(),
        })
    }

    fn backend(&self, _model: &ModelId) -> Option<Arc<dyn ModelBackend>> {
        Some(Arc::clone(&self.backend))
    }
}

#[cfg(test)]
mod tests;

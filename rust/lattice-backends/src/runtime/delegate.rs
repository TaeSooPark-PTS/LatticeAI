use std::collections::VecDeque;
use std::sync::{Arc, Mutex, Weak};
use std::time::Instant;

use std::sync::atomic::Ordering;

use lattice_harness_api::exec::{
    BudgetCell, ExecContext, ExecContextInit, ExecIds, InferenceEvent, InferencePort,
    InferenceRequest, Ports, Principal, Priority, TraceSink, WorkspaceScope,
};
use lattice_harness_api::ids::{ModelId, RunId};
use lattice_harness_api::model::{
    BackendHealth, BackendKind, GenerationRequest, GenerationResponse, ModelBackend,
    ModelCapabilityProfile, ModelLocality, ModelRouter, ModelTier, PrewarmReport, PromptCaching,
    RoutingDecision, RoutingRequest, StopReason, TokenSink, TokenUsage, ToolCallingMode,
};
use lattice_harness_api::{BoxFuture, HarnessError, HarnessResult};
use serde_json::{json, Value};

use super::gateway_wire::chat_turn;
use super::mlx::MlxPrompt;
use super::prompt::apply_stop_strings;
use super::registry::LoadedModel;
use super::{remote, Generation, ModelRuntime, RuntimeError};

pub const RUNTIME_BACKEND: &str = "model-runtime";
const RECENT_EVENTS: usize = 256;

pub fn backend_kind(model: &LoadedModel) -> BackendKind {
    match model {
        LoadedModel::Mlx { .. } => BackendKind::Mlx,
        LoadedModel::Remote { provider, .. } => match provider.as_str() {
            "llamacpp" => BackendKind::LlamaCpp,
            "ollama" => BackendKind::Ollama,
            "anthropic" => BackendKind::Anthropic,
            "gemini" | "google" => BackendKind::Gemini,
            _ => BackendKind::OpenAiCompatible,
        },
    }
}

pub fn encode_error(error: &RuntimeError) -> HarnessError {
    HarnessError::Backend {
        backend: RUNTIME_BACKEND.into(),
        detail: json!({"status": error.status, "detail": error.detail}).to_string(),
        transient: false,
    }
}

pub fn decode_error(error: HarnessError) -> RuntimeError {
    if let HarnessError::Backend {
        backend, detail, ..
    } = &error
    {
        if backend == RUNTIME_BACKEND {
            if let Ok(value) = serde_json::from_str::<Value>(detail) {
                if let Some(status) = value["status"].as_u64().and_then(|s| u16::try_from(s).ok()) {
                    return RuntimeError::structured(status, value["detail"].clone());
                }
            }
        }
    }
    RuntimeError::new(500, error.to_string())
}

pub struct RuntimeModelBackend {
    runtime: Weak<ModelRuntime>,
}

impl RuntimeModelBackend {
    pub fn new(runtime: Weak<ModelRuntime>) -> Self {
        Self { runtime }
    }

    fn runtime(&self) -> HarnessResult<Arc<ModelRuntime>> {
        self.runtime
            .upgrade()
            .ok_or_else(|| HarnessError::not_found("model runtime is shutting down"))
    }
}

impl ModelBackend for RuntimeModelBackend {
    fn profile(&self) -> ModelCapabilityProfile {
        let loaded = self
            .runtime
            .upgrade()
            .and_then(|runtime| runtime.loaded(None));
        let (model_id, backend) = match &loaded {
            Some((key, model)) => (ModelId::new(key), backend_kind(model)),
            None => (ModelId::new(RUNTIME_BACKEND), BackendKind::OpenAiCompatible),
        };
        ModelCapabilityProfile {
            model_id,
            backend,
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
        }
    }

    fn generate<'a>(
        &'a self,
        request: GenerationRequest,
        _sink: Option<Arc<dyn TokenSink>>,
    ) -> BoxFuture<'a, HarnessResult<GenerationResponse>> {
        Box::pin(async move {
            let runtime = self.runtime()?;
            let started = Instant::now();
            let text = runtime
                .dispatch(&request)
                .await
                .map_err(|error| encode_error(&error))?;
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
        _prefix: Vec<lattice_harness_api::model::ChatMessage>,
        _cache_key: String,
    ) -> BoxFuture<'a, HarnessResult<PrewarmReport>> {
        Box::pin(async { Ok(PrewarmReport::default()) })
    }

    fn health<'a>(&'a self) -> BoxFuture<'a, HarnessResult<BackendHealth>> {
        Box::pin(async move {
            Ok(BackendHealth {
                loaded: self.runtime()?.llm_ready(),
                resident_memory_mb: 0,
                queue_depth: 0,
            })
        })
    }

    fn unload<'a>(&'a self) -> BoxFuture<'a, HarnessResult<()>> {
        Box::pin(async { Ok(()) })
    }
}

pub struct RuntimeRouter {
    backend: Arc<dyn ModelBackend>,
}

impl RuntimeRouter {
    pub fn new(backend: Arc<dyn ModelBackend>) -> Self {
        Self { backend }
    }
}

impl ModelRouter for RuntimeRouter {
    fn route(&self, _request: &RoutingRequest) -> HarnessResult<RoutingDecision> {
        let profile = self.backend.profile();
        Ok(RoutingDecision {
            model: profile.model_id,
            mode: ToolCallingMode::JsonRepair,
            tier: profile.tier,
            reason: "model runtime serves the loaded model".into(),
        })
    }

    fn backend(&self, _model: &ModelId) -> Option<Arc<dyn ModelBackend>> {
        Some(Arc::clone(&self.backend))
    }
}

#[derive(Default)]
pub struct RecentInferenceEvents {
    events: Mutex<VecDeque<InferenceEvent>>,
}

impl RecentInferenceEvents {
    pub fn snapshot(&self) -> Vec<InferenceEvent> {
        self.events
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .iter()
            .cloned()
            .collect()
    }
}

impl TraceSink for RecentInferenceEvents {
    fn record_inference(&self, event: InferenceEvent) {
        let mut events = self
            .events
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if events.len() == RECENT_EVENTS {
            events.pop_front();
        }
        events.push_back(event);
    }
}

impl ModelRuntime {
    pub fn install_inference(
        &self,
        port: Arc<dyn lattice_harness_api::exec::InferencePort>,
    ) -> bool {
        self.inference.set(port).is_ok()
    }

    pub fn inference_installed(&self) -> bool {
        self.inference.get().is_some()
    }

    pub fn inference_events(&self) -> Vec<InferenceEvent> {
        self.inference_events.snapshot()
    }

    pub(crate) fn loaded(&self, requested: Option<&str>) -> Option<(String, LoadedModel)> {
        self.resolve(requested).ok().flatten()
    }

    pub(crate) async fn dispatch(
        &self,
        request: &GenerationRequest,
    ) -> Result<String, RuntimeError> {
        let Some((_, model)) = self.resolve(Some(request.model.as_str()))? else {
            return Err(RuntimeError::new(400, "No model."));
        };
        let turn = chat_turn(request);
        match model {
            LoadedModel::Remote {
                model, endpoint, ..
            } => {
                let text = remote::complete(&self.client, &endpoint, &model, &turn)
                    .await
                    .map_err(|detail| RuntimeError::new(500, detail))?;
                Ok(apply_stop_strings(&text, &turn.stop))
            }
            LoadedModel::Mlx { model_id, .. } => {
                let prompt = MlxPrompt {
                    model_id,
                    system: turn.system.clone(),
                    message: turn.message.clone(),
                    messages: turn.messages.clone(),
                    prefix: turn.prefix.clone().filter(|prefix| !prefix.is_empty()),
                    max_tokens: turn.max_tokens,
                    temperature: turn.temperature,
                    stop: turn.stop.clone(),
                    image_path: None,
                    sampling: turn.sampling.clone(),
                };
                let text = self
                    .mlx
                    .generate(&prompt)
                    .await
                    .map_err(|detail| RuntimeError::new(503, detail))?;
                Ok(apply_stop_strings(&text, &turn.stop))
            }
        }
    }

    pub(crate) async fn generate_routed(
        &self,
        port: &Arc<dyn InferencePort>,
        key: &str,
        request: &Generation,
    ) -> Result<String, RuntimeError> {
        let mut inference = InferenceRequest::from(request);
        inference.model = Some(ModelId::new(key));
        let ctx = self.exec_context(Arc::clone(port));
        port.infer(&ctx, inference, None)
            .await
            .map(|response| response.text)
            .map_err(decode_error)
    }

    fn exec_context(&self, port: Arc<dyn InferencePort>) -> ExecContext {
        let run = self.inference_runs.fetch_add(1, Ordering::Relaxed) + 1;
        let trace: Arc<dyn TraceSink> = self.inference_events.clone();
        ExecContext::new(ExecContextInit {
            ids: ExecIds {
                run_id: RunId::new(format!("{RUNTIME_BACKEND}-{run}")),
                session_id: RUNTIME_BACKEND.into(),
                label: RUNTIME_BACKEND.into(),
            },
            principal: Principal::local_owner(),
            workspace: WorkspaceScope {
                workspace_id: "personal".into(),
                root: None,
            },
            priority: Priority::Interactive,
            deadline: None,
            budget: Arc::new(BudgetCell::unlimited()),
            trace,
            ports: Arc::new(Ports {
                inference: Some(port),
                ..Ports::default()
            }),
        })
    }
}

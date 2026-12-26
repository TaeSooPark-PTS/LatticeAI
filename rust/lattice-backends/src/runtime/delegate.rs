use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::Instant;

use lattice_base::resource::kv::SlotLease;
use lattice_harness_api::coverage::{CallPath, CoverageSnapshot};
use lattice_harness_api::exec::{
    BudgetCell, ExecContext, ExecContextInit, ExecIds, InferenceEvent, InferencePort,
    InferenceRequest, Ports, Principal, Priority, TraceSink, WorkspaceScope,
};
use lattice_harness_api::ids::{ModelId, RunId};
use lattice_harness_api::model::{
    BackendHealth, BackendKind, ContentPart, GenerationRequest, GenerationResponse, ModelBackend,
    ModelCapabilityProfile, ModelLocality, ModelRouter, ModelTier, PrewarmReport, PromptCaching,
    Role, RoutingDecision, RoutingRequest, StopReason, TokenSink, TokenUsage, ToolCallingMode,
};
use lattice_harness_api::{BoxFuture, HarnessError, HarnessResult};
use serde_json::{json, Value};

use super::gateway_wire::{chat_turn, turn_image};
use super::image;
use super::mlx::MlxPrompt;
use super::prompt::apply_stop_strings;
use super::providers::Endpoint;
use super::registry::LoadedModel;
use super::{remote, Asker, Generation, ModelRuntime, RuntimeError};

pub const RUNTIME_BACKEND: &str = "model-runtime";
const RECENT_EVENTS: usize = 256;

pub fn backend_kind(model: &LoadedModel) -> BackendKind {
    match model {
        #[cfg(unix)]
        LoadedModel::Native(_) => BackendKind::LlamaCpp,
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
    #[cfg(unix)]
    fn kv_backend(
        &self,
        model: &ModelId,
    ) -> Option<Arc<dyn lattice_harness_api::model_kv::KvBackend>> {
        let (_, LoadedModel::Native(engine)) =
            self.runtime.upgrade()?.loaded(Some(model.as_str()))?
        else {
            return None;
        };
        Some(engine)
    }

    fn profile(&self) -> ModelCapabilityProfile {
        let loaded = self
            .runtime
            .upgrade()
            .and_then(|runtime| runtime.loaded(None));
        let (model_id, backend) = match &loaded {
            Some((key, model)) => (ModelId::new(key), backend_kind(model)),
            None => (ModelId::new(RUNTIME_BACKEND), BackendKind::OpenAiCompatible),
        };
        let native_context = match &loaded {
            #[cfg(unix)]
            Some((_, LoadedModel::Native(engine))) => Some(engine.context_window()),
            _ => None,
        };
        let native = native_context.is_some();
        ModelCapabilityProfile {
            model_id,
            backend,
            tier: ModelTier::Mid,
            locality: ModelLocality::Local,
            context_window: native_context.unwrap_or(8192),
            max_output_tokens: 4096,
            native_tool_calling: false,
            parallel_tool_calls: false,
            grammars: if native {
                use lattice_harness_api::model::GrammarKind;
                vec![GrammarKind::JsonSchema, GrammarKind::Gbnf]
            } else {
                vec![]
            },
            json_mode: native,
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
        sink: Option<Arc<dyn TokenSink>>,
    ) -> BoxFuture<'a, HarnessResult<GenerationResponse>> {
        Box::pin(async move {
            let runtime = self.runtime()?;
            let shown = sink.map(|sink| {
                Arc::new(ShownSink {
                    sink,
                    shown: AtomicBool::new(false),
                })
            });
            let model = request.model.clone();
            let first = answer(&runtime, &request, shown.clone()).await;
            let untouched = shown
                .as_ref()
                .is_none_or(|sink| !sink.shown.load(Ordering::Acquire));
            match first {
                Err(_) if untouched && runtime.lost(Some(model.as_str())).await => {
                    answer(&runtime, &request, shown).await
                }
                outcome => outcome,
            }
        })
    }

    fn prewarm<'a>(
        &'a self,
        prefix: Vec<lattice_harness_api::model::ChatMessage>,
        cache_key: String,
    ) -> BoxFuture<'a, HarnessResult<PrewarmReport>> {
        Box::pin(async move {
            #[cfg(unix)]
            if let Some((_, LoadedModel::Native(engine))) = self.runtime()?.loaded(None) {
                return engine.prewarm(&prefix, &cache_key).await;
            }
            Ok(PrewarmReport::default())
        })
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

/// Passes text on and remembers whether any of it was shown, after which a retry would repeat it.
struct ShownSink {
    sink: Arc<dyn TokenSink>,
    shown: AtomicBool,
}

impl TokenSink for ShownSink {
    fn on_text(&self, delta: &str) {
        if !delta.is_empty() {
            self.shown.store(true, Ordering::Release);
        }
        self.sink.on_text(delta);
    }

    fn should_continue(&self) -> bool {
        self.sink.should_continue()
    }
}

/// One attempt at a request, on a model server that is brought back first if it died.
async fn answer(
    runtime: &ModelRuntime,
    request: &GenerationRequest,
    sink: Option<Arc<ShownSink>>,
) -> HarnessResult<GenerationResponse> {
    runtime
        .heal(Some(request.model.as_str()))
        .await
        .map_err(|error| encode_error(&error))?;
    #[cfg(unix)]
    if let Some((_, LoadedModel::Native(engine))) = runtime.loaded(Some(request.model.as_str())) {
        let resp = engine.generate(request.clone()).await?;
        if let Some(sink) = sink {
            sink.emit(&resp.text);
        }
        return Ok(resp);
    }
    let started = Instant::now();
    let text = match sink {
        Some(sink) => runtime.dispatch_stream(request, sink).await,
        None => runtime.dispatch(request).await,
    }
    .map_err(|error| encode_error(&error))?;
    Ok(GenerationResponse {
        model: request.model.clone(),
        text,
        tool_calls: Vec::new(),
        stop_reason: StopReason::EndTurn,
        usage: TokenUsage::default(),
        latency_ms: u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX),
    })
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
            mode: if profile.grammars.is_empty() {
                ToolCallingMode::JsonRepair
            } else {
                ToolCallingMode::ConstrainedDecoding
            },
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

fn image_path(image: Option<&image::PreparedImage>) -> Option<String> {
    image.map(|image| image.path.to_string_lossy().into_owned())
}

struct BridgeTokenSink {
    queue: Arc<Mutex<VecDeque<String>>>,
    notify: Arc<tokio::sync::Notify>,
    stopped: Arc<AtomicBool>,
}

impl TokenSink for BridgeTokenSink {
    fn on_text(&self, delta: &str) {
        if delta.is_empty() || self.stopped.load(Ordering::Acquire) {
            return;
        }
        self.queue
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .push_back(delta.to_string());
        self.notify.notify_one();
    }

    fn should_continue(&self) -> bool {
        !self.stopped.load(Ordering::Acquire)
    }
}

fn drain_stream_queue(
    queue: &Mutex<VecDeque<String>>,
    stopped: &AtomicBool,
    forward: &mut impl FnMut(String) -> bool,
) -> bool {
    loop {
        let next = queue
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .pop_front();
        let Some(piece) = next else {
            return true;
        };
        if !forward(piece) {
            stopped.store(true, Ordering::Release);
            return false;
        }
    }
}

pub fn attach_image(request: &mut InferenceRequest, raw: &str) -> bool {
    let Some(turn) = request
        .segments
        .iter_mut()
        .rev()
        .find(|segment| segment.message.role == Role::User)
    else {
        return false;
    };
    turn.message.parts.push(ContentPart::Image {
        media_type: image::media_type(raw),
        handle: raw.trim().to_string(),
    });
    true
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

    pub fn gateway_coverage(&self) -> CoverageSnapshot {
        self.coverage.snapshot()
    }

    pub(crate) fn record_call(&self) {
        self.coverage
            .record(CallPath::routed(self.inference.get().is_some()));
    }

    pub(crate) fn loaded(&self, requested: Option<&str>) -> Option<(String, LoadedModel)> {
        self.resolve(requested).ok().flatten()
    }

    /// A slot of the model server at `endpoint`, if this program runs that server.
    pub(crate) async fn slot(&self, endpoint: &Endpoint, cache_key: &str) -> Option<SlotLease> {
        let slots = self.servers().published().slots(&endpoint.base_url)?;
        Some(slots.lease(cache_key).await)
    }

    pub(crate) async fn dispatch(
        &self,
        request: &GenerationRequest,
    ) -> Result<String, RuntimeError> {
        let Some((_, model)) = self.resolve(Some(request.model.as_str()))? else {
            return Err(RuntimeError::new(400, "No model."));
        };
        let _writing = self.eye.writing();
        let turn = chat_turn(request);
        let attached = self.turn_image(&model, request);
        match model {
            #[cfg(unix)]
            LoadedModel::Native(_) => Err(RuntimeError::new(409, "model changed during dispatch")),
            LoadedModel::Remote {
                provider,
                model,
                endpoint,
            } => {
                let turn = turn.for_provider(&provider);
                let lease = self.slot(&endpoint, &request.cache_key).await;
                let text = remote::complete(&self.client, &endpoint, &model, &turn, lease)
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
                    image_path: image_path(attached.as_ref()),
                    sampling: turn.sampling.clone(),
                };
                let text = self
                    .mlx
                    .generate_scoped(&prompt, &request.cache_key)
                    .await
                    .map_err(|detail| RuntimeError::new(503, detail))?;
                drop(attached);
                Ok(apply_stop_strings(&text, &turn.stop))
            }
        }
    }

    pub(crate) async fn dispatch_stream(
        &self,
        request: &GenerationRequest,
        sink: Arc<dyn TokenSink>,
    ) -> Result<String, RuntimeError> {
        let Some((_, model)) = self.resolve(Some(request.model.as_str()))? else {
            return Err(RuntimeError::new(400, "No model."));
        };
        let _writing = self.eye.writing();
        let mut turn = chat_turn(request);
        let attached = self.turn_image(&model, request);
        turn.prefix = None;
        turn.stop.clear();
        let mut collected = String::new();
        let mut forward = |chunk: String| -> bool {
            if !sink.should_continue() {
                return false;
            }
            collected.push_str(&chunk);
            sink.emit(&chunk)
        };
        match model {
            #[cfg(unix)]
            LoadedModel::Native(_) => Err(RuntimeError::new(409, "model changed during dispatch")),
            LoadedModel::Remote {
                provider,
                model,
                endpoint,
            } => {
                let turn = turn.for_provider(&provider);
                let lease = self.slot(&endpoint, &request.cache_key).await;
                remote::stream(&self.client, &endpoint, &model, &turn, lease, &mut forward)
                    .await
                    .map_err(|detail| RuntimeError::new(500, detail))?;
                Ok(collected)
            }
            LoadedModel::Mlx { model_id, .. } => {
                let prompt = MlxPrompt {
                    model_id,
                    system: turn.system,
                    message: turn.message,
                    messages: turn.messages,
                    prefix: None,
                    max_tokens: turn.max_tokens,
                    temperature: turn.temperature,
                    stop: Vec::new(),
                    image_path: image_path(attached.as_ref()),
                    sampling: turn.sampling,
                };
                self.mlx
                    .stream_scoped(&prompt, &request.cache_key, &mut forward)
                    .await
                    .map_err(|detail| RuntimeError::new(503, detail))?;
                drop(attached);
                Ok(collected)
            }
        }
    }

    pub(crate) async fn generate_routed(
        &self,
        port: &Arc<dyn InferencePort>,
        key: &str,
        request: &Generation,
        image: Option<&str>,
        scope: Option<&ExecContext>,
    ) -> Result<String, RuntimeError> {
        let mut inference = InferenceRequest::from(request);
        inference.model = Some(ModelId::new(key));
        if let Some(raw) = image {
            attach_image(&mut inference, raw);
        }
        let ctx = self.scoped_exec_context(Arc::clone(port), scope, request.asker.as_ref());
        port.infer(&ctx, inference, None)
            .await
            .map(|response| response.text)
            .map_err(decode_error)
    }

    pub(crate) async fn stream_routed(
        &self,
        port: &Arc<dyn InferencePort>,
        key: &str,
        request: &Generation,
        image: Option<&str>,
        forward: &mut impl FnMut(String) -> bool,
    ) -> Result<(), RuntimeError> {
        let mut inference = InferenceRequest::from(request);
        inference.model = Some(ModelId::new(key));
        if let Some(raw) = image {
            attach_image(&mut inference, raw);
        }
        inference.prefill.clear();
        inference.stop.clear();
        if let lattice_harness_api::model::SamplingIntent::Override(ref mut params) =
            inference.sampling
        {
            params.stop.clear();
        }
        let ctx = self.exec_context(Arc::clone(port), request.asker.as_ref());
        let queue = Arc::new(Mutex::new(VecDeque::new()));
        let notify = Arc::new(tokio::sync::Notify::new());
        let stopped = Arc::new(AtomicBool::new(false));
        let sink: Arc<dyn TokenSink> = Arc::new(BridgeTokenSink {
            queue: Arc::clone(&queue),
            notify: Arc::clone(&notify),
            stopped: Arc::clone(&stopped),
        });
        let fut = port.infer(&ctx, inference, Some(sink));
        tokio::pin!(fut);
        let outcome = loop {
            tokio::select! {
                biased;
                _ = notify.notified() => {
                    if !drain_stream_queue(&queue, &stopped, forward) {
                        ctx.cancel();
                    }
                }
                result = &mut fut => {
                    if !stopped.load(Ordering::Acquire) {
                        let _ = drain_stream_queue(&queue, &stopped, forward);
                    }
                    break result;
                }
            }
        };
        match outcome {
            Ok(_) => Ok(()),
            Err(HarnessError::Cancelled { .. }) if stopped.load(Ordering::Acquire) => Ok(()),
            Err(error) => Err(decode_error(error)),
        }
    }

    fn turn_image(
        &self,
        model: &LoadedModel,
        request: &GenerationRequest,
    ) -> Option<image::PreparedImage> {
        if !matches!(model, LoadedModel::Mlx { .. }) {
            return None;
        }
        let raw = turn_image(request).filter(|raw| !raw.trim().is_empty())?;
        image::prepare_image(raw, &self.config.scratch_dir).ok()
    }

    fn scoped_exec_context(
        &self,
        port: Arc<dyn InferencePort>,
        scope: Option<&ExecContext>,
        asker: Option<&Asker>,
    ) -> ExecContext {
        let Some(parent) = scope else {
            return self.exec_context(port, asker);
        };
        let trace: Arc<dyn TraceSink> = self.inference_events.clone();
        let mut ports = Ports {
            inference: Some(port),
            ..Ports::default()
        };
        ports.resources = parent
            .ports()
            .resources
            .clone()
            .or_else(|| self.resource_port.get().cloned());
        ExecContext::new_under(
            parent,
            ExecContextInit {
                ids: ExecIds {
                    run_id: parent.ids().run_id.clone(),
                    session_id: parent.ids().session_id.clone(),
                    label: RUNTIME_BACKEND.into(),
                },
                principal: parent.principal().clone(),
                workspace: parent.workspace().clone(),
                priority: parent.priority(),
                deadline: parent.deadline(),
                budget: parent.shared_budget(),
                trace,
                ports: Arc::new(ports),
            },
        )
    }

    /// A request that names nobody gets a session of its own, so that no other request ever
    /// continues its prompt.
    fn exec_context(&self, port: Arc<dyn InferencePort>, asker: Option<&Asker>) -> ExecContext {
        let run = self.inference_runs.fetch_add(1, Ordering::Relaxed) + 1;
        let trace: Arc<dyn TraceSink> = self.inference_events.clone();
        ExecContext::new(ExecContextInit {
            ids: ExecIds {
                run_id: RunId::new(format!("{RUNTIME_BACKEND}-{run}")),
                session_id: asker.map_or_else(
                    || format!("{RUNTIME_BACKEND}-{run}"),
                    |asker| asker.person.clone(),
                ),
                label: RUNTIME_BACKEND.into(),
            },
            principal: Principal::local_owner(),
            workspace: WorkspaceScope {
                workspace_id: asker.map_or("personal", |asker| &asker.workspace).into(),
                root: None,
            },
            priority: Priority::Interactive,
            deadline: None,
            budget: Arc::new(BudgetCell::unlimited()),
            trace,
            ports: Arc::new(Ports {
                inference: Some(port),
                resources: self.resource_port.get().cloned(),
                ..Ports::default()
            }),
        })
    }
}

use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use lattice_harness_api::exec::{
    CancelHandle, ExecContext, InferenceEvent, InferencePort, InferenceRequest,
};
use lattice_harness_api::ids::ModelId;
use lattice_harness_api::model::{
    BackendKind, Constraint, DecisionCode, Difficulty, GenerationRequest, GenerationResponse,
    ModelBackend, ModelRouter, ReasoningControl, RepairKind, RoutingRequest, SamplingParams,
    StopReason, TaskClass, TaskKind, TokenSink,
};
use lattice_harness_api::{BoxFuture, HarnessError, HarnessResult};

mod governor;
use crate::compute_controller::{
    CandidateVerifier, ComputeController, ComputeVerdict, VerificationOutcome,
};
use crate::constraint_planner::ConstraintStrategy;
use crate::output_guard::OutputGuard;
use crate::prompt::PromptCompiler;
use crate::reasoning::{ReasoningPlanner, ThinkingDelimiters};
use crate::sampling::{EngineSamplingCaps, SamplingResolver};
pub use governor::InferenceGovernor;

#[derive(Clone, Default)]
pub struct GatewayMetadata {
    pub model_digest: String,
    pub engine_build: String,
    pub plan_hash: String,
    pub recommended_sampling: Option<SamplingParams>,
    pub estimated_decode_tps: Option<f32>,
    pub thinking_delimiters: Option<ThinkingDelimiters>,
    pub constraint_strategy: Option<ConstraintStrategy>,
    pub derived_stop_strings: Vec<String>,
}

pub type MetadataProvider = Arc<dyn Fn(&ModelId) -> Option<GatewayMetadata> + Send + Sync>;

pub struct InferenceGateway {
    router: Arc<dyn ModelRouter>,
    metadata: GatewayMetadata,
    metadata_provider: Option<MetadataProvider>,
    governor: InferenceGovernor,
    calls: AtomicU64,
}

impl InferenceGateway {
    pub fn new(router: Arc<dyn ModelRouter>) -> Self {
        Self {
            router,
            metadata: GatewayMetadata::default(),
            metadata_provider: None,
            governor: InferenceGovernor::default(),
            calls: AtomicU64::new(0),
        }
    }

    pub fn with_metadata(mut self, metadata: GatewayMetadata) -> Self {
        self.metadata = metadata;
        self
    }

    pub fn with_metadata_provider(mut self, provider: MetadataProvider) -> Self {
        self.metadata_provider = Some(provider);
        self
    }

    fn effective_metadata(&self, model: &ModelId) -> GatewayMetadata {
        self.metadata_provider
            .as_ref()
            .and_then(|provider| provider(model))
            .unwrap_or_else(|| self.metadata.clone())
    }

    pub fn call_count(&self) -> u64 {
        self.calls.load(Ordering::Acquire)
    }

    pub async fn infer_with_compute(
        &self,
        ctx: &ExecContext,
        request: InferenceRequest,
        difficulty: f32,
        area_capability: f32,
        controller: &ComputeController,
        verifier: Option<&dyn CandidateVerifier>,
    ) -> HarnessResult<ComputeVerdict> {
        ctx.check()?;
        let deadline_allows = ctx.remaining_wall().is_none_or(|d| d.as_secs() >= 4);
        if !controller.should_scale(difficulty, area_capability, deadline_allows) {
            let resp = self.infer(ctx, request, None).await?;
            return Ok(match verifier {
                Some(v) => match v.verify(&resp.text) {
                    VerificationOutcome::Pass { score } => ComputeVerdict::Verified {
                        text: resp.text,
                        score,
                        attempts: 1,
                        passed_attempts: 1,
                    },
                    VerificationOutcome::Fail { reason } => ComputeVerdict::NeedsReview {
                        attempts: 1,
                        reasons: vec![reason],
                    },
                },
                None => ComputeVerdict::Verified {
                    text: resp.text,
                    score: 1.0,
                    attempts: 1,
                    passed_attempts: 1,
                },
            });
        }
        let call_seq = self.calls.fetch_add(1, Ordering::AcqRel) + 1;
        let call_id = format!("{}-compute-{call_seq}", ctx.ids().run_id.as_str());
        let (model_id, raw) = self.resolve_backend(&request)?;
        let governed = governor::GovernedBackend {
            ctx,
            inner: raw.as_ref(),
            governor: &self.governor,
        };
        let backend = &governed;
        let metadata = self.effective_metadata(&model_id);
        let profile = backend.profile();
        let compiled = PromptCompiler::compile_with_report(request.segments)?;
        let mut resolved = SamplingResolver::resolve(
            request.task,
            &request.sampling,
            None,
            metadata.recommended_sampling.as_ref(),
            engine_caps(profile.backend),
        );
        resolved.params.max_tokens = request.max_tokens;
        if !request.stop.is_empty() {
            resolved.params.stop = request.stop;
        } else if !metadata.derived_stop_strings.is_empty() {
            resolved.params.stop = metadata.derived_stop_strings.clone();
        }
        let constraint = match metadata.constraint_strategy {
            Some(ConstraintStrategy::PromptAndRepair) => Constraint::None,
            _ => request.constraint,
        };
        let base_req = GenerationRequest {
            model: model_id,
            messages: compiled.messages,
            tools: request.tools,
            constraint,
            sampling: resolved.params,
            prefill: request.prefill,
            cache_key: request.cache_key,
            stable_prefix_messages: compiled.stable_prefix_messages,
            run_id: Some(ctx.ids().run_id.clone()),
            timeout_ms: request.timeout_ms,
        };
        let started = Instant::now();
        let verdict = match verifier {
            Some(v) => controller.best_of_n(backend, base_req, 3, v).await?,
            None => controller.self_consistency(backend, base_req, 3).await?,
        };
        let elapsed_ms = u32::try_from(started.elapsed().as_millis()).unwrap_or(u32::MAX);
        let decode_tokens = match &verdict {
            ComputeVerdict::Verified { text, .. } => u32::try_from(text.len() / 4).unwrap_or(0),
            ComputeVerdict::NeedsReview { .. } => 0,
        };
        ctx.record_inference(InferenceEvent {
            call_id,
            task: request.task,
            model_digest: metadata.model_digest,
            engine: engine_label(profile.backend).to_string(),
            engine_build: metadata.engine_build,
            template_hash: compiled.static_session_hash,
            plan_hash: metadata.plan_hash,
            prompt_tokens: 0,
            cached_tokens: 0,
            cached_tokens_estimated: false,
            prefill_ms: 0,
            ttft_ms: elapsed_ms,
            decode_tokens,
            decode_ms: elapsed_ms,
            think_tokens: 0,
            repairs: Vec::new(),
            stop: StopReason::EndTurn,
            decisions: resolved.decisions,
        });
        Ok(verdict)
    }

    fn resolve_backend(
        &self,
        request: &InferenceRequest,
    ) -> HarnessResult<(ModelId, Arc<dyn ModelBackend>)> {
        if let Some(model) = &request.model {
            if let Some(backend) = self.router.backend(model) {
                return Ok((model.clone(), backend));
            }
            return Err(HarnessError::not_found(format!(
                "model backend `{}` not registered",
                model.as_str()
            )));
        }
        let routing = RoutingRequest {
            task_kind: map_task_kind(request.task),
            difficulty: Difficulty {
                score: 0.5,
                signals: Vec::new(),
            },
            needs_tools: !request.tools.is_empty(),
            needs_vision: false,
            estimated_input_tokens: 0,
            prior_failures: 0,
            allow_cloud: false,
            sensitive: false,
            excluded: Vec::new(),
        };
        let decision = self.router.route(&routing)?;
        let backend = self
            .router
            .backend(&decision.model)
            .ok_or_else(|| HarnessError::not_found("routed backend missing"))?;
        Ok((decision.model, backend))
    }
}

fn map_task_kind(task: TaskClass) -> TaskKind {
    match task {
        TaskClass::Chat | TaskClass::GroundedAnswer => TaskKind::Chat,
        TaskClass::AgentPlan => TaskKind::Plan,
        TaskClass::AgentAction | TaskClass::Probe => TaskKind::Execute,
        TaskClass::Extraction => TaskKind::Extract,
        TaskClass::Code => TaskKind::Code,
        TaskClass::Summarize => TaskKind::Summarize,
    }
}

fn engine_caps(backend: BackendKind) -> EngineSamplingCaps {
    match backend {
        BackendKind::LlamaCpp => EngineSamplingCaps::LLAMA_CPP,
        BackendKind::Mlx => EngineSamplingCaps::MLX,
        BackendKind::Ollama => EngineSamplingCaps::OLLAMA,
        _ => EngineSamplingCaps::OPENAI_COMPAT,
    }
}

fn engine_label(backend: BackendKind) -> &'static str {
    match backend {
        BackendKind::Ollama => "ollama",
        BackendKind::LlamaCpp => "llamacpp",
        BackendKind::Mlx => "mlx",
        BackendKind::OpenAiCompatible => "openai_compatible",
        BackendKind::Anthropic => "anthropic",
        BackendKind::Gemini => "gemini",
        BackendKind::Mock => "mock",
    }
}

struct StreamingGuardSink {
    inner: Arc<dyn TokenSink>,
    guard: Mutex<OutputGuard>,
    cancel: CancelHandle,
    started: Instant,
    first_token_ms: AtomicU32,
    loop_triggered: AtomicBool,
}

impl StreamingGuardSink {
    fn new(
        inner: Arc<dyn TokenSink>,
        max_think_tokens: Option<u32>,
        cancel: CancelHandle,
        started: Instant,
    ) -> Self {
        Self {
            inner,
            guard: Mutex::new(OutputGuard::new(max_think_tokens)),
            cancel,
            started,
            first_token_ms: AtomicU32::new(u32::MAX),
            loop_triggered: AtomicBool::new(false),
        }
    }

    fn loop_triggered(&self) -> bool {
        self.loop_triggered.load(Ordering::Acquire)
    }

    fn ttft_ms(&self) -> Option<u32> {
        let value = self.first_token_ms.load(Ordering::Acquire);
        (value != u32::MAX).then_some(value)
    }
}

impl TokenSink for StreamingGuardSink {
    fn on_text(&self, delta: &str) {
        if delta.is_empty() || !self.should_continue() {
            return;
        }
        let elapsed = u32::try_from(self.started.elapsed().as_millis()).unwrap_or(u32::MAX - 1);
        let _ = self.first_token_ms.compare_exchange(
            u32::MAX,
            elapsed,
            Ordering::AcqRel,
            Ordering::Acquire,
        );
        let triggered = {
            let mut guard = self
                .guard
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            guard.push(delta).is_some()
        };
        if triggered {
            self.loop_triggered.store(true, Ordering::Release);
            return;
        }
        self.inner.on_text(delta);
    }

    fn should_continue(&self) -> bool {
        !self.loop_triggered.load(Ordering::Acquire)
            && !self.cancel.is_cancelled()
            && self.inner.should_continue()
    }
}

impl InferencePort for InferenceGateway {
    fn infer<'a>(
        &'a self,
        ctx: &'a ExecContext,
        request: InferenceRequest,
        sink: Option<Arc<dyn TokenSink>>,
    ) -> BoxFuture<'a, HarnessResult<GenerationResponse>> {
        self.infer_inner(ctx, request, sink, None)
    }
    fn infer_branch<'a>(
        &'a self,
        ctx: &'a ExecContext,
        request: InferenceRequest,
        shared: &'a mut lattice_harness_api::model_kv::SharedPrompt,
    ) -> BoxFuture<'a, HarnessResult<GenerationResponse>> {
        self.infer_inner(ctx, request, None, Some(shared))
    }
}
impl InferenceGateway {
    fn infer_inner<'a>(
        &'a self,
        ctx: &'a ExecContext,
        request: InferenceRequest,
        sink: Option<Arc<dyn TokenSink>>,
        shared: Option<&'a mut lattice_harness_api::model_kv::SharedPrompt>,
    ) -> BoxFuture<'a, HarnessResult<GenerationResponse>> {
        Box::pin(async move {
            ctx.check()?;
            let call_seq = self.calls.fetch_add(1, Ordering::AcqRel) + 1;
            let call_id = format!("{}-call-{call_seq}", ctx.ids().run_id.as_str());
            let (model_id, raw) = self.resolve_backend(&request)?;
            let governed = governor::GovernedBackend {
                ctx,
                inner: raw.as_ref(),
                governor: &self.governor,
            };
            let backend = &governed;
            let metadata = self.effective_metadata(&model_id);
            let profile = backend.profile();
            let compiled = PromptCompiler::compile_with_report(request.segments)?;
            let mut resolved = SamplingResolver::resolve(
                request.task,
                &request.sampling,
                None,
                metadata.recommended_sampling.as_ref(),
                engine_caps(profile.backend),
            );
            resolved.params.max_tokens = request.max_tokens;
            if !request.stop.is_empty() {
                resolved.params.stop = request.stop;
            } else if sink.is_none() && !metadata.derived_stop_strings.is_empty() {
                resolved.params.stop = metadata.derived_stop_strings.clone();
            }
            let mut decisions: Vec<DecisionCode> = resolved.decisions;
            if let (Some(remaining), Some(decode_tps)) = (
                ctx.remaining_wall(),
                metadata
                    .estimated_decode_tps
                    .filter(|tps| tps.is_finite() && *tps > 0.0),
            ) {
                let budget_tokens = (remaining.as_secs_f32() * decode_tps).floor().max(1.0) as u32;
                if budget_tokens < resolved.params.max_tokens {
                    resolved.params.max_tokens = budget_tokens;
                    decisions.push(DecisionCode::BudgetTrimmed);
                }
            }
            let mut repairs: Vec<RepairKind> = Vec::new();
            let max_think = match request.reasoning {
                ReasoningControl::Budget { max_think_tokens } => Some(max_think_tokens),
                ReasoningControl::Off | ReasoningControl::Auto => None,
            };

            let started = Instant::now();
            let effective_constraint = match metadata.constraint_strategy {
                Some(ConstraintStrategy::PromptAndRepair) => Constraint::None,
                _ => request.constraint,
            };
            let mut gen_req = GenerationRequest {
                model: model_id.clone(),
                messages: compiled.messages,
                tools: request.tools,
                constraint: effective_constraint,
                sampling: resolved.params,
                prefill: request.prefill,
                cache_key: request.cache_key,
                stable_prefix_messages: compiled.stable_prefix_messages,
                run_id: Some(ctx.ids().run_id.clone()),
                timeout_ms: request.timeout_ms,
            };

            let mut think_tokens: u32 = 0;
            let (response, stream_ttft_ms) = if let Some(inner_sink) = sink {
                let guarded = Arc::new(StreamingGuardSink::new(
                    inner_sink,
                    max_think,
                    ctx.cancel_handle(),
                    started,
                ));
                let sink_arc: Arc<dyn TokenSink> = guarded.clone();
                let mut resp = backend.generate(gen_req, Some(sink_arc)).await?;
                if guarded.loop_triggered() {
                    decisions.push(DecisionCode::LoopGuardTriggered);
                    resp.stop_reason = StopReason::StopSequence;
                } else if ctx.is_cancelled() {
                    resp.stop_reason = StopReason::Cancelled;
                }
                (resp, guarded.ttft_ms())
            } else if let (Some(budget), Some(delimiters)) =
                (max_think, metadata.thinking_delimiters.as_ref())
            {
                let forced =
                    ReasoningPlanner::execute_budget_forced(backend, gen_req, delimiters, budget)
                        .await?;
                decisions.extend(forced.decisions);
                think_tokens = u32::try_from(forced.think_trace.len() / 4).unwrap_or(u32::MAX);
                let resp = GenerationResponse {
                    model: model_id,
                    text: forced.answer,
                    tool_calls: Vec::new(),
                    stop_reason: StopReason::EndTurn,
                    usage: lattice_harness_api::model::TokenUsage::default(),
                    latency_ms: u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX),
                };
                (resp, None)
            } else {
                let mut attempt = lattice_harness_api::model_kv::KvAttempt::new(shared);
                let mut resp = backend.generate_kv(gen_req.clone(), &mut attempt).await?;
                let mut guard = OutputGuard::new(max_think);
                if guard.push(&resp.text).is_some() {
                    let (retry_params, repair, decision) =
                        OutputGuard::retry_sampling(&gen_req.sampling);
                    repairs.push(repair);
                    decisions.push(decision);
                    gen_req.sampling = retry_params;
                    ctx.check()?;
                    resp = backend.generate_kv(gen_req, &mut attempt).await?;
                }
                (resp, None)
            };

            let elapsed_ms = u32::try_from(started.elapsed().as_millis()).unwrap_or(u32::MAX);
            let event = InferenceEvent {
                call_id,
                task: request.task,
                model_digest: metadata.model_digest,
                engine: engine_label(profile.backend).to_string(),
                engine_build: metadata.engine_build,
                template_hash: compiled.static_session_hash,
                plan_hash: metadata.plan_hash,
                prompt_tokens: u32::try_from(response.usage.input).unwrap_or(u32::MAX),
                cached_tokens: u32::try_from(response.usage.cache_read).unwrap_or(u32::MAX),
                cached_tokens_estimated: false,
                prefill_ms: 0,
                ttft_ms: stream_ttft_ms.unwrap_or(elapsed_ms),
                decode_tokens: u32::try_from(response.usage.output).unwrap_or(u32::MAX),
                decode_ms: elapsed_ms,
                think_tokens,
                repairs,
                stop: response.stop_reason,
                decisions,
            };
            ctx.record_inference(event);
            Ok(response)
        })
    }
}

#[cfg(test)]
#[path = "model_gateway_tests.rs"]
mod tests;

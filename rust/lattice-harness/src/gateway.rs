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

use crate::arbiter::{ArbiterObjective, EngineArbiter, EngineCandidate};
use crate::compute_controller::{
    CandidateVerifier, ComputeController, ComputeVerdict, VerificationOutcome,
};
use crate::constraint_planner::ConstraintStrategy;
use crate::output_guard::OutputGuard;
use crate::prompt::PromptCompiler;
use crate::reasoning::{ReasoningPlanner, ThinkingDelimiters};
use crate::sampling::{EngineSamplingCaps, SamplingResolver};

#[derive(Clone, Default)]
pub struct GatewayMetadata {
    pub model_digest: String,
    pub engine_build: String,
    pub plan_hash: String,
    pub recommended_sampling: Option<SamplingParams>,
    pub estimated_decode_tps: Option<f32>,
    pub thinking_delimiters: Option<ThinkingDelimiters>,
    pub constraint_strategy: Option<ConstraintStrategy>,
}

pub type MetadataProvider = Arc<dyn Fn(&ModelId) -> Option<GatewayMetadata> + Send + Sync>;

pub struct InferenceGateway {
    router: Arc<dyn ModelRouter>,
    metadata: GatewayMetadata,
    metadata_provider: Option<MetadataProvider>,
    calls: AtomicU64,
}

impl InferenceGateway {
    pub fn new(router: Arc<dyn ModelRouter>) -> Self {
        Self {
            router,
            metadata: GatewayMetadata::default(),
            metadata_provider: None,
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

    pub fn select_engine_candidate(
        candidates: &[EngineCandidate],
        objective: ArbiterObjective,
    ) -> Option<EngineCandidate> {
        EngineArbiter::select(candidates, objective).cloned()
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
        let (model_id, backend) = self.resolve_backend(&request)?;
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
            Some(v) => {
                controller
                    .best_of_n(backend.as_ref(), base_req, 3, v)
                    .await?
            }
            None => {
                controller
                    .self_consistency(backend.as_ref(), base_req, 3)
                    .await?
            }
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
        Box::pin(async move {
            ctx.check()?;
            let call_seq = self.calls.fetch_add(1, Ordering::AcqRel) + 1;
            let call_id = format!("{}-call-{call_seq}", ctx.ids().run_id.as_str());
            let (model_id, backend) = self.resolve_backend(&request)?;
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
                let forced = ReasoningPlanner::execute_budget_forced(
                    backend.as_ref(),
                    gen_req,
                    delimiters,
                    budget,
                )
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
                let mut resp = backend.generate(gen_req.clone(), None).await?;
                let mut guard = OutputGuard::new(max_think);
                if guard.push(&resp.text).is_some() {
                    let (retry_params, repair, decision) =
                        OutputGuard::retry_sampling(&gen_req.sampling);
                    repairs.push(repair);
                    decisions.push(decision);
                    gen_req.sampling = retry_params;
                    ctx.check()?;
                    resp = backend.generate(gen_req, None).await?;
                }
                (resp, None)
            };

            let elapsed_ms = u32::try_from(started.elapsed().as_millis()).unwrap_or(u32::MAX);
            let total_used = response.usage.total();
            if total_used > 0 {
                let _ = ctx.budget().consume_tokens(total_used);
            }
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
mod tests {
    use super::*;
    use crate::mock::{mock_profile, ScriptedBackend};
    use crate::router::{CascadeRouter, RouterConfig};
    use lattice_harness_api::context::{ContextCategory, PromptSegment, Stability};
    use lattice_harness_api::exec::{
        BudgetCell, ExecContextInit, ExecIds, InMemoryTraceSink, Ports, Principal, Priority,
        WorkspaceScope,
    };
    use lattice_harness_api::ids::RunId;
    use lattice_harness_api::model::{ChatMessage, ModelTier, Role};

    fn make_gateway(
        replies: Vec<String>,
    ) -> (Arc<InferenceGateway>, Arc<InMemoryTraceSink>, ExecContext) {
        let profile = mock_profile("local-test", ModelTier::Slm);
        let scripted = ScriptedBackend::new(profile);
        for reply in replies {
            scripted.push_text(&reply);
        }
        let backend: Arc<dyn ModelBackend> = Arc::new(scripted);
        let router: Arc<dyn ModelRouter> =
            Arc::new(CascadeRouter::new(RouterConfig::default()).with_backend(backend));
        let gateway = Arc::new(InferenceGateway::new(router));
        let trace = Arc::new(InMemoryTraceSink::new());
        let ports = Arc::new(Ports {
            inference: Some(gateway.clone()),
            ..Ports::default()
        });
        let ctx = ExecContext::new(ExecContextInit {
            ids: ExecIds {
                run_id: RunId::new("run-gw"),
                session_id: "sess-1".into(),
                label: "test".into(),
            },
            principal: Principal::local_owner(),
            workspace: WorkspaceScope {
                workspace_id: "ws-1".into(),
                root: None,
            },
            priority: Priority::Interactive,
            deadline: None,
            budget: Arc::new(BudgetCell::new(10_000, 10, 60_000)),
            trace: trace.clone(),
            ports,
        });
        (gateway, trace, ctx)
    }

    #[tokio::test]
    async fn gateway_compiles_prompt_records_event_and_retries_repetition_loops() {
        let looped = "Repeating line for test output.\n".repeat(5);
        let (gateway, trace, ctx) =
            make_gateway(vec![looped, "Clean recovered answer.".to_string()]);
        let request = InferenceRequest::new(
            TaskClass::Chat,
            vec![
                PromptSegment {
                    category: ContextCategory::SystemPolicy,
                    stability: Stability::Static,
                    message: ChatMessage::text(Role::System, "You are Lattice AI."),
                },
                PromptSegment {
                    category: ContextCategory::UserTurn,
                    stability: Stability::Turn,
                    message: ChatMessage::text(Role::User, "Hello"),
                },
            ],
        );
        let out = ctx
            .inference()
            .expect("port")
            .infer(&ctx, request, None)
            .await
            .expect("infer");
        assert_eq!(out.text, "Clean recovered answer.");
        assert_eq!(gateway.call_count(), 1);
        let events = trace.snapshot();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].repairs, vec![RepairKind::LoopGuardRetry]);
        assert!(events[0]
            .decisions
            .contains(&DecisionCode::LoopGuardTriggered));
        assert_eq!(events[0].prompt_tokens, 100);
        assert_eq!(
            events[0].template_hash,
            "add72d404fa34a01a83f8927c4d470266ffa7a6ef0e4cb34e80f6eb40b337a60"
        );
    }

    #[tokio::test]
    async fn gateway_refuses_cancelled_context_before_calling_backend() {
        let (gateway, _, ctx) = make_gateway(vec!["should not run".to_string()]);
        ctx.cancel();
        let req = InferenceRequest::new(
            TaskClass::Chat,
            vec![PromptSegment {
                category: ContextCategory::UserTurn,
                stability: Stability::Turn,
                message: ChatMessage::text(Role::User, "Hi"),
            }],
        );
        let err = gateway.infer(&ctx, req, None).await.expect_err("cancelled");
        assert!(matches!(err, HarnessError::Cancelled { .. }));
        assert_eq!(gateway.call_count(), 0);
    }

    #[tokio::test]
    async fn gateway_trims_max_tokens_when_deadline_is_tight() {
        let profile = mock_profile("local-test", ModelTier::Slm);
        let scripted = ScriptedBackend::new(profile);
        scripted.push_text("ok");
        let backend: Arc<dyn ModelBackend> = Arc::new(scripted);
        let router: Arc<dyn ModelRouter> =
            Arc::new(CascadeRouter::new(RouterConfig::default()).with_backend(backend));
        let gateway = Arc::new(
            InferenceGateway::new(router).with_metadata(GatewayMetadata {
                estimated_decode_tps: Some(10.0),
                ..GatewayMetadata::default()
            }),
        );
        let trace = Arc::new(InMemoryTraceSink::new());
        let ports = Arc::new(Ports {
            inference: Some(gateway.clone()),
            ..Ports::default()
        });
        let ctx = ExecContext::new(ExecContextInit {
            ids: ExecIds {
                run_id: RunId::new("run-trim"),
                session_id: "sess-trim".into(),
                label: "trim".into(),
            },
            principal: Principal::local_owner(),
            workspace: WorkspaceScope {
                workspace_id: "ws-1".into(),
                root: None,
            },
            priority: Priority::Interactive,
            deadline: Some(Instant::now() + std::time::Duration::from_secs(2)),
            budget: Arc::new(BudgetCell::new(10_000, 10, 2_000)),
            trace: trace.clone(),
            ports,
        });
        let mut req = InferenceRequest::new(
            TaskClass::Chat,
            vec![PromptSegment {
                category: ContextCategory::UserTurn,
                stability: Stability::Turn,
                message: ChatMessage::text(Role::User, "Short"),
            }],
        );
        req.max_tokens = 2048;
        let _ = gateway.infer(&ctx, req, None).await.expect("infer");
        let events = trace.snapshot();
        assert!(events[0].decisions.contains(&DecisionCode::BudgetTrimmed));
    }

    struct ChunkCollector {
        chunks: Mutex<Vec<String>>,
        limit: Option<usize>,
    }

    impl ChunkCollector {
        fn new(limit: Option<usize>) -> Self {
            Self {
                chunks: Mutex::new(Vec::new()),
                limit,
            }
        }

        fn joined(&self) -> String {
            self.chunks.lock().unwrap().concat()
        }
    }

    impl TokenSink for ChunkCollector {
        fn on_text(&self, delta: &str) {
            self.chunks.lock().unwrap().push(delta.to_string());
        }

        fn should_continue(&self) -> bool {
            self.limit
                .is_none_or(|max| self.chunks.lock().unwrap().len() < max)
        }
    }

    struct ChunkedStreamBackend {
        profile: lattice_harness_api::model::ModelCapabilityProfile,
        chunks: Vec<String>,
        calls: AtomicU64,
    }

    impl ModelBackend for ChunkedStreamBackend {
        fn profile(&self) -> lattice_harness_api::model::ModelCapabilityProfile {
            self.profile.clone()
        }

        fn generate<'a>(
            &'a self,
            request: GenerationRequest,
            sink: Option<Arc<dyn TokenSink>>,
        ) -> BoxFuture<'a, HarnessResult<GenerationResponse>> {
            Box::pin(async move {
                self.calls.fetch_add(1, Ordering::AcqRel);
                let mut text = String::new();
                for chunk in &self.chunks {
                    if let Some(sink) = &sink {
                        if !sink.emit(chunk) {
                            break;
                        }
                    }
                    text.push_str(chunk);
                }
                Ok(GenerationResponse {
                    model: request.model,
                    text,
                    tool_calls: Vec::new(),
                    stop_reason: StopReason::EndTurn,
                    usage: lattice_harness_api::model::TokenUsage::default(),
                    latency_ms: 1,
                })
            })
        }

        fn prewarm<'a>(
            &'a self,
            _prefix: Vec<ChatMessage>,
            _cache_key: String,
        ) -> BoxFuture<'a, HarnessResult<lattice_harness_api::model::PrewarmReport>> {
            Box::pin(async { Ok(lattice_harness_api::model::PrewarmReport::default()) })
        }

        fn health<'a>(
            &'a self,
        ) -> BoxFuture<'a, HarnessResult<lattice_harness_api::model::BackendHealth>> {
            Box::pin(async { Ok(lattice_harness_api::model::BackendHealth::default()) })
        }

        fn unload<'a>(&'a self) -> BoxFuture<'a, HarnessResult<()>> {
            Box::pin(async { Ok(()) })
        }
    }

    #[tokio::test]
    async fn streaming_gateway_stops_loop_mid_stream_without_retrying() {
        let line = "Repeating output line for guard.\n".to_string();
        let backend = Arc::new(ChunkedStreamBackend {
            profile: mock_profile("stream-test", ModelTier::Slm),
            chunks: vec![line.clone(), line.clone(), line.clone(), line.clone(), line],
            calls: AtomicU64::new(0),
        });
        let router: Arc<dyn ModelRouter> =
            Arc::new(CascadeRouter::new(RouterConfig::default()).with_backend(backend.clone()));
        let gateway = Arc::new(InferenceGateway::new(router));
        let trace = Arc::new(InMemoryTraceSink::new());
        let ctx = ExecContext::new(ExecContextInit {
            ids: ExecIds {
                run_id: RunId::new("run-stream-loop"),
                session_id: "sess-stream".into(),
                label: "stream".into(),
            },
            principal: Principal::local_owner(),
            workspace: WorkspaceScope {
                workspace_id: "ws-1".into(),
                root: None,
            },
            priority: Priority::Interactive,
            deadline: None,
            budget: Arc::new(BudgetCell::unlimited()),
            trace: trace.clone(),
            ports: Arc::new(Ports {
                inference: Some(gateway.clone()),
                ..Ports::default()
            }),
        });
        let collector = Arc::new(ChunkCollector::new(None));
        let req = InferenceRequest::new(
            TaskClass::Chat,
            vec![PromptSegment {
                category: ContextCategory::UserTurn,
                stability: Stability::Turn,
                message: ChatMessage::text(Role::User, "Stream"),
            }],
        );
        let resp = gateway
            .infer(&ctx, req, Some(collector.clone()))
            .await
            .expect("stream");
        assert_eq!(backend.calls.load(Ordering::Acquire), 1);
        assert_eq!(resp.stop_reason, StopReason::StopSequence);
        assert_eq!(collector.chunks.lock().unwrap().len(), 3);
        let events = trace.snapshot();
        assert!(events[0]
            .decisions
            .contains(&DecisionCode::LoopGuardTriggered));
        assert!(events[0].repairs.is_empty());
    }

    #[tokio::test]
    async fn streaming_gateway_respects_consumer_stop() {
        let backend = Arc::new(ChunkedStreamBackend {
            profile: mock_profile("stream-abort", ModelTier::Slm),
            chunks: vec![
                "one ".into(),
                "two ".into(),
                "three ".into(),
                "four ".into(),
            ],
            calls: AtomicU64::new(0),
        });
        let router: Arc<dyn ModelRouter> =
            Arc::new(CascadeRouter::new(RouterConfig::default()).with_backend(backend.clone()));
        let gateway = Arc::new(InferenceGateway::new(router));
        let trace = Arc::new(InMemoryTraceSink::new());
        let ctx = ExecContext::new(ExecContextInit {
            ids: ExecIds {
                run_id: RunId::new("run-stream-abort"),
                session_id: "sess-abort".into(),
                label: "abort".into(),
            },
            principal: Principal::local_owner(),
            workspace: WorkspaceScope {
                workspace_id: "ws-1".into(),
                root: None,
            },
            priority: Priority::Interactive,
            deadline: None,
            budget: Arc::new(BudgetCell::unlimited()),
            trace,
            ports: Arc::new(Ports {
                inference: Some(gateway.clone()),
                ..Ports::default()
            }),
        });
        let collector = Arc::new(ChunkCollector::new(Some(2)));
        let req = InferenceRequest::new(
            TaskClass::Chat,
            vec![PromptSegment {
                category: ContextCategory::UserTurn,
                stability: Stability::Turn,
                message: ChatMessage::text(Role::User, "Abort early"),
            }],
        );
        let _ = gateway
            .infer(&ctx, req, Some(collector.clone()))
            .await
            .expect("stream");
        assert_eq!(collector.joined(), "one two ");
    }

    #[tokio::test]
    async fn gateway_enforces_thinking_budget_and_records_think_tokens() {
        let profile = mock_profile("think-gw", ModelTier::Mid);
        let scripted = ScriptedBackend::new(profile);
        scripted.push_text("<think>deep reasoning exceeding budget without close");
        scripted.push_text("final verified answer");
        let backend: Arc<dyn ModelBackend> = Arc::new(scripted);
        let router: Arc<dyn ModelRouter> =
            Arc::new(CascadeRouter::new(RouterConfig::default()).with_backend(backend));
        let gateway = Arc::new(
            InferenceGateway::new(router).with_metadata(GatewayMetadata {
                thinking_delimiters: Some(ThinkingDelimiters::default()),
                constraint_strategy: Some(ConstraintStrategy::PromptAndRepair),
                ..GatewayMetadata::default()
            }),
        );
        let trace = Arc::new(InMemoryTraceSink::new());
        let ctx = ExecContext::new(ExecContextInit {
            ids: ExecIds {
                run_id: RunId::new("run-think"),
                session_id: "sess-think".into(),
                label: "think".into(),
            },
            principal: Principal::local_owner(),
            workspace: WorkspaceScope {
                workspace_id: "ws-1".into(),
                root: None,
            },
            priority: Priority::Interactive,
            deadline: None,
            budget: Arc::new(BudgetCell::unlimited()),
            trace: trace.clone(),
            ports: Arc::new(Ports {
                inference: Some(gateway.clone()),
                ..Ports::default()
            }),
        });
        let mut req = InferenceRequest::new(
            TaskClass::AgentPlan,
            vec![PromptSegment {
                category: ContextCategory::UserTurn,
                stability: Stability::Turn,
                message: ChatMessage::text(Role::User, "Plan migration"),
            }],
        );
        req.reasoning = ReasoningControl::Budget {
            max_think_tokens: 32,
        };
        let resp = gateway.infer(&ctx, req, None).await.expect("infer");
        assert_eq!(resp.text, "final verified answer");
        let events = trace.snapshot();
        assert!(events[0]
            .decisions
            .contains(&DecisionCode::ThinkBudgetForced));
        assert!(events[0].think_tokens > 0);
    }

    struct ExactVerifier;

    impl CandidateVerifier for ExactVerifier {
        fn verify(&self, candidate: &str) -> VerificationOutcome {
            if candidate.trim() == "42" {
                VerificationOutcome::Pass { score: 1.0 }
            } else {
                VerificationOutcome::Fail {
                    reason: "wrong answer".into(),
                }
            }
        }
    }

    #[tokio::test]
    async fn gateway_infer_with_compute_scales_and_fails_closed() {
        let (gateway, trace, ctx) =
            make_gateway(vec!["wrong".into(), "42".into(), "wrong2".into()]);
        let controller =
            ComputeController::new(crate::compute_controller::ComputePolicy::default());
        let req = InferenceRequest::new(
            TaskClass::GroundedAnswer,
            vec![PromptSegment {
                category: ContextCategory::UserTurn,
                stability: Stability::Turn,
                message: ChatMessage::text(Role::User, "6*7?"),
            }],
        );
        let verdict = gateway
            .infer_with_compute(&ctx, req, 0.9, 0.4, &controller, Some(&ExactVerifier))
            .await
            .expect("compute");
        assert!(matches!(
            verdict,
            ComputeVerdict::Verified {
                ref text,
                attempts: 3,
                passed_attempts: 1,
                ..
            } if text == "42"
        ));
        assert_eq!(trace.snapshot().len(), 1);
    }

    #[tokio::test]
    async fn gateway_uses_dynamic_metadata_provider_for_sampling_and_thinking() {
        let profile = mock_profile("dyn-model", ModelTier::Mid);
        let scripted = ScriptedBackend::new(profile);
        scripted.push_text("<think>brief thought");
        scripted.push_text("dynamic answer");
        let backend: Arc<dyn ModelBackend> = Arc::new(scripted);
        let router: Arc<dyn ModelRouter> =
            Arc::new(CascadeRouter::new(RouterConfig::default()).with_backend(backend));
        let provider: MetadataProvider = Arc::new(|id| {
            (id.as_str() == "dyn-model").then(|| GatewayMetadata {
                model_digest: "sha256:dyn".into(),
                thinking_delimiters: ReasoningPlanner::detect_from_template(
                    "{% if enable_thinking %}<think>{% endif %}",
                ),
                ..GatewayMetadata::default()
            })
        });
        let gateway = Arc::new(InferenceGateway::new(router).with_metadata_provider(provider));
        let trace = Arc::new(InMemoryTraceSink::new());
        let ctx = ExecContext::new(ExecContextInit {
            ids: ExecIds {
                run_id: RunId::new("run-dyn"),
                session_id: "sess-dyn".into(),
                label: "dyn".into(),
            },
            principal: Principal::local_owner(),
            workspace: WorkspaceScope {
                workspace_id: "ws-1".into(),
                root: None,
            },
            priority: Priority::Interactive,
            deadline: None,
            budget: Arc::new(BudgetCell::unlimited()),
            trace: trace.clone(),
            ports: Arc::new(Ports {
                inference: Some(gateway.clone()),
                ..Ports::default()
            }),
        });
        let mut req = InferenceRequest::new(
            TaskClass::AgentPlan,
            vec![PromptSegment {
                category: ContextCategory::UserTurn,
                stability: Stability::Turn,
                message: ChatMessage::text(Role::User, "Solve"),
            }],
        );
        req.reasoning = ReasoningControl::Budget {
            max_think_tokens: 16,
        };
        let resp = gateway.infer(&ctx, req, None).await.expect("infer");
        assert_eq!(resp.text, "dynamic answer");
        let events = trace.snapshot();
        assert_eq!(events[0].model_digest, "sha256:dyn");
        assert!(events[0]
            .decisions
            .contains(&DecisionCode::ThinkBudgetForced));
    }
}

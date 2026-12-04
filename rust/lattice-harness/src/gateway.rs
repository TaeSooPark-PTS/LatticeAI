use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Instant;

use lattice_harness_api::exec::{ExecContext, InferenceEvent, InferencePort, InferenceRequest};
use lattice_harness_api::ids::ModelId;
use lattice_harness_api::model::{
    BackendKind, DecisionCode, Difficulty, GenerationRequest, GenerationResponse, ModelBackend,
    ModelRouter, ReasoningControl, RepairKind, RoutingRequest, SamplingParams, TaskClass, TaskKind,
    TokenSink,
};
use lattice_harness_api::{BoxFuture, HarnessError, HarnessResult};

use crate::output_guard::OutputGuard;
use crate::prompt::PromptCompiler;
use crate::sampling::{EngineSamplingCaps, SamplingResolver};

#[derive(Clone, Default)]
pub struct GatewayMetadata {
    pub model_digest: String,
    pub engine_build: String,
    pub plan_hash: String,
    pub recommended_sampling: Option<SamplingParams>,
    pub estimated_decode_tps: Option<f32>,
}

pub struct InferenceGateway {
    router: Arc<dyn ModelRouter>,
    metadata: GatewayMetadata,
    calls: AtomicU64,
}

impl InferenceGateway {
    pub fn new(router: Arc<dyn ModelRouter>) -> Self {
        Self {
            router,
            metadata: GatewayMetadata::default(),
            calls: AtomicU64::new(0),
        }
    }

    pub fn with_metadata(mut self, metadata: GatewayMetadata) -> Self {
        self.metadata = metadata;
        self
    }

    pub fn call_count(&self) -> u64 {
        self.calls.load(Ordering::Acquire)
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
            let profile = backend.profile();
            let compiled = PromptCompiler::compile_with_report(request.segments)?;
            let mut resolved = SamplingResolver::resolve(
                request.task,
                &request.sampling,
                None,
                self.metadata.recommended_sampling.as_ref(),
                engine_caps(profile.backend),
            );
            resolved.params.max_tokens = request.max_tokens;
            if !request.stop.is_empty() {
                resolved.params.stop = request.stop.clone();
            }
            let mut decisions: Vec<DecisionCode> = resolved.decisions;
            if let (Some(remaining), Some(decode_tps)) = (
                ctx.remaining_wall(),
                self.metadata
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
            let mut gen_req = GenerationRequest {
                model: model_id.clone(),
                messages: compiled.messages.clone(),
                tools: request.tools.to_vec(),
                constraint: request.constraint.clone(),
                sampling: resolved.params.clone(),
                prefill: request.prefill.clone(),
                cache_key: request.cache_key.clone(),
                stable_prefix_messages: compiled.stable_prefix_messages,
                run_id: Some(ctx.ids().run_id.clone()),
                timeout_ms: request.timeout_ms,
            };

            let mut response = backend.generate(gen_req.clone(), sink.clone()).await?;
            let mut guard = OutputGuard::new(max_think);
            if guard.push(&response.text).is_some() {
                let (retry_params, repair, decision) =
                    OutputGuard::retry_sampling(&gen_req.sampling);
                repairs.push(repair);
                decisions.push(decision);
                gen_req.sampling = retry_params;
                ctx.check()?;
                response = backend.generate(gen_req, sink).await?;
            }

            let elapsed_ms = u32::try_from(started.elapsed().as_millis()).unwrap_or(u32::MAX);
            let total_used = response.usage.total();
            if total_used > 0 {
                let _ = ctx.budget().consume_tokens(total_used);
            }
            let event = InferenceEvent {
                call_id,
                task: request.task,
                model_digest: self.metadata.model_digest.clone(),
                engine: engine_label(profile.backend).to_string(),
                engine_build: self.metadata.engine_build.clone(),
                template_hash: compiled.static_session_hash,
                plan_hash: self.metadata.plan_hash.clone(),
                prompt_tokens: u32::try_from(response.usage.input).unwrap_or(u32::MAX),
                cached_tokens: u32::try_from(response.usage.cache_read).unwrap_or(u32::MAX),
                cached_tokens_estimated: false,
                prefill_ms: 0,
                ttft_ms: elapsed_ms,
                decode_tokens: u32::try_from(response.usage.output).unwrap_or(u32::MAX),
                decode_ms: elapsed_ms,
                think_tokens: 0,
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
}

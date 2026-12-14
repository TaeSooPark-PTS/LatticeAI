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
    gateway_with_resources(replies, None)
}

fn gateway_with_resources(
    replies: Vec<String>,
    resources: Option<Arc<dyn lattice_harness_api::exec::ResourcePort>>,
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
        resources,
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
    let (gateway, trace, ctx) = make_gateway(vec![looped, "Clean recovered answer.".to_string()]);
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
            if self.chunks.is_empty() {
                std::future::pending::<()>().await;
            }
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
    let (gateway, trace, ctx) = make_gateway(vec!["wrong".into(), "42".into(), "wrong2".into()]);
    let controller = ComputeController::new(crate::compute_controller::ComputePolicy::default());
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

struct StopCapturingBackend {
    profile: lattice_harness_api::model::ModelCapabilityProfile,
    seen_stops: Mutex<Vec<Vec<String>>>,
}

impl ModelBackend for StopCapturingBackend {
    fn profile(&self) -> lattice_harness_api::model::ModelCapabilityProfile {
        self.profile.clone()
    }

    fn generate<'a>(
        &'a self,
        request: GenerationRequest,
        _sink: Option<Arc<dyn TokenSink>>,
    ) -> BoxFuture<'a, HarnessResult<GenerationResponse>> {
        Box::pin(async move {
            self.seen_stops.lock().unwrap().push(request.sampling.stop);
            Ok(GenerationResponse {
                model: request.model,
                text: "ok".into(),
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
async fn gateway_applies_template_derived_stop_strings_when_caller_omits_them() {
    let capturing = Arc::new(StopCapturingBackend {
        profile: mock_profile("stop-model", ModelTier::Slm),
        seen_stops: Mutex::new(Vec::new()),
    });
    let backend: Arc<dyn ModelBackend> = capturing.clone();
    let router: Arc<dyn ModelRouter> =
        Arc::new(CascadeRouter::new(RouterConfig::default()).with_backend(backend));
    let gateway = Arc::new(
        InferenceGateway::new(router).with_metadata(GatewayMetadata {
            derived_stop_strings: crate::template::derive_stop_strings(
                "{% for m in messages %}<|im_end|>{% endfor %}",
            ),
            ..GatewayMetadata::default()
        }),
    );
    let trace = Arc::new(InMemoryTraceSink::new());
    let ctx = ExecContext::new(ExecContextInit {
        ids: ExecIds {
            run_id: RunId::new("run-stop"),
            session_id: "sess-stop".into(),
            label: "stop".into(),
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
    let req = InferenceRequest::new(
        TaskClass::Chat,
        vec![PromptSegment {
            category: ContextCategory::UserTurn,
            stability: Stability::Turn,
            message: ChatMessage::text(Role::User, "Hello"),
        }],
    );
    let _ = gateway.infer(&ctx, req, None).await.expect("infer");
    let recorded = capturing.seen_stops.lock().unwrap();
    assert_eq!(recorded.len(), 1);
    assert_eq!(recorded[0], vec!["<|im_end|>".to_string()]);
}

#[tokio::test]
async fn governor_denies_excess_before_dispatch_and_releases_every_permit() {
    use lattice_harness_api::exec::{AtomicResourcePort, ResourcePort};
    let memory = Arc::new(AtomicResourcePort::new(1024 * 1024));
    let (_, _, ctx) = gateway_with_resources(vec![], Some(memory.clone()));
    let mut profile = mock_profile("local", ModelTier::Slm);
    profile.cost_per_mtok_out = 2.;
    let backend = ScriptedBackend::new(profile);
    let governor = InferenceGovernor {
        kv_bytes_per_token: 1024,
        max_attempt_microunits: Some(100),
    };
    let mut req = GenerationRequest::new(ModelId::new("local"), vec![]);
    req.sampling.max_tokens = 51;
    assert!(matches!(
        governor.generate(&ctx, &backend, req.clone(), None).await,
        Err(HarnessError::BudgetExceeded { .. })
    ));
    req.sampling.max_tokens = 1025;
    assert!(matches!(
        InferenceGovernor::default()
            .generate(&ctx, &backend, req.clone(), None)
            .await,
        Err(HarnessError::BudgetExceeded { .. })
    ));
    assert!(backend.requests().is_empty());
    assert_eq!(ctx.budget().tokens_left(), 10000);
    req.sampling.max_tokens = 32;
    backend.push_error(HarnessError::internal("fixture"));
    assert!(governor
        .generate(&ctx, &backend, req.clone(), None)
        .await
        .is_err());
    assert_eq!(ctx.budget().tokens_left(), 10000);
    backend.push_text("ok");
    governor
        .generate(&ctx, &backend, req, None)
        .await
        .expect("recovery");
    assert_eq!(ctx.budget().tokens_left(), 9880);
    assert_eq!(memory.reserved_bytes(), 0);
}

#[tokio::test]
async fn cancellation_during_decode_releases_memory_tokens_and_waiters() {
    use lattice_harness_api::exec::{AtomicResourcePort, ResourcePort};
    let memory = Arc::new(AtomicResourcePort::new(1024 * 1024));
    let pending = ChunkedStreamBackend {
        profile: mock_profile("pending", ModelTier::Slm),
        chunks: vec![],
        calls: AtomicU64::new(0),
    };
    let governor = InferenceGovernor::default();
    let mut request = GenerationRequest::new(ModelId::new("pending"), vec![]);
    request.sampling.max_tokens = 4;
    for _ in 0..100 {
        let (_, _, ctx) = gateway_with_resources(vec![], Some(memory.clone()));
        let future = governor.generate(&ctx, &pending, request.clone(), None);
        tokio::pin!(future);
        tokio::select! {
            biased;
            _=&mut future=>panic!("generation should be pending"),
            _=tokio::task::yield_now()=>{}
        }
        assert_eq!(memory.reserved_bytes(), 1024 * 1024);
        assert_eq!(ctx.budget().tokens_left(), 9996);
        ctx.cancel();
        assert!(matches!(future.await, Err(HarnessError::Cancelled { .. })));
        assert_eq!(ctx.budget().tokens_left(), 10000);
        assert_eq!(memory.reserved_bytes(), 0);
    }
    assert_eq!(pending.calls.load(Ordering::Acquire), 100);
}

#[tokio::test]
async fn prepared_calls_use_the_bound_run_budget_trace_and_port() {
    let (gateway, trace, ctx) = make_gateway(vec!["approved".into()]);
    let bound = ctx.with_inference(gateway.clone());
    let mut request = GenerationRequest::new(
        ModelId::new("local-test"),
        vec![ChatMessage::text(Role::User, "verify")],
    );
    request.run_id = Some(RunId::new("another-run"));
    assert!(bound
        .generate(request.clone(), TaskClass::AgentAction)
        .await
        .is_err());
    assert_eq!(gateway.call_count(), 0);
    request.run_id = Some(ctx.ids().run_id.clone());
    let result = bound
        .generate(request, TaskClass::GroundedAnswer)
        .await
        .expect("verified");
    assert_eq!(result.text, "approved");
    assert!(ctx.budget().tokens_left() < 10_000);
    assert_eq!(trace.snapshot()[0].call_id, "run-gw-call-1");
    ctx.cancel();
    assert!(bound.is_cancelled());
}

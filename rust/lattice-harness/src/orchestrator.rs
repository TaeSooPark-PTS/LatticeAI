use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::time::Instant;

use lattice_harness_api::context::{
    AssembledPrompt, CompactionRequest, ContextCategory, ContextSegment, Stability,
};
use lattice_harness_api::eval::{RunStatus, TrajectoryEvent};
use lattice_harness_api::ids::{ModelId, NodeId, ToolCallId};
use lattice_harness_api::memory::{Episode, EpisodeStep, MemoryQuery, MemoryTier};
use lattice_harness_api::model::{
    ChatMessage, ContentPart, GenerationRequest, ModelBackend, ModelCapabilityProfile,
    PromptCaching, Role, RoutingRequest, SlotRequest, TokenUsage, ToolCall, ToolCallingMode,
    ToolSpec,
};
use lattice_harness_api::retrieval::{RepoMapRequest, RetrievalQuery};
use lattice_harness_api::security::{ActionKind, ActionRequest, PolicyDecision};
use lattice_harness_api::tool::{
    BreakerAction, DagNode, ToolDag, ToolDescriptor, ToolReport, Verdict, VerificationReport,
    VerificationRequest,
};
use lattice_harness_api::{HarnessError, HarnessResult};
use serde_json::Value;

use crate::breaker::{signature, CircuitBreaker};
use crate::compaction::{fit_prefix, OutputCompactor};
use crate::context::{default_budget, PromptBuilder, PromptInput};
use crate::router::estimate_difficulty;
use crate::runtime::{CancelToken, TrajectoryRecorder};
use crate::scheduler::{DagScheduler, SchedulerDeps};
use crate::strategy::{next_mode, parse, prepare, protocol_text, ModelAction};

pub use crate::task::{OrchestratorConfig, OrchestratorDeps, RunOutcome, TaskRequest};

const KEEP_RECENT_MESSAGES: usize = 6;
const EVIDENCE_REPORTS: usize = 8;

struct Lane {
    backend: Arc<dyn ModelBackend>,
    profile: ModelCapabilityProfile,
    mode: ToolCallingMode,
}

struct RunState {
    transcript: Vec<ChatMessage>,
    pinned: Vec<usize>,
    breaker: CircuitBreaker,
    usage: TokenUsage,
    cost_usd: f64,
    model_calls: u32,
    steps: u32,
    tool_reports: Vec<ToolReport>,
    models_used: Vec<ModelId>,
    prewarmed: Option<String>,
    first_turn: bool,
}

struct Finish {
    status: RunStatus,
    answer: String,
    verification: Option<VerificationReport>,
    reason: Option<String>,
}

enum StepResult {
    Continue,
    Finished(Finish),
    Breaker(BreakerAction, String),
}

struct StepContext<'a> {
    request: &'a TaskRequest,
    descriptors: &'a [ToolDescriptor],
    stable: &'a [ContextSegment],
    volatile: &'a [ContextSegment],
    scheduler: &'a DagScheduler,
    recorder: &'a TrajectoryRecorder,
    cancel: &'a CancelToken,
}

pub struct Orchestrator {
    deps: OrchestratorDeps,
    config: OrchestratorConfig,
}

fn clip(text: &str, max_chars: usize) -> String {
    if text.chars().count() <= max_chars {
        text.to_string()
    } else {
        let mut clipped: String = text.chars().take(max_chars).collect();
        clipped.push_str("...");
        clipped
    }
}

impl Orchestrator {
    pub fn new(deps: OrchestratorDeps, config: OrchestratorConfig) -> Self {
        Self { deps, config }
    }

    pub fn deps(&self) -> &OrchestratorDeps {
        &self.deps
    }

    pub fn config(&self) -> &OrchestratorConfig {
        &self.config
    }

    async fn discover_tools(&self, task: &str) -> Vec<ToolDescriptor> {
        let mut by_name: BTreeMap<String, ToolDescriptor> = BTreeMap::new();
        for descriptor in self.deps.tools.pinned() {
            by_name.insert(descriptor.name.clone(), descriptor);
        }
        if self.config.tool_search_limit > 0 {
            let found = self
                .deps
                .tools
                .search(task, self.config.tool_search_limit)
                .await;
            if let Ok(matches) = found {
                for found in matches {
                    let name = found.descriptor.name.clone();
                    by_name.entry(name).or_insert(found.descriptor);
                }
            }
        }
        by_name.into_values().collect()
    }

    async fn recall(
        &self,
        request: &TaskRequest,
        stable: &mut Vec<ContextSegment>,
        volatile: &mut Vec<ContextSegment>,
    ) {
        if let Some(memory) = &self.deps.memory {
            let durable = memory
                .recall(MemoryQuery {
                    text: request.task.clone(),
                    tiers: vec![MemoryTier::Semantic, MemoryTier::Procedural],
                    top_k: self.config.memory_top_k,
                    min_confidence: 0.5,
                    verified_only: true,
                    session: request.session.clone(),
                })
                .await;
            if let Ok(records) = durable {
                for record in records {
                    let category = if record.tier == MemoryTier::Procedural {
                        ContextCategory::ProceduralMemory
                    } else {
                        ContextCategory::SemanticMemory
                    };
                    let source = format!("memory:{}", record.id);
                    stable.push(
                        ContextSegment::new(
                            category,
                            Stability::SessionStable,
                            source,
                            record.text,
                        )
                        .with_priority(120),
                    );
                }
            }
            let episodic = memory
                .recall(MemoryQuery {
                    text: request.task.clone(),
                    tiers: vec![MemoryTier::Episodic],
                    top_k: self.config.memory_top_k,
                    min_confidence: 0.0,
                    verified_only: false,
                    session: request.session.clone(),
                })
                .await;
            if let Ok(records) = episodic {
                for record in records {
                    let source = format!("episode:{}", record.id);
                    volatile.push(
                        ContextSegment::new(
                            ContextCategory::EpisodicMemory,
                            Stability::TurnVolatile,
                            source,
                            record.text,
                        )
                        .with_relevance(record.confidence)
                        .compressible(true),
                    );
                }
            }
        }
        if let (Some(graph), Some(root)) = (&self.deps.code_graph, &request.workspace_root) {
            let map = graph
                .repo_map(RepoMapRequest {
                    root: root.clone(),
                    focus_files: request.focus_files.clone(),
                    focus_symbols: Vec::new(),
                    token_budget: self.config.repo_map_tokens,
                })
                .await;
            if let Ok(map) = map {
                if !map.text.trim().is_empty() {
                    stable.push(
                        ContextSegment::new(
                            ContextCategory::RepoMap,
                            Stability::SessionStable,
                            "repo_map",
                            map.text,
                        )
                        .with_priority(110)
                        .compressible(true),
                    );
                }
            }
        }
        if let Some(retriever) = &self.deps.retriever {
            let query = RetrievalQuery::hybrid(request.task.clone(), self.config.retrieval_top_k)
                .scoped(request.workspace_id.as_deref(), request.viewer.as_deref());
            if let Ok(result) = retriever.retrieve(query).await {
                for chunk in result.chunks {
                    let source = format!("{}#{}", chunk.source, chunk.chunk_id);
                    let text = if chunk.context_header.is_empty() {
                        chunk.text
                    } else {
                        format!("{}\n{}", chunk.context_header, chunk.text)
                    };
                    volatile.push(
                        ContextSegment::new(
                            ContextCategory::Retrieval,
                            Stability::TurnVolatile,
                            source,
                            text,
                        )
                        .with_relevance(chunk.fused_score)
                        .compressible(true),
                    );
                }
            }
        }
    }

    fn select_lane(
        &self,
        routing: &RoutingRequest,
        recorder: &TrajectoryRecorder,
    ) -> HarnessResult<Lane> {
        let decision = self.deps.router.route(routing)?;
        let backend =
            self.deps.router.backend(&decision.model).ok_or_else(|| {
                HarnessError::not_found(format!("backend for {}", decision.model))
            })?;
        let profile = backend.profile();
        let mode = decision.mode;
        recorder.emit(TrajectoryEvent::Routed { decision });
        Ok(Lane {
            backend,
            profile,
            mode,
        })
    }

    fn builder_for(&self, lane: &Lane) -> PromptBuilder {
        let reserved = self
            .config
            .reserved_output
            .min(lane.profile.max_output_tokens.max(256));
        PromptBuilder::new(
            Arc::clone(&self.deps.counter),
            default_budget(lane.profile.context_window, reserved),
        )
    }

    async fn compact_history(&self, state: &mut RunState, recorder: &TrajectoryRecorder) -> bool {
        let Some(compactor) = &self.deps.compactor else {
            return false;
        };
        let length = state.transcript.len();
        if length <= KEEP_RECENT_MESSAGES + 1 {
            return false;
        }
        let mut cut = length - KEEP_RECENT_MESSAGES;
        while cut > 0 && state.transcript[cut].role == Role::Tool {
            cut -= 1;
        }
        let pinned: BTreeSet<usize> = state.pinned.iter().copied().collect();
        let victims: Vec<ChatMessage> = (0..cut)
            .filter(|index| !pinned.contains(index))
            .map(|index| state.transcript[index].clone())
            .collect();
        if victims.len() < 2 {
            return false;
        }
        let before: u32 = victims
            .iter()
            .map(|message| self.deps.counter.count(&message.joined_text()))
            .sum();
        let compacted = compactor
            .compact(CompactionRequest {
                messages: victims,
                target_tokens: (before / 4).max(128),
            })
            .await;
        let Ok(result) = compacted else {
            return false;
        };
        let mut rebuilt: Vec<ChatMessage> = Vec::new();
        let mut repinned: Vec<usize> = Vec::new();
        for (index, message) in state.transcript.iter().enumerate().take(cut) {
            if pinned.contains(&index) {
                repinned.push(rebuilt.len());
                rebuilt.push(message.clone());
            }
        }
        repinned.push(rebuilt.len());
        rebuilt.push(ChatMessage::text(
            Role::User,
            format!("Summary of earlier steps:\n{}", result.summary),
        ));
        for (index, message) in state.transcript.iter().enumerate().take(length).skip(cut) {
            if pinned.contains(&index) {
                repinned.push(rebuilt.len());
            }
            rebuilt.push(message.clone());
        }
        state.transcript = rebuilt;
        state.pinned = repinned;
        recorder.emit(TrajectoryEvent::Compaction {
            tokens_before: result.tokens_before,
            tokens_after: result.tokens_after,
        });
        true
    }

    async fn assemble(
        &self,
        context: &StepContext<'_>,
        lane: &Lane,
        specs: &[ToolSpec],
        state: &mut RunState,
    ) -> HarnessResult<AssembledPrompt> {
        let mut segments: Vec<ContextSegment> = context.stable.to_vec();
        let protocol = protocol_text(lane.mode, specs);
        if !protocol.is_empty() {
            segments.push(
                ContextSegment::new(
                    ContextCategory::ToolSchemas,
                    Stability::SessionStable,
                    "tool_protocol",
                    protocol,
                )
                .with_priority(250),
            );
        }
        if state.first_turn {
            segments.extend(context.volatile.iter().cloned());
            segments.push(ContextSegment::new(
                ContextCategory::UserTurn,
                Stability::TurnVolatile,
                "task",
                context.request.task.clone(),
            ));
        }
        let builder = self.builder_for(lane);
        let mut assembled = builder.build(PromptInput {
            segments: segments.clone(),
            history: state.transcript.clone(),
            pinned_history: state.pinned.clone(),
        })?;
        if assembled.dropped_history_messages > 0
            && self.compact_history(state, context.recorder).await
        {
            assembled = builder.build(PromptInput {
                segments,
                history: state.transcript.clone(),
                pinned_history: state.pinned.clone(),
            })?;
        }
        if state.first_turn {
            if let Some(last) = assembled.messages.last() {
                if last.role == Role::User {
                    let mut frozen = last.clone();
                    frozen.cache_breakpoint = false;
                    state.pinned.push(state.transcript.len());
                    state.transcript.push(frozen);
                }
            }
            state.first_turn = false;
        }
        context.recorder.emit(TrajectoryEvent::PromptAssembled {
            prefix_hash: assembled.prefix_hash.clone(),
            total_tokens: assembled.total_tokens,
            stable_prefix_messages: assembled.stable_prefix_messages,
            dropped_history_messages: assembled.dropped_history_messages,
        });
        Ok(assembled)
    }

    fn trip(
        &self,
        state: &mut RunState,
        recorder: &TrajectoryRecorder,
        scope: &str,
        subject: &str,
        error: &str,
    ) -> BreakerAction {
        let failure = signature(scope, subject, &Value::Null, error);
        let (failures, action) = state.breaker.record_failure(&failure);
        recorder.emit(TrajectoryEvent::Breaker {
            signature: failure.digest,
            failures,
            action,
        });
        action
    }

    async fn step(
        &self,
        context: &StepContext<'_>,
        lane: &Lane,
        state: &mut RunState,
    ) -> HarnessResult<StepResult> {
        let specs: Vec<ToolSpec> = context
            .descriptors
            .iter()
            .map(ToolDescriptor::spec)
            .collect();
        let assembled = self.assemble(context, lane, &specs, state).await?;
        let model = lane.profile.model_id.clone();

        let warm = lane.profile.is_local()
            && lane.profile.prompt_caching == PromptCaching::KvPrefix
            && assembled.stable_prefix_messages > 0
            && state.prewarmed.as_deref() != Some(assembled.prefix_hash.as_str());
        if warm {
            let prefix = assembled.messages[..assembled.stable_prefix_messages].to_vec();
            let _ = lane
                .backend
                .prewarm(prefix, assembled.prefix_hash.clone())
                .await;
            state.prewarmed = Some(assembled.prefix_hash.clone());
        }

        let egress = ActionRequest {
            actor: self.config.actor,
            run_id: Some(context.request.run_id.clone()),
            autonomy: self.config.autonomy,
            kind: ActionKind::ModelEgress {
                model: model.clone(),
                cloud: !lane.profile.is_local(),
                contains_sensitive: context.request.sensitive,
            },
            context: Value::Null,
        };
        let decision = self.deps.policy.evaluate(&egress);
        if let PolicyDecision::Deny { rule, reason }
        | PolicyDecision::RequireApproval { rule, reason } = decision
        {
            context.recorder.emit(TrajectoryEvent::PolicyDecision {
                action: format!("model_egress:{model}"),
                decision: "blocked".to_string(),
                rule,
            });
            return Ok(StepResult::Breaker(
                BreakerAction::Escalate,
                format!("model egress blocked: {reason}"),
            ));
        }

        let mut base = GenerationRequest::new(model.clone(), assembled.messages.clone());
        base.cache_key = assembled.prefix_hash.clone();
        base.stable_prefix_messages = assembled.stable_prefix_messages;
        base.run_id = Some(context.request.run_id.clone());
        base.timeout_ms = self.config.generation_timeout_ms;
        base.sampling.max_tokens = self
            .config
            .reserved_output
            .min(lane.profile.max_output_tokens.max(256));
        let generation = prepare(lane.mode, &lane.profile, base, &specs);

        let lease = match (&self.deps.slots, lane.profile.is_local()) {
            (Some(slots), true) => {
                let acquired = slots
                    .acquire(SlotRequest {
                        model: model.clone(),
                        memory_mb: lane.profile.resident_memory_mb,
                        priority: 100,
                        pinned: false,
                    })
                    .await;
                match acquired {
                    Ok(lease) => Some(lease),
                    Err(error) => {
                        return Ok(StepResult::Breaker(
                            BreakerAction::Escalate,
                            error.to_string(),
                        ));
                    }
                }
            }
            _ => None,
        };
        let outcome = lane.backend.generate(generation, None).await;
        if let (Some(slots), Some(lease)) = (&self.deps.slots, lease) {
            let _ = slots.release(lease).await;
        }
        state.model_calls += 1;
        if !state.models_used.contains(&model) {
            state.models_used.push(model.clone());
        }
        let response = match outcome {
            Ok(response) => response,
            Err(error) => {
                let detail = error.to_string();
                let action = self.trip(state, context.recorder, "model", model.as_str(), &detail);
                let action = if error.is_transient() {
                    action
                } else {
                    action.max(BreakerAction::Escalate)
                };
                return Ok(StepResult::Breaker(action, detail));
            }
        };
        state.usage.add(response.usage);
        state.cost_usd += lane.profile.cost_usd(&response.usage);

        let parsed = parse(lane.mode, &response, &specs);
        context.recorder.emit(TrajectoryEvent::ModelCall {
            model: model.clone(),
            mode: lane.mode,
            usage: response.usage,
            latency_ms: response.latency_ms,
            repairs: parsed
                .as_ref()
                .map(|turn| turn.repairs.clone())
                .unwrap_or_default(),
            parsed: parsed.is_ok(),
        });
        let turn = match parsed {
            Ok(turn) => turn,
            Err(error) => {
                let detail = error.to_string();
                let action = self.trip(
                    state,
                    context.recorder,
                    "format",
                    model.as_str(),
                    lane.mode.label(),
                );
                if !response.text.trim().is_empty() {
                    state
                        .transcript
                        .push(ChatMessage::text(Role::Assistant, response.text.clone()));
                }
                state.transcript.push(ChatMessage::text(
                    Role::User,
                    format!("Your reply could not be used ({detail}). Reply again in exactly the required format."),
                ));
                return Ok(StepResult::Breaker(action, detail));
            }
        };
        match turn.action {
            ModelAction::Final(answer) => self.conclude(context, state, answer).await,
            ModelAction::ToolCalls(calls) => self.act(context, state, turn.thoughts, calls).await,
        }
    }

    async fn conclude(
        &self,
        context: &StepContext<'_>,
        state: &mut RunState,
        answer: String,
    ) -> HarnessResult<StepResult> {
        state
            .transcript
            .push(ChatMessage::text(Role::Assistant, answer.clone()));
        let verifier = match &self.deps.verifier {
            Some(verifier) if self.config.verify => verifier,
            _ => {
                return Ok(StepResult::Finished(Finish {
                    status: RunStatus::Succeeded,
                    answer,
                    verification: None,
                    reason: None,
                }));
            }
        };
        let evidence: Vec<String> = state
            .tool_reports
            .iter()
            .rev()
            .take(EVIDENCE_REPORTS)
            .map(|report| format!("{}: {}", report.invocation.tool, report.observation()))
            .collect();
        let verified = verifier
            .verify(VerificationRequest {
                run_id: context.request.run_id.clone(),
                goal: context.request.task.clone(),
                claim: answer.clone(),
                evidence,
                artifacts: Vec::new(),
            })
            .await;
        let report = match verified {
            Ok(report) => report,
            Err(error) => {
                return Ok(StepResult::Finished(Finish {
                    status: RunStatus::NeedsReview,
                    answer,
                    verification: None,
                    reason: Some(format!("verifier unavailable: {error}")),
                }));
            }
        };
        context.recorder.emit(TrajectoryEvent::Verification {
            verdict: report.verdict,
            reasons: report.reasons.clone(),
        });
        match report.verdict {
            Verdict::Pass => Ok(StepResult::Finished(Finish {
                status: RunStatus::Succeeded,
                answer,
                verification: Some(report),
                reason: None,
            })),
            Verdict::NeedsReview => Ok(StepResult::Finished(Finish {
                status: RunStatus::NeedsReview,
                answer,
                verification: Some(report),
                reason: Some("verifier could not confirm the result".to_string()),
            })),
            Verdict::Fail => {
                let reasons = report.reasons.join("; ");
                let action = self.trip(
                    state,
                    context.recorder,
                    "verify",
                    &context.request.task,
                    &reasons,
                );
                if action == BreakerAction::Abort {
                    return Ok(StepResult::Finished(Finish {
                        status: RunStatus::Failed,
                        answer,
                        verification: Some(report),
                        reason: Some("verification failed repeatedly".to_string()),
                    }));
                }
                state.transcript.push(ChatMessage::text(
                    Role::User,
                    format!("Verification failed: {reasons}. Fix the problems and answer again."),
                ));
                Ok(StepResult::Breaker(
                    action,
                    format!("verification failed: {reasons}"),
                ))
            }
        }
    }

    async fn act(
        &self,
        context: &StepContext<'_>,
        state: &mut RunState,
        thoughts: String,
        calls: Vec<ToolCall>,
    ) -> HarnessResult<StepResult> {
        let step = state.steps;
        let calls: Vec<ToolCall> = calls
            .into_iter()
            .take(self.config.max_tool_calls_per_step.max(1))
            .enumerate()
            .map(|(index, mut call)| {
                call.id = ToolCallId::new(format!("s{step}c{index}"));
                call
            })
            .collect();
        let mut parts: Vec<ContentPart> = Vec::new();
        if !thoughts.trim().is_empty() {
            parts.push(ContentPart::Text { text: thoughts });
        }
        for call in &calls {
            parts.push(ContentPart::ToolCall { call: call.clone() });
        }
        state.transcript.push(ChatMessage {
            role: Role::Assistant,
            parts,
            cache_breakpoint: false,
            name: None,
        });
        let dag = ToolDag {
            nodes: calls
                .iter()
                .enumerate()
                .map(|(index, call)| DagNode {
                    id: NodeId::new(format!("n{index}")),
                    call_id: call.id.clone(),
                    tool: call.name.clone(),
                    arguments: call.arguments.clone(),
                    bindings: BTreeMap::new(),
                    depends_on: Vec::new(),
                    optional: true,
                })
                .collect(),
            workspace_root: context.request.workspace_root.clone(),
        };
        let report = context
            .scheduler
            .execute(&context.request.run_id, dag, context.cancel)
            .await?;
        let mut strongest = BreakerAction::Continue;
        let mut why = String::new();
        for node in report.nodes {
            let tool_report = node.report;
            let observation = tool_report.observation();
            state.transcript.push(ChatMessage::tool_result(
                tool_report.invocation.call_id.clone(),
                observation.clone(),
                !tool_report.is_ok(),
            ));
            if let Some(failure) = &tool_report.signature {
                let (failures, action) = state.breaker.record_failure(failure);
                context.recorder.emit(TrajectoryEvent::Breaker {
                    signature: failure.digest.clone(),
                    failures,
                    action,
                });
                if action > strongest {
                    strongest = action;
                    why = clip(&observation, 240);
                }
            }
            state.tool_reports.push(tool_report);
        }
        if strongest == BreakerAction::Continue {
            Ok(StepResult::Continue)
        } else {
            Ok(StepResult::Breaker(strongest, why))
        }
    }

    pub async fn run(
        &self,
        request: TaskRequest,
        cancel: CancelToken,
    ) -> HarnessResult<RunOutcome> {
        let started = Instant::now();
        let recorder = Arc::new(TrajectoryRecorder::new(
            request.run_id.clone(),
            self.deps.trajectory.clone(),
        ));
        recorder.emit(TrajectoryEvent::RunStarted {
            task: clip(&request.task, 400),
        });

        let descriptors = self.discover_tools(&request.task).await;
        let mut stable: Vec<ContextSegment> = vec![ContextSegment::new(
            ContextCategory::SystemPolicy,
            Stability::Static,
            "system",
            self.config.system_prompt.clone(),
        )
        .with_priority(255)];
        let mut volatile: Vec<ContextSegment> = Vec::new();
        self.recall(&request, &mut stable, &mut volatile).await;

        let estimated: u32 = stable
            .iter()
            .chain(volatile.iter())
            .map(|segment| self.deps.counter.count(&segment.text))
            .sum::<u32>()
            + self.deps.counter.count(&request.task);
        let mut routing = RoutingRequest {
            task_kind: request.task_kind,
            difficulty: estimate_difficulty(&request.task, descriptors.len(), estimated),
            needs_tools: !descriptors.is_empty(),
            needs_vision: false,
            estimated_input_tokens: estimated,
            prior_failures: 0,
            allow_cloud: self.config.allow_cloud && !request.sensitive,
            sensitive: request.sensitive,
            excluded: Vec::new(),
        };
        let mut lane = self.select_lane(&routing, &recorder)?;

        let scheduler = DagScheduler::new(
            SchedulerDeps {
                registry: Arc::clone(&self.deps.tools),
                policy: Arc::clone(&self.deps.policy),
                approvals: self.deps.approvals.clone(),
                compactor: Arc::new(OutputCompactor::new(
                    Arc::clone(&self.deps.counter),
                    self.deps.spool.clone(),
                )),
                recorder: Arc::clone(&recorder),
                actor: self.config.actor,
                autonomy: self.config.autonomy,
            },
            self.config.scheduler,
        );
        let mut state = RunState {
            transcript: request.history.clone(),
            pinned: Vec::new(),
            breaker: CircuitBreaker::new(self.config.breaker),
            usage: TokenUsage::default(),
            cost_usd: 0.0,
            model_calls: 0,
            steps: 0,
            tool_reports: Vec::new(),
            models_used: Vec::new(),
            prewarmed: None,
            first_turn: true,
        };
        let context = StepContext {
            request: &request,
            descriptors: &descriptors,
            stable: &stable,
            volatile: &volatile,
            scheduler: &scheduler,
            recorder: &recorder,
            cancel: &cancel,
        };

        let mut finish: Option<Finish> = None;
        while state.steps < self.config.max_steps {
            if cancel.is_cancelled() {
                finish = Some(Finish {
                    status: RunStatus::Cancelled,
                    answer: String::new(),
                    verification: None,
                    reason: Some("cancelled".to_string()),
                });
                break;
            }
            state.steps += 1;
            match self.step(&context, &lane, &mut state).await? {
                StepResult::Continue => {}
                StepResult::Finished(done) => {
                    finish = Some(done);
                    break;
                }
                StepResult::Breaker(BreakerAction::Continue, _) => {}
                StepResult::Breaker(BreakerAction::SwitchStrategy, why) => {
                    if let Some(next) = next_mode(&lane.profile, lane.mode) {
                        lane.mode = next;
                    }
                    state.transcript.push(ChatMessage::text(
                        Role::User,
                        format!("The previous approach failed repeatedly ({why}). Do not repeat it; choose a different approach."),
                    ));
                }
                StepResult::Breaker(BreakerAction::Escalate, why) => {
                    routing.excluded.push(lane.profile.model_id.clone());
                    routing.prior_failures += self.config.escalation_step;
                    match self.select_lane(&routing, &recorder) {
                        Ok(next) => {
                            lane = next;
                            state.prewarmed = None;
                        }
                        Err(_) => {
                            finish = Some(Finish {
                                status: RunStatus::Aborted,
                                answer: String::new(),
                                verification: None,
                                reason: Some(format!("no escalation target left after: {why}")),
                            });
                            break;
                        }
                    }
                }
                StepResult::Breaker(BreakerAction::Abort, why) => {
                    finish = Some(Finish {
                        status: RunStatus::Aborted,
                        answer: String::new(),
                        verification: None,
                        reason: Some(why),
                    });
                    break;
                }
            }
        }
        let finish = finish.unwrap_or(Finish {
            status: RunStatus::NeedsReview,
            answer: String::new(),
            verification: None,
            reason: Some("step budget exhausted".to_string()),
        });

        let duration_ms = started.elapsed().as_millis() as u64;
        if let Some(memory) = &self.deps.memory {
            let steps: Vec<EpisodeStep> = state
                .tool_reports
                .iter()
                .enumerate()
                .map(|(index, report)| EpisodeStep {
                    index: index as u32,
                    action: report.invocation.tool.clone(),
                    outcome: clip(&report.observation(), 240),
                    success: report.is_ok(),
                })
                .collect();
            let _ = memory
                .record_episode(Episode {
                    run_id: request.run_id.clone(),
                    session: request.session.clone(),
                    task: request.task.clone(),
                    success: finish.status == RunStatus::Succeeded,
                    steps,
                    failure_signature: finish.reason.clone(),
                    model: lane.profile.model_id.clone(),
                    tokens: state.usage.total(),
                    cost_usd: state.cost_usd,
                    duration_ms,
                })
                .await;
        }
        recorder.emit(TrajectoryEvent::RunFinished {
            status: finish.status,
            steps: state.steps,
            cost_usd: state.cost_usd,
        });
        let answer = fit_prefix(
            &*self.deps.counter,
            &finish.answer,
            lane.profile.max_output_tokens.max(256).saturating_mul(4),
        )
        .to_string();
        Ok(RunOutcome {
            run_id: request.run_id.clone(),
            status: finish.status,
            answer,
            steps: state.steps,
            model_calls: state.model_calls,
            tool_reports: state.tool_reports,
            usage: state.usage,
            cost_usd: state.cost_usd,
            models_used: state.models_used,
            verification: finish.verification,
            stop_reason: finish.reason,
            duration_ms,
        })
    }
}

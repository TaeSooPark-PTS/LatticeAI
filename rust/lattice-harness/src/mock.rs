use std::collections::{BTreeMap, VecDeque};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};

use lattice_harness_api::context::{CompactionRequest, CompactionResult, ContextCompactor};
use lattice_harness_api::eval::{TrajectoryEvent, TrajectoryRecord, TrajectorySink};
use lattice_harness_api::ids::{HandleId, MemoryId, ModelId, RunId, ToolCallId};
use lattice_harness_api::memory::{Episode, MemoryQuery, MemoryRecord, MemoryStore};
use lattice_harness_api::model::{
    BackendHealth, BackendKind, ChatMessage, GenerationRequest, GenerationResponse, ModelBackend,
    ModelCapabilityProfile, ModelLocality, ModelRouter, ModelTier, PrewarmReport, PromptCaching,
    RoutingDecision, RoutingRequest, StopReason, TokenSink, TokenUsage, ToolCall,
};
use lattice_harness_api::retrieval::{RetrievalQuery, RetrievalResult, RetrievedChunk, Retriever};
use lattice_harness_api::security::{
    ActionRequest, ApprovalBroker, ApprovalOutcome, PolicyDecision, PolicyEngine,
    PrivilegeManifest, ProcessRole, RiskLevel,
};
use lattice_harness_api::tool::{
    OutputHandle, OutputSpool, ResourceClaim, SideEffect, Tool, ToolDescriptor, ToolInvocation,
    ToolMatch, ToolOutput, ToolRegistry, Verdict, VerificationReport, VerificationRequest,
    Verifier,
};
use lattice_harness_api::{BoxFuture, HarnessError, HarnessResult};
use serde_json::{json, Value};

use crate::strategy::select_mode;
use lattice_base::runtime::{lock, sha256_hex};

pub fn mock_profile(model: &str, tier: ModelTier) -> ModelCapabilityProfile {
    ModelCapabilityProfile {
        model_id: ModelId::new(model),
        backend: BackendKind::Mock,
        tier,
        locality: ModelLocality::Local,
        context_window: 8192,
        max_output_tokens: 1024,
        native_tool_calling: true,
        parallel_tool_calls: true,
        grammars: Vec::new(),
        json_mode: false,
        vision: false,
        supports_prefill: false,
        tool_role: true,
        prompt_caching: PromptCaching::None,
        measured_json_reliability: 0.9,
        resident_memory_mb: 1024,
        tokens_per_second: 30.0,
        cost_per_mtok_in: 0.0,
        cost_per_mtok_out: 0.0,
        image_caption: false,
        image_generation: false,
    }
}

pub struct ScriptedBackend {
    profile: ModelCapabilityProfile,
    script: Mutex<VecDeque<HarnessResult<GenerationResponse>>>,
    requests: Mutex<Vec<GenerationRequest>>,
    prewarms: Mutex<Vec<String>>,
    unloads: AtomicU32,
}

impl ScriptedBackend {
    pub fn new(profile: ModelCapabilityProfile) -> Self {
        Self {
            profile,
            script: Mutex::new(VecDeque::new()),
            requests: Mutex::new(Vec::new()),
            prewarms: Mutex::new(Vec::new()),
            unloads: AtomicU32::new(0),
        }
    }

    fn response(&self, text: &str, tool_calls: Vec<ToolCall>) -> GenerationResponse {
        let stop_reason = if tool_calls.is_empty() {
            StopReason::EndTurn
        } else {
            StopReason::ToolUse
        };
        GenerationResponse {
            model: self.profile.model_id.clone(),
            text: text.to_string(),
            tool_calls,
            stop_reason,
            usage: TokenUsage {
                input: 100,
                output: 20,
                cache_read: 0,
                cache_write: 0,
            },
            latency_ms: 5,
        }
    }

    pub fn push_text(&self, text: &str) -> &Self {
        let response = self.response(text, Vec::new());
        lock(&self.script).push_back(Ok(response));
        self
    }

    pub fn push_tool_calls(&self, calls: Vec<(&str, Value)>) -> &Self {
        let tool_calls = calls
            .into_iter()
            .enumerate()
            .map(|(index, (name, arguments))| ToolCall {
                id: ToolCallId::new(format!("mock-{index}")),
                name: name.to_string(),
                arguments,
            })
            .collect();
        let response = self.response("", tool_calls);
        lock(&self.script).push_back(Ok(response));
        self
    }

    pub fn push_error(&self, error: HarnessError) -> &Self {
        lock(&self.script).push_back(Err(error));
        self
    }

    pub fn requests(&self) -> Vec<GenerationRequest> {
        lock(&self.requests).clone()
    }

    pub fn prewarmed(&self) -> Vec<String> {
        lock(&self.prewarms).clone()
    }

    pub fn unload_count(&self) -> u32 {
        self.unloads.load(Ordering::SeqCst)
    }
}

impl ModelBackend for ScriptedBackend {
    fn profile(&self) -> ModelCapabilityProfile {
        self.profile.clone()
    }

    fn generate<'a>(
        &'a self,
        request: GenerationRequest,
        sink: Option<Arc<dyn TokenSink>>,
    ) -> BoxFuture<'a, HarnessResult<GenerationResponse>> {
        Box::pin(async move {
            lock(&self.requests).push(request);
            let next = lock(&self.script).pop_front();
            match next {
                Some(Ok(response)) => {
                    if let Some(sink) = sink {
                        sink.on_text(&response.text);
                    }
                    Ok(response)
                }
                Some(Err(error)) => Err(error),
                None => Err(HarnessError::backend("mock", "script exhausted", false)),
            }
        })
    }

    fn prewarm<'a>(
        &'a self,
        prefix: Vec<ChatMessage>,
        cache_key: String,
    ) -> BoxFuture<'a, HarnessResult<PrewarmReport>> {
        Box::pin(async move {
            lock(&self.prewarms).push(cache_key);
            Ok(PrewarmReport {
                cached_tokens: prefix.len() as u64,
                latency_ms: 0,
            })
        })
    }

    fn health<'a>(&'a self) -> BoxFuture<'a, HarnessResult<BackendHealth>> {
        Box::pin(async move {
            Ok(BackendHealth {
                loaded: true,
                resident_memory_mb: self.profile.resident_memory_mb,
                queue_depth: 0,
            })
        })
    }

    fn unload<'a>(&'a self) -> BoxFuture<'a, HarnessResult<()>> {
        Box::pin(async move {
            self.unloads.fetch_add(1, Ordering::SeqCst);
            Ok(())
        })
    }
}

pub struct StaticRouter {
    backends: Vec<Arc<dyn ModelBackend>>,
}

impl StaticRouter {
    pub fn new(backends: Vec<Arc<dyn ModelBackend>>) -> Self {
        Self { backends }
    }
}

impl ModelRouter for StaticRouter {
    fn route(&self, request: &RoutingRequest) -> HarnessResult<RoutingDecision> {
        self.backends
            .iter()
            .map(|backend| backend.profile())
            .find(|profile| !request.excluded.contains(&profile.model_id))
            .map(|profile| RoutingDecision {
                mode: select_mode(&profile),
                tier: profile.tier,
                model: profile.model_id,
                reason: "static order".to_string(),
            })
            .ok_or_else(|| HarnessError::not_found("no backend left to route to"))
    }

    fn backend(&self, model: &ModelId) -> Option<Arc<dyn ModelBackend>> {
        self.backends
            .iter()
            .find(|backend| &backend.profile().model_id == model)
            .map(Arc::clone)
    }
}

type Handler = Arc<dyn Fn(&ToolInvocation) -> HarnessResult<String> + Send + Sync>;
type Claimer = Arc<dyn Fn(&Value) -> ResourceClaim + Send + Sync>;

pub struct FnTool {
    descriptor: ToolDescriptor,
    handler: Handler,
    claimer: Option<Claimer>,
}

pub fn mock_tool(
    name: &str,
    risk: RiskLevel,
    handler: impl Fn(&ToolInvocation) -> HarnessResult<String> + Send + Sync + 'static,
) -> FnTool {
    FnTool {
        descriptor: ToolDescriptor {
            name: name.to_string(),
            summary: format!("mock tool {name}"),
            parameters: json!({"type": "object"}),
            risk,
            side_effect: SideEffect::None,
            idempotent: true,
            parallel_safe: true,
            timeout_ms: 5_000,
            max_output_tokens: 0,
            owner: ProcessRole::Orchestrator,
            tags: Vec::new(),
        },
        handler: Arc::new(handler),
        claimer: None,
    }
}

impl FnTool {
    pub fn with_claims(
        mut self,
        claimer: impl Fn(&Value) -> ResourceClaim + Send + Sync + 'static,
    ) -> Self {
        self.claimer = Some(Arc::new(claimer));
        self
    }

    pub fn exclusive(mut self) -> Self {
        self.descriptor.parallel_safe = false;
        self
    }

    pub fn with_output_tokens(mut self, max_output_tokens: u32) -> Self {
        self.descriptor.max_output_tokens = max_output_tokens;
        self
    }
}

impl Tool for FnTool {
    fn descriptor(&self) -> ToolDescriptor {
        self.descriptor.clone()
    }

    fn claims(&self, arguments: &Value) -> ResourceClaim {
        match &self.claimer {
            Some(claimer) => claimer(arguments),
            None => ResourceClaim::default(),
        }
    }

    fn invoke<'a>(
        &'a self,
        invocation: ToolInvocation,
    ) -> BoxFuture<'a, HarnessResult<ToolOutput>> {
        Box::pin(async move {
            let content = (self.handler)(&invocation)?;
            Ok(ToolOutput::text(invocation.call_id.clone(), content))
        })
    }
}

#[derive(Default)]
pub struct StaticRegistry {
    tools: BTreeMap<String, Arc<dyn Tool>>,
}

impl StaticRegistry {
    pub fn with(self, tool: impl Tool + 'static) -> Self {
        self.with_arc(Arc::new(tool))
    }

    pub fn with_arc(mut self, tool: Arc<dyn Tool>) -> Self {
        let name = tool.descriptor().name;
        self.tools.insert(name, tool);
        self
    }
}

impl ToolRegistry for StaticRegistry {
    fn pinned(&self) -> Vec<ToolDescriptor> {
        self.tools.values().map(|tool| tool.descriptor()).collect()
    }

    fn search<'a>(
        &'a self,
        query: &'a str,
        limit: usize,
    ) -> BoxFuture<'a, HarnessResult<Vec<ToolMatch>>> {
        Box::pin(async move {
            let needle = query.to_lowercase();
            Ok(self
                .tools
                .values()
                .map(|tool| tool.descriptor())
                .filter(|descriptor| needle.contains(&descriptor.name.to_lowercase()))
                .take(limit)
                .map(|descriptor| ToolMatch {
                    descriptor,
                    score: 1.0,
                })
                .collect())
        })
    }

    fn resolve(&self, name: &str) -> Option<Arc<dyn Tool>> {
        self.tools.get(name).cloned()
    }
}

#[derive(Debug, Clone, Copy, Default)]
pub struct AllowAllPolicy;

impl PolicyEngine for AllowAllPolicy {
    fn evaluate(&self, _request: &ActionRequest) -> PolicyDecision {
        PolicyDecision::Allow
    }

    fn manifest(&self, _role: ProcessRole) -> Option<PrivilegeManifest> {
        None
    }
}

pub struct FixedApprovals(pub ApprovalOutcome);

impl ApprovalBroker for FixedApprovals {
    fn request<'a>(
        &'a self,
        _request: &'a ActionRequest,
        _reason: &'a str,
    ) -> BoxFuture<'a, HarnessResult<ApprovalOutcome>> {
        Box::pin(async move { Ok(self.0.clone()) })
    }
}

#[derive(Default)]
pub struct MemorySpool {
    stored: Mutex<Vec<String>>,
}

impl MemorySpool {
    pub fn stored(&self) -> Vec<String> {
        lock(&self.stored).clone()
    }
}

impl OutputSpool for MemorySpool {
    fn persist<'a>(
        &'a self,
        run_id: &'a RunId,
        call_id: &'a ToolCallId,
        content: &'a str,
    ) -> BoxFuture<'a, HarnessResult<OutputHandle>> {
        Box::pin(async move {
            let mut stored = lock(&self.stored);
            stored.push(content.to_string());
            let index = stored.len();
            Ok(OutputHandle {
                id: HandleId::new(format!("{run_id}-{call_id}-{index}")),
                path: format!("memory://{run_id}/{call_id}"),
                bytes: content.len() as u64,
                sha256: sha256_hex(&[content]),
                media_type: "text/plain".to_string(),
            })
        })
    }
}

#[derive(Default)]
pub struct CollectingTrajectory {
    records: Mutex<Vec<TrajectoryRecord>>,
}

impl CollectingTrajectory {
    pub fn records(&self) -> Vec<TrajectoryRecord> {
        lock(&self.records).clone()
    }

    pub fn events(&self) -> Vec<TrajectoryEvent> {
        lock(&self.records)
            .iter()
            .map(|record| record.event.clone())
            .collect()
    }
}

impl TrajectorySink for CollectingTrajectory {
    fn record(&self, record: TrajectoryRecord) {
        lock(&self.records).push(record);
    }
}

pub struct FixedVerifier {
    verdicts: Mutex<VecDeque<HarnessResult<Verdict>>>,
}

impl FixedVerifier {
    pub fn new(verdicts: Vec<HarnessResult<Verdict>>) -> Self {
        Self {
            verdicts: Mutex::new(verdicts.into_iter().collect()),
        }
    }
}

impl Verifier for FixedVerifier {
    fn verify<'a>(
        &'a self,
        _request: VerificationRequest,
    ) -> BoxFuture<'a, HarnessResult<VerificationReport>> {
        Box::pin(async move {
            let next = lock(&self.verdicts).pop_front();
            let verdict = match next {
                Some(Ok(verdict)) => verdict,
                Some(Err(error)) => return Err(error),
                None => Verdict::Pass,
            };
            Ok(VerificationReport {
                verdict,
                reasons: if verdict == Verdict::Fail {
                    vec!["mock verifier rejected the answer".to_string()]
                } else {
                    Vec::new()
                },
                checked: Vec::new(),
                confidence: 1.0,
            })
        })
    }
}

pub struct FixedRetriever {
    pub chunks: Vec<RetrievedChunk>,
}

impl Retriever for FixedRetriever {
    fn retrieve<'a>(
        &'a self,
        query: RetrievalQuery,
    ) -> BoxFuture<'a, HarnessResult<RetrievalResult>> {
        Box::pin(async move {
            Ok(RetrievalResult {
                chunks: self.chunks.iter().take(query.top_k).cloned().collect(),
                degraded: Vec::new(),
                latency_ms: 0,
            })
        })
    }
}

#[derive(Default)]
pub struct InMemoryMemory {
    records: Mutex<Vec<MemoryRecord>>,
    episodes: Mutex<Vec<Episode>>,
}

impl InMemoryMemory {
    pub fn episodes(&self) -> Vec<Episode> {
        lock(&self.episodes).clone()
    }

    pub fn seed(&self, record: MemoryRecord) {
        lock(&self.records).push(record);
    }
}

impl MemoryStore for InMemoryMemory {
    fn recall<'a>(&'a self, query: MemoryQuery) -> BoxFuture<'a, HarnessResult<Vec<MemoryRecord>>> {
        Box::pin(async move {
            let records = lock(&self.records);
            let found: Vec<MemoryRecord> = records
                .iter()
                .filter(|record| query.tiers.contains(&record.tier))
                .filter(|record| !query.verified_only || record.verified)
                .filter(|record| record.confidence >= query.min_confidence)
                .take(query.top_k)
                .cloned()
                .collect();
            Ok(found)
        })
    }

    fn remember<'a>(&'a self, record: MemoryRecord) -> BoxFuture<'a, HarnessResult<MemoryId>> {
        Box::pin(async move {
            let id = record.id.clone();
            lock(&self.records).push(record);
            Ok(id)
        })
    }

    fn record_episode<'a>(&'a self, episode: Episode) -> BoxFuture<'a, HarnessResult<()>> {
        Box::pin(async move {
            lock(&self.episodes).push(episode);
            Ok(())
        })
    }

    fn forget<'a>(&'a self, id: &'a MemoryId) -> BoxFuture<'a, HarnessResult<()>> {
        Box::pin(async move {
            lock(&self.records).retain(|record| &record.id != id);
            Ok(())
        })
    }

    fn touch<'a>(&'a self, _ids: Vec<MemoryId>) -> BoxFuture<'a, HarnessResult<()>> {
        Box::pin(async move { Ok(()) })
    }
}

#[derive(Debug, Clone, Copy, Default)]
pub struct HeadCompactor;

impl ContextCompactor for HeadCompactor {
    fn compact<'a>(
        &'a self,
        request: CompactionRequest,
    ) -> BoxFuture<'a, HarnessResult<CompactionResult>> {
        Box::pin(async move {
            let mut before = 0usize;
            let mut lines: Vec<String> = Vec::new();
            for message in &request.messages {
                let text = message.joined_text();
                before += text.chars().count();
                lines.push(text.chars().take(80).collect());
            }
            let summary = lines.join("\n");
            Ok(CompactionResult {
                tokens_before: (before / 4) as u32,
                tokens_after: (summary.chars().count() / 4) as u32,
                summary,
            })
        })
    }
}

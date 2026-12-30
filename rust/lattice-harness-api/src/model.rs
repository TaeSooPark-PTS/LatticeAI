use std::sync::Arc;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::ids::{ModelId, RunId, ToolCallId};
use crate::{BoxFuture, HarnessResult};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ModelTier {
    Slm,
    Mid,
    Frontier,
}

impl ModelTier {
    pub fn rank(self) -> i32 {
        match self {
            ModelTier::Slm => 0,
            ModelTier::Mid => 1,
            ModelTier::Frontier => 2,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ModelLocality {
    Local,
    Cloud,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BackendKind {
    Ollama,
    LlamaCpp,
    Mlx,
    OpenAiCompatible,
    Anthropic,
    Gemini,
    Mock,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GrammarKind {
    Gbnf,
    JsonSchema,
    Regex,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolCallingMode {
    NativeTools,
    ConstrainedDecoding,
    JsonRepair,
    ReAct,
    Guided,
}

impl ToolCallingMode {
    pub fn label(self) -> &'static str {
        match self {
            ToolCallingMode::NativeTools => "native_tools",
            ToolCallingMode::ConstrainedDecoding => "constrained_decoding",
            ToolCallingMode::JsonRepair => "json_repair",
            ToolCallingMode::ReAct => "react",
            ToolCallingMode::Guided => "guided",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum PromptCaching {
    None,
    KvPrefix,
    Automatic,
    ExplicitBreakpoints { max_breakpoints: u8 },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ModelCapabilityProfile {
    pub model_id: ModelId,
    pub backend: BackendKind,
    pub tier: ModelTier,
    pub locality: ModelLocality,
    pub context_window: u32,
    pub max_output_tokens: u32,
    pub native_tool_calling: bool,
    pub parallel_tool_calls: bool,
    pub grammars: Vec<GrammarKind>,
    pub json_mode: bool,
    pub vision: bool,
    pub supports_prefill: bool,
    pub tool_role: bool,
    pub prompt_caching: PromptCaching,
    pub measured_json_reliability: f32,
    pub resident_memory_mb: u64,
    pub tokens_per_second: f32,
    pub cost_per_mtok_in: f64,
    pub cost_per_mtok_out: f64,
    #[serde(default)]
    pub image_caption: bool,
    #[serde(default)]
    pub image_generation: bool,
}

impl ModelCapabilityProfile {
    pub fn modalities(&self) -> Vec<crate::modality::Modality> {
        let mut out = Vec::new();
        if self.image_caption {
            out.push(crate::modality::Modality::ImageCaption);
        }
        if self.image_generation {
            out.push(crate::modality::Modality::ImageGeneration);
        }
        out
    }

    pub fn supports_grammar(&self, kind: GrammarKind) -> bool {
        self.grammars.contains(&kind)
    }

    pub fn is_local(&self) -> bool {
        self.locality == ModelLocality::Local
    }

    pub fn cost_usd(&self, usage: &TokenUsage) -> f64 {
        (usage.input as f64 * self.cost_per_mtok_in + usage.output as f64 * self.cost_per_mtok_out)
            / 1_000_000.0
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    System,
    User,
    Assistant,
    Tool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ToolCall {
    pub id: ToolCallId,
    pub name: String,
    pub arguments: Value,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ContentPart {
    Text {
        text: String,
    },
    Image {
        media_type: String,
        handle: String,
    },
    ToolCall {
        call: ToolCall,
    },
    ToolResult {
        call_id: ToolCallId,
        content: String,
        is_error: bool,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ChatMessage {
    pub role: Role,
    pub parts: Vec<ContentPart>,
    pub cache_breakpoint: bool,
    pub name: Option<String>,
}

impl ChatMessage {
    pub fn text(role: Role, text: impl Into<String>) -> Self {
        Self {
            role,
            parts: vec![ContentPart::Text { text: text.into() }],
            cache_breakpoint: false,
            name: None,
        }
    }

    pub fn tool_result(call_id: ToolCallId, content: impl Into<String>, is_error: bool) -> Self {
        Self {
            role: Role::Tool,
            parts: vec![ContentPart::ToolResult {
                call_id,
                content: content.into(),
                is_error,
            }],
            cache_breakpoint: false,
            name: None,
        }
    }

    pub fn joined_text(&self) -> String {
        let mut out = String::new();
        for part in &self.parts {
            if !out.is_empty() {
                out.push('\n');
            }
            match part {
                ContentPart::Text { text } => out.push_str(text),
                ContentPart::Image { media_type, .. } => {
                    out.push_str("[image ");
                    out.push_str(media_type);
                    out.push(']');
                }
                ContentPart::ToolCall { call } => {
                    out.push_str(&call.name);
                    out.push(' ');
                    out.push_str(&call.arguments.to_string());
                }
                ContentPart::ToolResult { content, .. } => out.push_str(content),
            }
        }
        out
    }

    pub fn tool_calls(&self) -> Vec<ToolCall> {
        self.parts
            .iter()
            .filter_map(|part| match part {
                ContentPart::ToolCall { call } => Some(call.clone()),
                _ => None,
            })
            .collect()
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ToolSpec {
    pub name: String,
    pub description: String,
    pub parameters: Value,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Constraint {
    None,
    JsonSchema { schema: Value },
    Gbnf { grammar: String },
    Regex { pattern: String },
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct RepeatPenalty {
    pub penalty: f32,
    #[serde(default)]
    pub last_n: Option<u32>,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct DryParams {
    pub multiplier: f32,
    pub base: f32,
    pub allowed_length: u32,
    #[serde(default)]
    pub penalty_last_n: Option<u32>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TaskClass {
    Chat,
    GroundedAnswer,
    AgentPlan,
    AgentAction,
    Extraction,
    Code,
    Summarize,
    Probe,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "mode", rename_all = "snake_case")]
pub enum ReasoningControl {
    Off,
    Auto,
    Budget { max_think_tokens: u32 },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "intent", rename_all = "snake_case")]
pub enum SamplingIntent {
    ProfileDefault,
    Deterministic,
    Override(SamplingParams),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DecisionCode {
    CtxClampedByBudget,
    KvQuantizedV,
    ExpertsStreamed,
    SpecDisabledLowAccept,
    ThinkBudgetForced,
    LoopGuardTriggered,
    SamplingParamDropped,
    TemplateMismatch,
    BudgetTrimmed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RepairKind {
    LoopGuardRetry,
    StabilityOrderRestored,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SamplingParams {
    pub temperature: f32,
    pub top_p: f32,
    pub max_tokens: u32,
    pub stop: Vec<String>,
    pub seed: Option<u64>,
    #[serde(default)]
    pub top_k: Option<u32>,
    #[serde(default)]
    pub min_p: Option<f32>,
    #[serde(default)]
    pub presence_penalty: Option<f32>,
    #[serde(default)]
    pub repeat_penalty: Option<RepeatPenalty>,
    #[serde(default)]
    pub dry: Option<DryParams>,
}

impl Default for SamplingParams {
    fn default() -> Self {
        Self {
            temperature: 0.2,
            top_p: 1.0,
            max_tokens: 1024,
            stop: Vec::new(),
            seed: None,
            top_k: None,
            min_p: None,
            presence_penalty: None,
            repeat_penalty: None,
            dry: None,
        }
    }
}

pub fn parse_generation_config(raw: &str) -> Option<SamplingParams> {
    let value: Value = serde_json::from_str(raw).ok()?;
    let obj = value.as_object()?;
    let mut params = SamplingParams::default();
    let mut found = false;
    if let Some(false) = obj.get("do_sample").and_then(Value::as_bool) {
        params.temperature = 0.0;
        found = true;
    }
    if let Some(temp) = obj.get("temperature").and_then(Value::as_f64) {
        if temp.is_finite() && temp >= 0.0 {
            params.temperature = temp as f32;
            found = true;
        }
    }
    if let Some(top_p) = obj.get("top_p").and_then(Value::as_f64) {
        if top_p.is_finite() && top_p > 0.0 && top_p <= 1.0 {
            params.top_p = top_p as f32;
            found = true;
        }
    }
    if let Some(top_k) = obj.get("top_k").and_then(Value::as_u64) {
        if let Ok(k) = u32::try_from(top_k) {
            if k > 0 {
                params.top_k = Some(k);
                found = true;
            }
        }
    }
    if let Some(min_p) = obj.get("min_p").and_then(Value::as_f64) {
        if min_p.is_finite() && (0.0..1.0).contains(&min_p) {
            params.min_p = Some(min_p as f32);
            found = true;
        }
    }
    if let Some(penalty) = obj
        .get("repetition_penalty")
        .or_else(|| obj.get("repeat_penalty"))
        .and_then(Value::as_f64)
    {
        if penalty.is_finite() && penalty > 0.0 {
            let last_n = obj
                .get("repetition_context_size")
                .or_else(|| obj.get("repeat_last_n"))
                .and_then(Value::as_u64)
                .and_then(|v| u32::try_from(v).ok());
            params.repeat_penalty = Some(RepeatPenalty {
                penalty: penalty as f32,
                last_n,
            });
            found = true;
        }
    }
    if let Some(pres) = obj.get("presence_penalty").and_then(Value::as_f64) {
        if pres.is_finite() {
            params.presence_penalty = Some(pres as f32);
            found = true;
        }
    }
    found.then_some(params)
}

pub fn load_recommended_sampling(model_path: &std::path::Path) -> Option<SamplingParams> {
    let dir = if model_path.is_dir() {
        model_path
    } else {
        model_path.parent()?
    };
    let config_path = dir.join("generation_config.json");
    let text = std::fs::read_to_string(config_path).ok()?;
    parse_generation_config(&text)
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GenerationRequest {
    pub model: ModelId,
    pub messages: Vec<ChatMessage>,
    pub tools: Vec<ToolSpec>,
    pub constraint: Constraint,
    pub sampling: SamplingParams,
    pub prefill: String,
    pub cache_key: String,
    pub stable_prefix_messages: usize,
    pub run_id: Option<RunId>,
    pub timeout_ms: u64,
}

impl GenerationRequest {
    pub fn new(model: ModelId, messages: Vec<ChatMessage>) -> Self {
        Self {
            model,
            messages,
            tools: Vec::new(),
            constraint: Constraint::None,
            sampling: SamplingParams::default(),
            prefill: String::new(),
            cache_key: String::new(),
            stable_prefix_messages: 0,
            run_id: None,
            timeout_ms: 120_000,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StopReason {
    EndTurn,
    ToolUse,
    MaxTokens,
    StopSequence,
    PauseTurn,
    ServerTimeout,
    Cancelled,
    Error,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TokenUsage {
    pub input: u64,
    pub output: u64,
    pub cache_read: u64,
    pub cache_write: u64,
}

impl TokenUsage {
    pub fn add(&mut self, other: TokenUsage) {
        self.input += other.input;
        self.output += other.output;
        self.cache_read += other.cache_read;
        self.cache_write += other.cache_write;
    }

    pub fn total(&self) -> u64 {
        self.input + self.output
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GenerationResponse {
    pub model: ModelId,
    pub text: String,
    pub tool_calls: Vec<ToolCall>,
    pub stop_reason: StopReason,
    pub usage: TokenUsage,
    pub latency_ms: u64,
}

pub trait TokenSink: Send + Sync {
    fn on_text(&self, delta: &str);

    fn should_continue(&self) -> bool {
        true
    }

    fn emit(&self, delta: &str) -> bool {
        if !self.should_continue() {
            return false;
        }
        self.on_text(delta);
        self.should_continue()
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PrewarmReport {
    pub cached_tokens: u64,
    pub latency_ms: u64,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct BackendHealth {
    pub loaded: bool,
    pub resident_memory_mb: u64,
    pub queue_depth: u32,
}

pub trait ModelBackend: Send + Sync {
    fn generate_kv<'a>(
        &'a self,
        request: GenerationRequest,
        attempt: &'a mut crate::model_kv::KvAttempt<'_>,
    ) -> BoxFuture<'a, HarnessResult<GenerationResponse>> {
        Box::pin(attempt.decode(self, request))
    }
    fn kv_backend(&self, _model: &ModelId) -> Option<Arc<dyn crate::model_kv::KvBackend>> {
        None
    }
    fn profile(&self) -> ModelCapabilityProfile;
    fn generate<'a>(
        &'a self,
        request: GenerationRequest,
        sink: Option<Arc<dyn TokenSink>>,
    ) -> BoxFuture<'a, HarnessResult<GenerationResponse>>;
    fn prewarm<'a>(
        &'a self,
        prefix: Vec<ChatMessage>,
        cache_key: String,
    ) -> BoxFuture<'a, HarnessResult<PrewarmReport>>;
    fn health<'a>(&'a self) -> BoxFuture<'a, HarnessResult<BackendHealth>>;
    fn unload<'a>(&'a self) -> BoxFuture<'a, HarnessResult<()>>;
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SlotRequest {
    pub model: ModelId,
    pub memory_mb: u64,
    pub priority: u8,
    pub pinned: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SlotLease {
    pub lease_id: u64,
    pub model: ModelId,
    pub memory_mb: u64,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct MemoryPressure {
    pub total_mb: u64,
    pub reserved_mb: u64,
    pub resident_mb: u64,
}

pub struct SlotGuard<'a> {
    slots: &'a dyn SlotManager,
    lease: Option<SlotLease>,
}

impl<'a> SlotGuard<'a> {
    pub fn new(slots: &'a dyn SlotManager, lease: SlotLease) -> Self {
        Self {
            slots,
            lease: Some(lease),
        }
    }
    pub async fn release(mut self) -> HarnessResult<()> {
        if let Some(lease) = &self.lease {
            self.slots.release(lease.clone()).await?;
            self.lease = None;
        }
        Ok(())
    }
}

impl Drop for SlotGuard<'_> {
    fn drop(&mut self) {
        if let Some(lease) = self.lease.take() {
            self.slots.abandon(lease);
        }
    }
}

pub trait SlotManager: Send + Sync {
    fn abandon(&self, lease: SlotLease);
    fn acquire<'a>(&'a self, request: SlotRequest) -> BoxFuture<'a, HarnessResult<SlotLease>>;
    fn release<'a>(&'a self, lease: SlotLease) -> BoxFuture<'a, HarnessResult<()>>;
    fn pressure(&self) -> MemoryPressure;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TaskKind {
    Chat,
    Plan,
    Execute,
    Verify,
    Summarize,
    Extract,
    Vision,
    Code,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Difficulty {
    pub score: f32,
    pub signals: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RoutingRequest {
    pub task_kind: TaskKind,
    pub difficulty: Difficulty,
    pub needs_tools: bool,
    pub needs_vision: bool,
    pub estimated_input_tokens: u32,
    pub prior_failures: u32,
    pub allow_cloud: bool,
    pub sensitive: bool,
    pub excluded: Vec<ModelId>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RoutingDecision {
    pub model: ModelId,
    pub mode: ToolCallingMode,
    pub tier: ModelTier,
    pub reason: String,
}

pub trait ModelRouter: Send + Sync {
    fn route(&self, request: &RoutingRequest) -> HarnessResult<RoutingDecision>;
    fn backend(&self, model: &ModelId) -> Option<Arc<dyn ModelBackend>>;
}

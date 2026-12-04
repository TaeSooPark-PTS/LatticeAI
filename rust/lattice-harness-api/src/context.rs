use serde::{Deserialize, Serialize};

use crate::model::{ChatMessage, Role};
use crate::{BoxFuture, HarnessResult};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ContextCategory {
    SystemPolicy,
    ToolSchemas,
    ProceduralMemory,
    RepoMap,
    SemanticMemory,
    EpisodicMemory,
    Retrieval,
    History,
    ToolResults,
    Scratchpad,
    UserTurn,
}

impl ContextCategory {
    pub const ALL: [ContextCategory; 11] = [
        ContextCategory::SystemPolicy,
        ContextCategory::ToolSchemas,
        ContextCategory::ProceduralMemory,
        ContextCategory::RepoMap,
        ContextCategory::SemanticMemory,
        ContextCategory::EpisodicMemory,
        ContextCategory::Retrieval,
        ContextCategory::History,
        ContextCategory::ToolResults,
        ContextCategory::Scratchpad,
        ContextCategory::UserTurn,
    ];

    pub fn label(self) -> &'static str {
        match self {
            ContextCategory::SystemPolicy => "System",
            ContextCategory::ToolSchemas => "Tools",
            ContextCategory::ProceduralMemory => "Procedures",
            ContextCategory::RepoMap => "Repository map",
            ContextCategory::SemanticMemory => "Known facts",
            ContextCategory::EpisodicMemory => "Past attempts",
            ContextCategory::Retrieval => "Retrieved context",
            ContextCategory::History => "History",
            ContextCategory::ToolResults => "Observations",
            ContextCategory::Scratchpad => "Scratchpad",
            ContextCategory::UserTurn => "Request",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Stability {
    Static,
    SessionStable,
    History,
    Turn,
    TurnVolatile,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PromptSegment {
    pub category: ContextCategory,
    pub stability: Stability,
    pub message: ChatMessage,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ContextSegment {
    pub category: ContextCategory,
    pub stability: Stability,
    pub role: Role,
    pub text: String,
    pub priority: u8,
    pub relevance: f32,
    pub source: String,
    pub compressible: bool,
}

impl ContextSegment {
    pub fn new(
        category: ContextCategory,
        stability: Stability,
        source: impl Into<String>,
        text: impl Into<String>,
    ) -> Self {
        Self {
            category,
            stability,
            role: Role::System,
            text: text.into(),
            priority: 100,
            relevance: 0.0,
            source: source.into(),
            compressible: false,
        }
    }

    pub fn with_priority(mut self, priority: u8) -> Self {
        self.priority = priority;
        self
    }

    pub fn with_relevance(mut self, relevance: f32) -> Self {
        self.relevance = relevance;
        self
    }

    pub fn compressible(mut self, compressible: bool) -> Self {
        self.compressible = compressible;
        self
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CategoryBudget {
    pub category: ContextCategory,
    pub weight: f32,
    pub min_tokens: u32,
    pub max_tokens: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BudgetPolicy {
    pub context_window: u32,
    pub reserved_output: u32,
    pub safety_margin: u32,
    pub per_message_overhead: u32,
    pub compaction_threshold: f32,
    pub categories: Vec<CategoryBudget>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CategoryUsage {
    pub category: ContextCategory,
    pub demanded: u32,
    pub allotted: u32,
    pub used: u32,
    pub dropped_segments: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AssembledPrompt {
    pub messages: Vec<ChatMessage>,
    pub stable_prefix_messages: usize,
    pub prefix_hash: String,
    pub total_tokens: u32,
    pub available_tokens: u32,
    pub usage: Vec<CategoryUsage>,
    pub dropped_sources: Vec<String>,
    pub dropped_history_messages: usize,
    pub compaction_recommended: bool,
}

pub trait TokenCounter: Send + Sync {
    fn count(&self, text: &str) -> u32;
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CompactionRequest {
    pub messages: Vec<ChatMessage>,
    pub target_tokens: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CompactionResult {
    pub summary: String,
    pub tokens_before: u32,
    pub tokens_after: u32,
}

pub trait ContextCompactor: Send + Sync {
    fn compact<'a>(
        &'a self,
        request: CompactionRequest,
    ) -> BoxFuture<'a, HarnessResult<CompactionResult>>;
}

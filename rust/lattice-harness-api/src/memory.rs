use serde::{Deserialize, Serialize};

use crate::ids::{MemoryId, ModelId, RunId, SessionId};
use crate::{BoxFuture, HarnessResult};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MemoryTier {
    Working,
    Episodic,
    Semantic,
    Procedural,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MemoryKind {
    Fact,
    Preference,
    Rule,
    Skill,
    Trajectory,
    Observation,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MemoryRecord {
    pub id: MemoryId,
    pub tier: MemoryTier,
    pub kind: MemoryKind,
    pub text: String,
    pub tags: Vec<String>,
    pub confidence: f32,
    pub verified: bool,
    pub created_ms: u64,
    pub last_used_ms: u64,
    pub uses: u32,
    pub session: Option<SessionId>,
    pub source_run: Option<RunId>,
    pub supersedes: Option<MemoryId>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MemoryQuery {
    pub text: String,
    pub tiers: Vec<MemoryTier>,
    pub top_k: usize,
    pub min_confidence: f32,
    pub verified_only: bool,
    pub session: Option<SessionId>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EpisodeStep {
    pub index: u32,
    pub action: String,
    pub outcome: String,
    pub success: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Episode {
    pub run_id: RunId,
    pub session: Option<SessionId>,
    pub task: String,
    pub success: bool,
    pub steps: Vec<EpisodeStep>,
    pub failure_signature: Option<String>,
    pub model: ModelId,
    pub tokens: u64,
    pub cost_usd: f64,
    pub duration_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Contradiction {
    pub existing: MemoryId,
    pub incoming_text: String,
    pub explanation: String,
    pub confidence: f32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum ConsolidationAction {
    Promote {
        id: MemoryId,
        to: MemoryTier,
    },
    Merge {
        ids: Vec<MemoryId>,
        text: String,
    },
    Supersede {
        old: MemoryId,
        new_text: String,
    },
    Expire {
        id: MemoryId,
    },
    Quarantine {
        id: MemoryId,
        reason: String,
    },
    Review {
        id: MemoryId,
        to: MemoryTier,
        supersedes: Option<MemoryId>,
        reason: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConsolidationReport {
    pub examined: usize,
    pub actions: Vec<ConsolidationAction>,
}

pub trait MemoryStore: Send + Sync {
    fn recall<'a>(&'a self, query: MemoryQuery) -> BoxFuture<'a, HarnessResult<Vec<MemoryRecord>>>;
    fn remember<'a>(&'a self, record: MemoryRecord) -> BoxFuture<'a, HarnessResult<MemoryId>>;
    fn record_episode<'a>(&'a self, episode: Episode) -> BoxFuture<'a, HarnessResult<()>>;
    fn forget<'a>(&'a self, id: &'a MemoryId) -> BoxFuture<'a, HarnessResult<()>>;
    fn touch<'a>(&'a self, ids: Vec<MemoryId>) -> BoxFuture<'a, HarnessResult<()>>;
}

pub trait ContradictionDetector: Send + Sync {
    fn detect<'a>(
        &'a self,
        incoming: &'a MemoryRecord,
        neighbors: Vec<MemoryRecord>,
    ) -> BoxFuture<'a, HarnessResult<Vec<Contradiction>>>;
}

pub trait Consolidator: Send + Sync {
    fn consolidate<'a>(
        &'a self,
        since_ms: u64,
    ) -> BoxFuture<'a, HarnessResult<ConsolidationReport>>;
}

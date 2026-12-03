use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::ids::ChunkId;
use crate::{BoxFuture, HarnessResult};

pub const RRF_K: f32 = 60.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RetrievalChannel {
    Bm25,
    Dense,
    Graph,
    Symbol,
    Rerank,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RetrievalQuery {
    pub text: String,
    pub top_k: usize,
    pub channels: Vec<RetrievalChannel>,
    pub workspace_id: Option<String>,
    #[serde(default)]
    pub viewer: Option<String>,
    pub filters: BTreeMap<String, String>,
    pub expand_parents: bool,
    pub rerank: bool,
    pub token_budget: u32,
}

impl RetrievalQuery {
    pub fn hybrid(text: impl Into<String>, top_k: usize) -> Self {
        Self {
            text: text.into(),
            top_k,
            channels: vec![RetrievalChannel::Bm25, RetrievalChannel::Dense],
            workspace_id: None,
            viewer: None,
            filters: BTreeMap::new(),
            expand_parents: true,
            rerank: true,
            token_budget: 0,
        }
    }

    pub fn scoped(mut self, workspace_id: Option<&str>, viewer: Option<&str>) -> Self {
        self.workspace_id = workspace_id
            .map(str::trim)
            .filter(|id| !id.is_empty())
            .map(str::to_string);
        self.viewer = viewer
            .map(str::trim)
            .filter(|who| !who.is_empty())
            .map(str::to_lowercase);
        self
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct ChannelScore {
    pub channel: RetrievalChannel,
    pub rank: u32,
    pub score: f32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RetrievedChunk {
    pub chunk_id: ChunkId,
    pub parent_id: Option<ChunkId>,
    pub source: String,
    pub context_header: String,
    pub text: String,
    pub fused_score: f32,
    pub channel_scores: Vec<ChannelScore>,
    pub tokens: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RetrievalResult {
    pub chunks: Vec<RetrievedChunk>,
    pub degraded: Vec<String>,
    pub latency_ms: u64,
}

pub trait Retriever: Send + Sync {
    fn retrieve<'a>(
        &'a self,
        query: RetrievalQuery,
    ) -> BoxFuture<'a, HarnessResult<RetrievalResult>>;
}

pub trait Reranker: Send + Sync {
    fn rerank<'a>(
        &'a self,
        query: &'a str,
        chunks: Vec<RetrievedChunk>,
        top_k: usize,
    ) -> BoxFuture<'a, HarnessResult<Vec<RetrievedChunk>>>;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EmbedKind {
    Query,
    Document,
}

pub trait Embedder: Send + Sync {
    fn dimensions(&self) -> usize;
    fn embed<'a>(
        &'a self,
        texts: Vec<String>,
        kind: EmbedKind,
    ) -> BoxFuture<'a, HarnessResult<Vec<Vec<f32>>>>;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SymbolKind {
    Function,
    Method,
    Struct,
    Enum,
    Trait,
    Class,
    Interface,
    Module,
    Constant,
    TypeAlias,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SymbolRef {
    pub name: String,
    pub kind: SymbolKind,
    pub file: String,
    pub line: u32,
    pub signature: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RepoMapRequest {
    pub root: String,
    pub focus_files: Vec<String>,
    pub focus_symbols: Vec<String>,
    pub token_budget: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RepoMap {
    pub text: String,
    pub tokens: u32,
    pub files: usize,
    pub symbols: usize,
    pub truncated: bool,
}

pub trait CodeGraph: Send + Sync {
    fn repo_map<'a>(&'a self, request: RepoMapRequest) -> BoxFuture<'a, HarnessResult<RepoMap>>;
    fn definitions<'a>(&'a self, name: &'a str) -> BoxFuture<'a, HarnessResult<Vec<SymbolRef>>>;
    fn callers<'a>(&'a self, symbol: &'a SymbolRef)
        -> BoxFuture<'a, HarnessResult<Vec<SymbolRef>>>;
    fn callees<'a>(&'a self, symbol: &'a SymbolRef)
        -> BoxFuture<'a, HarnessResult<Vec<SymbolRef>>>;
    fn reindex<'a>(&'a self, changed_files: Vec<String>) -> BoxFuture<'a, HarnessResult<usize>>;
}

use std::collections::{BTreeMap, BTreeSet};

use lattice_base::pytext::safe_loads;
use lattice_core::read::NodeRow;
use lattice_harness_api::retrieval::{RetrievalChannel, RetrievedChunk};
use lattice_harness_api::{HarnessError, HarnessResult};
use lattice_retrieval_engine::bm25::{
    bm25f_search, expand_knowledge_graph, load_scoped_corpus, Bm25fParams, GraphRagConfig,
};
use lattice_retrieval_engine::service::Scope;
use lattice_retrieval_engine::vector::{
    vector_search_aligned, VectorQueryInput, VectorSearchOptions,
};
use rusqlite::Connection;
use serde_json::{Map, Value};

use crate::chunk::{build_chunk, expand_parents, section_of, source_of, Candidate, ParentText};
use crate::rrf::{fuse, ChannelRanking};
use crate::store::{chunk_row, core_error, node_row};

const GRAPH_SEEDS: usize = 12;
const GRAPH_CORPUS_ROWS: i64 = 5_000;

#[derive(Debug, Clone, PartialEq)]
pub struct DenseQuery {
    pub model_id: String,
    pub vector: Vec<f64>,
    pub hash_fallback: bool,
}

#[derive(Debug, Clone, Default)]
pub struct SearchPlan {
    pub text: String,
    pub scope: Scope,
    pub channels: Vec<RetrievalChannel>,
    pub dense: Option<DenseQuery>,
    pub pool: usize,
    pub filters: BTreeMap<String, String>,
    pub expand_parents: bool,
    pub extra: Vec<(ChannelRanking, Vec<Candidate>)>,
}

#[derive(Debug, Clone, Default)]
pub struct SearchOutcome {
    pub chunks: Vec<RetrievedChunk>,
    pub degraded: BTreeSet<String>,
}

struct Collector<'a> {
    plan: &'a SearchPlan,
    rankings: Vec<ChannelRanking>,
    candidates: BTreeMap<String, Candidate>,
    degraded: BTreeSet<String>,
    first_error: Option<HarnessError>,
    succeeded: usize,
}

pub fn channel_name(channel: RetrievalChannel) -> &'static str {
    match channel {
        RetrievalChannel::Bm25 => "bm25",
        RetrievalChannel::Dense => "dense",
        RetrievalChannel::Graph => "graph",
        RetrievalChannel::Symbol => "symbol",
        RetrievalChannel::Rerank => "rerank",
    }
}

pub fn node_candidate(row: &NodeRow) -> Candidate {
    let metadata = safe_loads(row.metadata_json.as_deref());
    let title = row.title.clone().unwrap_or_default();
    let summary = row.summary.clone().unwrap_or_default();
    let text = if summary.trim().is_empty() {
        title.clone()
    } else {
        summary
    };
    Candidate {
        id: row.id.clone(),
        parent_id: None,
        section: section_of(&metadata),
        source: source_of(&row.id, &metadata),
        node_type: row.node_type.clone().unwrap_or_default(),
        title,
        text,
        metadata,
    }
}

fn value_text(value: &Value) -> Option<String> {
    match value {
        Value::String(text) => Some(text.clone()),
        Value::Number(number) => Some(number.to_string()),
        Value::Bool(flag) => Some(flag.to_string()),
        _ => None,
    }
}

pub fn passes_filters(candidate: &Candidate, filters: &BTreeMap<String, String>) -> bool {
    filters.iter().all(|(key, expected)| {
        if key == "type" || key == "node_type" {
            return candidate.node_type == *expected;
        }
        candidate
            .metadata
            .get(key)
            .and_then(value_text)
            .is_some_and(|actual| actual == *expected)
    })
}

impl<'a> Collector<'a> {
    fn wants(&self, channel: RetrievalChannel) -> bool {
        self.plan.channels.contains(&channel)
    }

    fn fail(&mut self, channel: RetrievalChannel, error: HarnessError) {
        self.degraded.insert(channel_name(channel).to_string());
        if self.first_error.is_none() {
            self.first_error = Some(error);
        }
    }

    fn admit(&mut self, ranking: &mut ChannelRanking, candidate: Candidate, score: f32) {
        if !passes_filters(&candidate, &self.plan.filters) {
            return;
        }
        ranking.push(candidate.id.clone(), score);
        self.candidates
            .entry(candidate.id.clone())
            .or_insert(candidate);
    }

    fn bm25(&mut self, conn: &Connection) -> Vec<(String, f64)> {
        let limit = i64::try_from(self.plan.pool).unwrap_or(i64::MAX);
        match bm25f_search(
            conn,
            &self.plan.text,
            limit,
            &self.plan.scope,
            &Bm25fParams::default(),
        ) {
            Ok(hits) => {
                self.succeeded += 1;
                let seeds = hits
                    .iter()
                    .take(GRAPH_SEEDS)
                    .map(|hit| (hit.node.id.clone(), hit.bm25_score))
                    .collect();
                if self.wants(RetrievalChannel::Bm25) {
                    let mut ranking = ChannelRanking::new(RetrievalChannel::Bm25);
                    for hit in &hits {
                        self.admit(
                            &mut ranking,
                            node_candidate(&hit.node),
                            hit.bm25_score as f32,
                        );
                    }
                    self.rankings.push(ranking);
                }
                seeds
            }
            Err(error) => {
                self.fail(RetrievalChannel::Bm25, core_error(error));
                Vec::new()
            }
        }
    }

    fn dense_candidate(&self, conn: &Connection, item: &Value) -> HarnessResult<Option<Candidate>> {
        let text_of = |key: &str| {
            item.get(key)
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string()
        };
        let id = text_of("id");
        let node_id = text_of("node_id");
        let parent_metadata = item
            .get("metadata")
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default();
        if item.get("item_type").and_then(Value::as_str) == Some("chunk") {
            let row = chunk_row(conn, &id)?;
            let (text, chunk_metadata, source_node) = match row {
                Some(row) => (
                    row.text,
                    safe_loads(row.metadata_json.as_deref()),
                    row.source_node,
                ),
                None => (text_of("summary"), Map::new(), node_id.clone()),
            };
            let parent = if node_id.is_empty() {
                source_node
            } else {
                node_id
            };
            let parent_id = (!parent.is_empty() && parent != id).then_some(parent);
            let source_key = parent_id.clone().unwrap_or_else(|| id.clone());
            let mut metadata = parent_metadata;
            for (key, value) in chunk_metadata.iter() {
                metadata.insert(key.clone(), value.clone());
            }
            return Ok(Some(Candidate {
                parent_id,
                title: text_of("title"),
                section: section_of(&chunk_metadata),
                source: source_of(&source_key, &metadata),
                node_type: "Chunk".into(),
                text,
                metadata,
                id,
            }));
        }
        let key = if node_id.is_empty() { id } else { node_id };
        if key.is_empty() {
            return Ok(None);
        }
        if let Some(row) = node_row(conn, &key)? {
            return Ok(Some(node_candidate(&row)));
        }
        Ok(Some(Candidate {
            source: source_of(&key, &parent_metadata),
            section: section_of(&parent_metadata),
            title: text_of("title"),
            text: text_of("summary"),
            node_type: text_of("type"),
            metadata: parent_metadata,
            parent_id: None,
            id: key,
        }))
    }

    fn dense(&mut self, conn: &Connection) {
        let Some(dense) = self.plan.dense.clone() else {
            self.degraded.insert("dense".into());
            return;
        };
        let options = VectorSearchOptions {
            limit: i64::try_from(self.plan.pool.min(100)).unwrap_or(100),
            min_score: f64::MIN,
            scope: Some(&self.plan.scope),
            include_historical: false,
        };
        let input = VectorQueryInput::Precomputed {
            model_id: &dense.model_id,
            vector: &dense.vector,
            is_hash_fallback: dense.hash_fallback,
        };
        let report = match vector_search_aligned(conn, input, &self.plan.text, &options) {
            Ok(report) => report,
            Err(error) => {
                self.fail(RetrievalChannel::Dense, core_error(error));
                return;
            }
        };
        if report.get("reindex_required").and_then(Value::as_bool) == Some(true) {
            self.degraded.insert("dense".into());
            return;
        }
        let matches = report
            .get("matches")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        let mut ranking = ChannelRanking::new(RetrievalChannel::Dense);
        for item in &matches {
            let score = item.get("score").and_then(Value::as_f64).unwrap_or(0.0) as f32;
            match self.dense_candidate(conn, item) {
                Ok(Some(candidate)) => self.admit(&mut ranking, candidate, score),
                Ok(None) => {}
                Err(error) => {
                    self.fail(RetrievalChannel::Dense, error);
                    return;
                }
            }
        }
        self.succeeded += 1;
        self.rankings.push(ranking);
    }

    fn graph(&mut self, conn: &Connection, seeds: &[(String, f64)]) {
        if seeds.is_empty() {
            if self.degraded.contains("bm25") {
                self.degraded.insert("graph".into());
            } else {
                self.succeeded += 1;
            }
            return;
        }
        let config = GraphRagConfig {
            include_historical: false,
            ..GraphRagConfig::default()
        };
        let expanded =
            load_scoped_corpus(conn, &self.plan.scope, GRAPH_CORPUS_ROWS).and_then(|corpus| {
                expand_knowledge_graph(conn, seeds, &corpus, &self.plan.scope, &config)
            });
        match expanded {
            Ok(mut hits) => {
                hits.sort_by(|a, b| {
                    b.graph_score
                        .partial_cmp(&a.graph_score)
                        .unwrap_or(std::cmp::Ordering::Equal)
                        .then_with(|| a.node.id.cmp(&b.node.id))
                });
                let mut ranking = ChannelRanking::new(RetrievalChannel::Graph);
                for hit in &hits {
                    self.admit(
                        &mut ranking,
                        node_candidate(&hit.node),
                        hit.graph_score as f32,
                    );
                }
                self.succeeded += 1;
                self.rankings.push(ranking);
            }
            Err(error) => self.fail(RetrievalChannel::Graph, core_error(error)),
        }
    }
}

pub fn search(conn: &Connection, plan: &SearchPlan) -> HarnessResult<SearchOutcome> {
    let mut collector = Collector {
        plan,
        rankings: Vec::new(),
        candidates: BTreeMap::new(),
        degraded: BTreeSet::new(),
        first_error: None,
        succeeded: 0,
    };
    let wants_graph = collector.wants(RetrievalChannel::Graph);
    let seeds = if collector.wants(RetrievalChannel::Bm25) || wants_graph {
        collector.bm25(conn)
    } else {
        Vec::new()
    };
    if collector.wants(RetrievalChannel::Dense) {
        collector.dense(conn);
    }
    if wants_graph {
        collector.graph(conn, &seeds);
    }
    for (extra, candidates) in &plan.extra {
        let mut ranking = ChannelRanking::new(extra.channel);
        let by_id: BTreeMap<&str, &Candidate> =
            candidates.iter().map(|c| (c.id.as_str(), c)).collect();
        for (id, score) in &extra.hits {
            if let Some(candidate) = by_id.get(id.as_str()) {
                collector.admit(&mut ranking, (*candidate).clone(), *score);
            }
        }
        collector.succeeded += 1;
        collector.rankings.push(ranking);
    }
    if collector.succeeded == 0 {
        if let Some(error) = collector.first_error.take() {
            return Err(error);
        }
    }
    let fused = fuse(&collector.rankings);
    let chunks: Vec<RetrievedChunk> = fused
        .iter()
        .filter_map(|hit| {
            collector
                .candidates
                .get(hit.chunk_id.as_str())
                .map(|candidate| build_chunk(hit, candidate))
        })
        .take(plan.pool.max(1))
        .collect();
    let chunks = if plan.expand_parents {
        expand_parents(chunks, |id| {
            node_row(conn, id).ok().flatten().map(|row| {
                let candidate = node_candidate(&row);
                ParentText {
                    id: candidate.id,
                    title: candidate.title,
                    text: candidate.text,
                    source: candidate.source,
                }
            })
        })
    } else {
        chunks
    };
    Ok(SearchOutcome {
        chunks,
        degraded: collector.degraded,
    })
}

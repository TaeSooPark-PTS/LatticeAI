use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use lattice_harness_api::computer::ComputerStepReport;
use lattice_harness_api::eval::{
    EvalMetric, EvalRunner, MetricValue, RunStatus, TrajectoryEvent, TrajectoryRecord,
};
use lattice_harness_api::ids::{ChunkId, RunId};
use lattice_harness_api::retrieval::{RetrievalQuery, Retriever};
use lattice_harness_api::tool::ToolStatus;
use lattice_harness_api::{BoxFuture, HarnessError, HarnessResult};
use serde::{Deserialize, Serialize};

use crate::memory::schema::io_error;
use crate::memory::trajectory::{read_trajectory, trajectory_dir, trajectory_path};

pub const ALL_RUNS_SUITE: &str = "all";
pub const DEFAULT_RAG_K: u32 = 5;

fn default_rag_k() -> u32 {
    DEFAULT_RAG_K
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RagCase {
    pub query: String,
    pub relevant: Vec<ChunkId>,
    #[serde(default)]
    pub retrieved: Option<Vec<ChunkId>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EvalSuite {
    #[serde(default)]
    pub runs: Vec<RunId>,
    #[serde(default)]
    pub rag_cases: Vec<RagCase>,
    #[serde(default = "default_rag_k")]
    pub rag_k: u32,
}

impl Default for EvalSuite {
    fn default() -> Self {
        Self {
            runs: Vec::new(),
            rag_cases: Vec::new(),
            rag_k: DEFAULT_RAG_K,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EvalRunnerConfig {
    pub data_dir: PathBuf,
    pub code_exec_tools: Vec<String>,
}

impl EvalRunnerConfig {
    pub fn new(data_dir: impl Into<PathBuf>) -> Self {
        Self {
            data_dir: data_dir.into(),
            code_exec_tools: [
                "execute_code",
                "run_code",
                "code_execute",
                "sandbox_execute",
                "sandbox_exec",
                "run_tests",
            ]
            .iter()
            .map(|name| (*name).to_string())
            .collect(),
        }
    }
}

pub struct TrajectoryEvalRunner {
    config: EvalRunnerConfig,
    retriever: Option<Arc<dyn Retriever>>,
    suites: Mutex<BTreeMap<String, EvalSuite>>,
}

fn safe_suite_name(name: &str) -> bool {
    !name.is_empty()
        && !name.starts_with('.')
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
}

fn ratio(passed: u64, total: u64) -> f64 {
    passed as f64 / total as f64
}

fn computer_step_succeeded(report: &ComputerStepReport) -> bool {
    report.executed && report.post_satisfied && report.blocked.is_none()
}

#[derive(Default)]
struct Tally {
    tool_total: u64,
    tool_ok: u64,
    code_total: u64,
    code_ok: u64,
    computer_total: u64,
    computer_ok: u64,
    finished: u64,
    succeeded: u64,
    cost: f64,
}

impl Tally {
    fn observe_run(&mut self, records: &[TrajectoryRecord], code_tools: &BTreeSet<&str>) {
        let mut ordered: Vec<&TrajectoryRecord> = records.iter().collect();
        ordered.sort_by_key(|record| (record.sequence, record.at_ms));
        let mut finish: Option<(RunStatus, f64)> = None;
        for record in ordered {
            match &record.event {
                TrajectoryEvent::ToolCall { tool, status, .. } => {
                    if matches!(status, ToolStatus::Skipped | ToolStatus::Cancelled) {
                        continue;
                    }
                    self.tool_total += 1;
                    if matches!(status, ToolStatus::Ok | ToolStatus::Staged) {
                        self.tool_ok += 1;
                    }
                    if code_tools.contains(tool.as_str()) {
                        self.code_total += 1;
                        if *status == ToolStatus::Ok {
                            self.code_ok += 1;
                        }
                    }
                }
                TrajectoryEvent::ModelCall { parsed: false, .. } => self.tool_total += 1,
                TrajectoryEvent::ComputerStep { report } => {
                    self.computer_total += 1;
                    if computer_step_succeeded(report) {
                        self.computer_ok += 1;
                    }
                }
                TrajectoryEvent::RunFinished {
                    status, cost_usd, ..
                } => finish = Some((*status, *cost_usd)),
                _ => {}
            }
        }
        if let Some((status, cost)) = finish {
            self.finished += 1;
            if cost.is_finite() && cost > 0.0 {
                self.cost += cost;
            }
            if status == RunStatus::Succeeded {
                self.succeeded += 1;
            }
        }
    }

    fn values(&self) -> Vec<MetricValue> {
        let mut values = Vec::new();
        let mut push = |metric: EvalMetric, value: f64, samples: u64| {
            values.push(MetricValue {
                metric,
                value,
                samples,
            })
        };
        if self.tool_total > 0 {
            push(
                EvalMetric::ToolCallAccuracy,
                ratio(self.tool_ok, self.tool_total),
                self.tool_total,
            );
        }
        if self.code_total > 0 {
            push(
                EvalMetric::CodeExecPassRate,
                ratio(self.code_ok, self.code_total),
                self.code_total,
            );
        }
        if self.computer_total > 0 {
            push(
                EvalMetric::ComputerUseSuccessRate,
                ratio(self.computer_ok, self.computer_total),
                self.computer_total,
            );
        }
        if self.succeeded > 0 {
            push(
                EvalMetric::CostPerSuccess,
                self.cost / self.succeeded as f64,
                self.finished,
            );
        }
        values
    }
}

pub fn trajectory_metrics(
    runs: &[Vec<TrajectoryRecord>],
    code_tools: &[String],
) -> Vec<MetricValue> {
    let code_tools: BTreeSet<&str> = code_tools.iter().map(String::as_str).collect();
    let mut tally = Tally::default();
    for run in runs {
        tally.observe_run(run, &code_tools);
    }
    tally.values()
}

pub fn recall_at_k(relevant: &[ChunkId], retrieved: &[ChunkId], k: usize) -> HarnessResult<f64> {
    let wanted: BTreeSet<&ChunkId> = relevant.iter().collect();
    if wanted.is_empty() {
        return Err(HarnessError::invalid(
            "a rag eval case needs at least one relevant chunk",
        ));
    }
    let found = retrieved
        .iter()
        .take(k)
        .collect::<BTreeSet<_>>()
        .intersection(&wanted)
        .count();
    Ok(found as f64 / wanted.len() as f64)
}

impl TrajectoryEvalRunner {
    pub fn new(config: EvalRunnerConfig) -> Self {
        Self {
            config,
            retriever: None,
            suites: Mutex::new(BTreeMap::new()),
        }
    }

    pub fn with_retriever(mut self, retriever: Arc<dyn Retriever>) -> Self {
        self.retriever = Some(retriever);
        self
    }

    pub fn register_suite(&self, name: impl Into<String>, suite: EvalSuite) {
        self.suites
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .insert(name.into(), suite);
    }

    pub fn resolve_suite(&self, name: &str) -> HarnessResult<EvalSuite> {
        let registered = self
            .suites
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .get(name)
            .cloned();
        if let Some(suite) = registered {
            return Ok(suite);
        }
        if safe_suite_name(name) {
            let path = self
                .config
                .data_dir
                .join("eval")
                .join(format!("{name}.json"));
            if path.is_file() {
                let text = fs::read_to_string(&path).map_err(io_error)?;
                return serde_json::from_str(&text).map_err(|error| {
                    HarnessError::invalid(format!("eval suite {}: {error}", path.display()))
                });
            }
        }
        if name == ALL_RUNS_SUITE {
            return Ok(EvalSuite::default());
        }
        Err(HarnessError::not_found(format!("eval suite {name}")))
    }

    pub fn load_runs(&self, suite: &EvalSuite) -> HarnessResult<Vec<Vec<TrajectoryRecord>>> {
        if !suite.runs.is_empty() {
            return suite
                .runs
                .iter()
                .map(|run_id| {
                    let path = trajectory_path(&self.config.data_dir, run_id);
                    if !path.is_file() {
                        return Err(HarnessError::not_found(format!("trajectory for {run_id}")));
                    }
                    read_trajectory(&path)
                })
                .collect();
        }
        let dir = trajectory_dir(&self.config.data_dir);
        if !dir.is_dir() {
            return Ok(Vec::new());
        }
        let mut paths: Vec<PathBuf> = fs::read_dir(&dir)
            .map_err(io_error)?
            .filter_map(Result::ok)
            .map(|entry| entry.path())
            .filter(|path| path.extension().is_some_and(|ext| ext == "jsonl"))
            .collect();
        paths.sort();
        paths.iter().map(|path| read_trajectory(path)).collect()
    }

    async fn rag_recall(&self, suite: &EvalSuite) -> HarnessResult<Option<MetricValue>> {
        if suite.rag_cases.is_empty() {
            return Ok(None);
        }
        let k = suite.rag_k.max(1);
        let window = usize::try_from(k).unwrap_or(usize::MAX);
        let mut total = 0.0;
        for case in &suite.rag_cases {
            let retrieved = match (&case.retrieved, &self.retriever) {
                (Some(retrieved), _) => retrieved.clone(),
                (None, Some(retriever)) => retriever
                    .retrieve(RetrievalQuery::hybrid(case.query.clone(), window))
                    .await?
                    .chunks
                    .into_iter()
                    .map(|chunk| chunk.chunk_id)
                    .collect(),
                (None, None) => return Ok(None),
            };
            total += recall_at_k(&case.relevant, &retrieved, window)?;
        }
        let samples = suite.rag_cases.len() as u64;
        Ok(Some(MetricValue {
            metric: EvalMetric::RagRecallAtK { k },
            value: total / samples as f64,
            samples,
        }))
    }
}

impl EvalRunner for TrajectoryEvalRunner {
    fn run<'a>(&'a self, suite: &'a str) -> BoxFuture<'a, HarnessResult<Vec<MetricValue>>> {
        Box::pin(async move {
            let suite = self.resolve_suite(suite)?;
            let runs = self.load_runs(&suite)?;
            let mut values = Vec::new();
            if let Some(value) = self.rag_recall(&suite).await? {
                values.push(value);
            }
            values.extend(trajectory_metrics(&runs, &self.config.code_exec_tools));
            Ok(values)
        })
    }
}

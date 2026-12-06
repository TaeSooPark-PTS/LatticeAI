use serde::{Deserialize, Serialize};

use super::stats::Stat;

pub const SCHEMA: &str = "lattice.perf.v1";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PerfReport {
    pub schema: String,
    pub created_at_ms: u64,
    pub tool_version: String,
    pub hardware: lattice_sys::HardwareProfile,
    pub engine: EngineInfo,
    pub model: ModelInfo,
    pub plan_hash: String,
    pub conditions: Conditions,
    pub memory: MemoryWindow,
    pub workloads: Vec<WorkloadResult>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EngineInfo {
    pub kind: String,
    pub base_url: String,
    pub build: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub binary_sha256: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub startup_log: Option<String>,
    pub args: Vec<String>,
    pub spawned: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelInfo {
    pub id: String,
    pub file: Option<String>,
    pub digest: Option<String>,
    pub bytes: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub draft_digest: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Conditions {
    pub repetitions: u32,
    pub temperature: f32,
    pub seed: u64,
    pub max_tokens: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thinking: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_nonce: Option<String>,
    #[serde(
        default = "prompt_cache_default",
        skip_serializing_if = "is_prompt_cache_default"
    )]
    pub prompt_cache: bool,
    pub ballast_bytes: u64,
    pub notes: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct MemoryWindow {
    pub available_before: Option<u64>,
    pub available_after: Option<u64>,
    pub available_min: Option<u64>,
    pub compressed_after: Option<u64>,
    pub engine_before: Option<lattice_sys::ProcessFootprint>,
    pub engine_after: Option<lattice_sys::ProcessFootprint>,
    pub host_after: Option<lattice_sys::ProcessFootprint>,
}

impl MemoryWindow {
    pub fn observe(&mut self, facts: &lattice_sys::MemoryFacts) {
        if let Some(available) = facts.available {
            self.available_min = Some(self.available_min.map_or(available, |m| m.min(available)));
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TimingSource {
    Engine,
    Client,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StepSample {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub quality: Option<super::quality::QualityScore>,
    pub step: u32,
    pub action_parsed: Option<bool>,
    pub action_latency_ms: Option<f64>,
    pub prompt_tokens: u64,
    pub cached_tokens: Option<u64>,
    pub prefill_tokens: u64,
    pub prefill_ms: Option<f64>,
    pub ttft_ms: f64,
    pub decode_tokens: u64,
    pub decode_ms: Option<f64>,
    pub total_ms: f64,
    pub source: TimingSource,
    pub finish: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub draft_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub draft_accepted: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_sha256: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prompt_sha256: Option<String>,
}

impl StepSample {
    pub fn draft_acceptance(&self) -> Option<f64> {
        let drafted = self.draft_tokens.filter(|drafted| *drafted > 0)?;
        let accepted = self.draft_accepted?;
        (accepted <= drafted).then(|| accepted as f64 / drafted as f64)
    }

    pub fn reuse_ratio(&self) -> Option<f64> {
        let cached = self.cached_tokens?;
        (self.prompt_tokens > 0 && cached <= self.prompt_tokens)
            .then(|| cached as f64 / self.prompt_tokens as f64)
    }

    pub fn prefill_tps(&self) -> Option<f64> {
        let ms = self.prefill_ms.filter(|ms| *ms > 0.0)?;
        (self.prefill_tokens > 0).then(|| self.prefill_tokens as f64 * 1000.0 / ms)
    }

    pub fn decode_tps(&self) -> Option<f64> {
        let ms = self.decode_ms.filter(|ms| *ms > 0.0)?;
        (self.decode_tokens > 1).then(|| {
            (self.decode_tokens - u64::from(self.source == TimingSource::Client)) as f64 * 1000.0
                / ms
        })
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RunResult {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub slot: Option<super::kv::SlotRoundtrip>,
    pub repetition: u32,
    pub cold: bool,
    pub steps: Vec<StepSample>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct WorkloadSummary {
    pub ttft_ms: Option<Stat>,
    pub total_ms: Option<Stat>,
    pub prefill_tps: Option<Stat>,
    pub decode_tps: Option<Stat>,
    pub reuse_ratio: Option<Stat>,
    pub warm_ttft_ms: Option<Stat>,
    pub warm_reuse_ratio: Option<Stat>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub draft_acceptance: Option<Stat>,
}

impl WorkloadSummary {
    pub fn from_runs(runs: &[RunResult]) -> Self {
        let samples: Vec<&StepSample> = runs
            .iter()
            .filter(|run| run.error.is_none())
            .flat_map(|run| run.steps.iter())
            .collect();
        let warm: Vec<&StepSample> = runs
            .iter()
            .filter(|run| run.error.is_none())
            .flat_map(|run| run.steps.iter().filter(|step| step.step > 0))
            .collect();
        let collect = |items: &[&StepSample], pick: &dyn Fn(&StepSample) -> Option<f64>| {
            Stat::of(
                &items
                    .iter()
                    .filter_map(|step| pick(step))
                    .collect::<Vec<_>>(),
            )
        };
        Self {
            ttft_ms: collect(&samples, &|s| Some(s.ttft_ms)),
            total_ms: collect(&samples, &|s| Some(s.total_ms)),
            prefill_tps: collect(&samples, &StepSample::prefill_tps),
            decode_tps: collect(&samples, &StepSample::decode_tps),
            reuse_ratio: collect(&samples, &StepSample::reuse_ratio),
            warm_ttft_ms: collect(&warm, &|s| Some(s.ttft_ms)),
            warm_reuse_ratio: collect(&warm, &StepSample::reuse_ratio),
            draft_acceptance: collect(&samples, &StepSample::draft_acceptance),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WorkloadResult {
    pub name: String,
    pub description: String,
    pub runs: Vec<RunResult>,
    pub summary: WorkloadSummary,
}

pub fn utc_date(epoch_ms: u64) -> String {
    let days = i64::try_from(epoch_ms / 86_400_000).unwrap_or(0);
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!("{year:04}-{month:02}-{day:02}")
}

fn prompt_cache_default() -> bool {
    true
}

fn is_prompt_cache_default(enabled: &bool) -> bool {
    *enabled
}

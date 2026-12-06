use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use lattice_agent_parse::probe::{parse_choice, score_action, verdict_for, ActionScore};
use lattice_harness_api::measurement::{
    CapabilityMeasurement, CapabilitySignal, MeasurementKey, Observation,
};
use lattice_harness_api::model::{
    ChatMessage, GenerationRequest, ModelBackend, ModelCapabilityProfile, Role, SamplingParams,
};
use lattice_harness_api::{HarnessError, HarnessResult};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

pub const PROBE_CACHE_FILE: &str = "backend_profile_probe.json";
pub const HARNESS_VERSION: &str = env!("CARGO_PKG_VERSION");

const PROBE_SYSTEM: &str = concat!(
    "Reply with EXACTLY ONE JSON object and nothing else, no prose, no markdown fence.\n\n",
    "The object is: {\"thoughts\": \"<one short line>\", \"action\": \"<name>\", ",
    "\"args\": {<that action's arguments>}}\n\n",
    "Task: create the file probe.txt containing these two lines:\n",
    "hello\n",
    "she said \"hi\"\n\n",
    "Use action write_file with args.path and args.content. ",
    "Escape newlines as \\n and quotes as \\\"."
);
const PROBE_USER: &str = "Emit the write_file action for this task.";
const PROBE_TOKENS: u32 = 160;
const CHOICE_SYSTEM: &str = concat!(
    "Reply with only the number of the best action. No other words.\n",
    "1. read_file: read a file that already exists\n",
    "2. write_file: create a new file with given content\n",
    "3. list_dir: list the files in a folder\n",
    "4. finish: give the final answer\n"
);
const CHOICE_USER: &str = "Task: create the file notes.txt containing the word hello.";
const CHOICE_EXPECTED: usize = 2;
const CHOICE_OPTIONS: usize = 4;
const CHOICE_TOKENS: u32 = 8;
pub const PROBE_VERSION: &str = "2";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ProbeRecord {
    pub model_id: String,
    pub harness_version: String,
    pub reliability: f32,
    pub agent_profile: String,
    pub clean: u32,
    pub repaired: u32,
    pub failed: u32,
    #[serde(default)]
    pub choice_clean: u32,
    #[serde(default)]
    pub choice_repaired: u32,
    #[serde(default)]
    pub choice_failed: u32,
    #[serde(default)]
    pub measured_at_ms: u64,
}

impl ProbeRecord {
    pub fn measurement(&self, key: MeasurementKey) -> CapabilityMeasurement {
        let mut measurement = CapabilityMeasurement::new(key);
        let action_total = self.clean + self.repaired + self.failed;
        measurement.record(
            CapabilitySignal::ActionJson,
            Observation::new(action_total, self.clean, self.repaired, self.measured_at_ms),
        );
        let choice_total = self.choice_clean + self.choice_repaired + self.choice_failed;
        measurement.record(
            CapabilitySignal::NumberedChoice,
            Observation::new(
                choice_total,
                self.choice_clean,
                self.choice_repaired,
                self.measured_at_ms,
            ),
        );
        measurement
    }
}

pub fn score_choice(reply: &str) -> ActionScore {
    let trimmed = reply.trim();
    match parse_choice(trimmed, CHOICE_OPTIONS) {
        Some(CHOICE_EXPECTED) if trimmed.trim_end_matches('.') == "2" => ActionScore::Clean,
        Some(CHOICE_EXPECTED) => ActionScore::Repaired,
        _ => ActionScore::Failed,
    }
}

pub fn score_weight(score: ActionScore) -> f32 {
    match score {
        ActionScore::Clean => 1.0,
        ActionScore::Repaired => 0.5,
        ActionScore::Failed => 0.0,
    }
}

pub fn summarize(model_id: &str, scores: &[ActionScore]) -> ProbeRecord {
    let count = |wanted: ActionScore| {
        u32::try_from(scores.iter().filter(|score| **score == wanted).count()).unwrap_or(u32::MAX)
    };
    let reliability = if scores.is_empty() {
        0.0
    } else {
        scores.iter().copied().map(score_weight).sum::<f32>() / scores.len() as f32
    };
    let weakest = if scores.contains(&ActionScore::Failed) {
        ActionScore::Failed
    } else if scores.contains(&ActionScore::Repaired) || scores.is_empty() {
        ActionScore::Repaired
    } else {
        ActionScore::Clean
    };
    ProbeRecord {
        model_id: model_id.to_string(),
        harness_version: HARNESS_VERSION.to_string(),
        reliability,
        agent_profile: verdict_for(weakest, false).profile.name.to_string(),
        clean: count(ActionScore::Clean),
        repaired: count(ActionScore::Repaired),
        failed: count(ActionScore::Failed),
        choice_clean: 0,
        choice_repaired: 0,
        choice_failed: 0,
        measured_at_ms: 0,
    }
}

fn record_choices(record: &mut ProbeRecord, scores: &[ActionScore]) {
    let count = |wanted: ActionScore| {
        u32::try_from(scores.iter().filter(|score| **score == wanted).count()).unwrap_or(u32::MAX)
    };
    record.choice_clean = count(ActionScore::Clean);
    record.choice_repaired = count(ActionScore::Repaired);
    record.choice_failed = count(ActionScore::Failed);
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX))
        .unwrap_or(0)
}

type FlightMap = Arc<Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>>;

pub struct ProfileProber {
    cache_dir: PathBuf,
    samples: u32,
    choice_samples: u32,
    flights: FlightMap,
}

impl ProfileProber {
    pub fn new(data_dir: impl Into<PathBuf>) -> Self {
        Self {
            cache_dir: data_dir.into(),
            samples: 3,
            choice_samples: 0,
            flights: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    pub fn with_samples(mut self, samples: u32) -> Self {
        self.samples = samples.max(1);
        self
    }

    pub fn with_choice_samples(mut self, samples: u32) -> Self {
        self.choice_samples = samples;
        self
    }

    fn flight(&self, key: &str) -> HarnessResult<Arc<tokio::sync::Mutex<()>>> {
        let mut flights = self
            .flights
            .lock()
            .map_err(|_| HarnessError::internal("probe flight map poisoned"))?;
        Ok(Arc::clone(flights.entry(key.to_string()).or_default()))
    }

    pub fn choice_request(
        &self,
        profile: &ModelCapabilityProfile,
        sample: u32,
    ) -> GenerationRequest {
        let mut request = GenerationRequest::new(
            profile.model_id.clone(),
            vec![
                ChatMessage::text(Role::System, CHOICE_SYSTEM),
                ChatMessage::text(Role::User, CHOICE_USER),
            ],
        );
        request.sampling = SamplingParams {
            temperature: 0.0,
            top_p: 1.0,
            max_tokens: CHOICE_TOKENS,
            stop: Vec::new(),
            seed: Some(u64::from(sample)),
            ..SamplingParams::default()
        };
        request
    }

    pub fn cache_path(&self) -> PathBuf {
        self.cache_dir.join(PROBE_CACHE_FILE)
    }

    pub fn cache_key(model_id: &str) -> String {
        format!("{HARNESS_VERSION}|{model_id}")
    }

    fn document(&self) -> Value {
        std::fs::read_to_string(self.cache_path())
            .ok()
            .and_then(|text| serde_json::from_str::<Value>(&text).ok())
            .filter(Value::is_object)
            .unwrap_or_else(|| json!({"records": {}}))
    }

    pub fn cached(&self, model_id: &str) -> Option<ProbeRecord> {
        let entry = self
            .document()
            .get("records")?
            .get(Self::cache_key(model_id))?
            .clone();
        serde_json::from_value(entry).ok()
    }

    pub fn store(&self, record: &ProbeRecord) -> HarnessResult<()> {
        let mut document = self.document();
        if !document.get("records").is_some_and(Value::is_object) {
            document["records"] = json!({});
        }
        document["records"][Self::cache_key(&record.model_id)] = serde_json::to_value(record)
            .map_err(|error| HarnessError::internal(format!("probe record: {error}")))?;
        let text = serde_json::to_string_pretty(&document)
            .map_err(|error| HarnessError::internal(format!("probe cache: {error}")))?;
        atomic_write(&self.cache_path(), &text)
    }

    pub fn probe_request(
        &self,
        profile: &ModelCapabilityProfile,
        sample: u32,
    ) -> GenerationRequest {
        let mut request = GenerationRequest::new(
            profile.model_id.clone(),
            vec![
                ChatMessage::text(Role::System, PROBE_SYSTEM),
                ChatMessage::text(Role::User, PROBE_USER),
            ],
        );
        request.sampling = SamplingParams {
            temperature: 0.0,
            top_p: 1.0,
            max_tokens: PROBE_TOKENS,
            stop: Vec::new(),
            seed: Some(u64::from(sample)),
            ..SamplingParams::default()
        };
        request
    }

    pub async fn measure(&self, backend: &dyn ModelBackend) -> HarnessResult<ProbeRecord> {
        let profile = backend.profile();
        let model_id = profile.model_id.as_str().to_string();
        if let Some(hit) = self.cached(&model_id) {
            return Ok(hit);
        }
        let flight = self.flight(&Self::cache_key(&model_id))?;
        let _guard = flight.lock().await;
        if let Some(hit) = self.cached(&model_id) {
            return Ok(hit);
        }
        let mut scores = Vec::new();
        for sample in 0..self.samples {
            let response = backend
                .generate(self.probe_request(&profile, sample), None)
                .await?;
            scores.push(score_action(&response.text));
        }
        let mut choices = Vec::new();
        for sample in 0..self.choice_samples {
            let response = backend
                .generate(self.choice_request(&profile, sample), None)
                .await?;
            choices.push(score_choice(&response.text));
        }
        let mut record = summarize(&model_id, &scores);
        record_choices(&mut record, &choices);
        record.measured_at_ms = now_ms();
        self.store(&record)?;
        Ok(record)
    }

    pub async fn apply(&self, backend: &dyn ModelBackend) -> HarnessResult<ModelCapabilityProfile> {
        let record = self.measure(backend).await?;
        let mut profile = backend.profile();
        profile.measured_json_reliability = record.reliability;
        Ok(profile)
    }
}

fn atomic_write(path: &Path, text: &str) -> HarnessResult<()> {
    let storage = |error: std::io::Error| HarnessError::Storage {
        detail: format!("{}: {error}", path.display()),
    };
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(storage)?;
    }
    let mut temp = path.as_os_str().to_os_string();
    temp.push(".tmp");
    let temp = PathBuf::from(temp);
    std::fs::write(&temp, text).map_err(storage)?;
    std::fs::rename(&temp, path).map_err(|error| {
        let _ = std::fs::remove_file(&temp);
        storage(error)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reliability_is_the_mean_score_and_profile_follows_the_weakest_sample() {
        let record = summarize("m", &[ActionScore::Clean, ActionScore::Repaired]);
        assert!((record.reliability - 0.75).abs() < 1e-6);
        assert_eq!(record.agent_profile, "compact");
        assert_eq!(
            summarize("m", &[ActionScore::Clean]).agent_profile,
            "standard"
        );
        assert_eq!(
            summarize("m", &[ActionScore::Failed]).agent_profile,
            "guided"
        );
        assert_eq!(summarize("m", &[]).reliability, 0.0);
    }

    #[test]
    fn numbered_choices_are_scored_by_the_agent_menu_parser() {
        assert_eq!(score_choice("2"), ActionScore::Clean);
        assert_eq!(score_choice(" 2. "), ActionScore::Clean);
        assert_eq!(score_choice("2. write_file"), ActionScore::Repaired);
        assert_eq!(score_choice("1"), ActionScore::Failed);
        assert_eq!(score_choice("write the file"), ActionScore::Failed);
        assert!(CHOICE_SYSTEM.contains("2. write_file"));
    }

    #[test]
    fn records_without_choice_samples_leave_the_signal_unmeasured() {
        let mut record = summarize("m", &[ActionScore::Clean, ActionScore::Failed]);
        let key = MeasurementKey {
            artifact: "m".into(),
            backend: "mock".into(),
            template: String::new(),
            context_tokens: 0,
            probe_version: PROBE_VERSION.into(),
        };
        let measurement = record.measurement(key.clone());
        assert!(measurement
            .signals
            .contains_key(&CapabilitySignal::ActionJson));
        assert!(!measurement
            .signals
            .contains_key(&CapabilitySignal::NumberedChoice));
        record_choices(&mut record, &[ActionScore::Clean, ActionScore::Repaired]);
        let measured = record.measurement(key);
        assert_eq!(
            measured.signals[&CapabilitySignal::NumberedChoice].rate(),
            Some(0.75)
        );
        let legacy: ProbeRecord = serde_json::from_value(json!({
            "model_id": "m", "harness_version": "1", "reliability": 1.0,
            "agent_profile": "standard", "clean": 1, "repaired": 0, "failed": 0
        }))
        .expect("legacy record");
        assert_eq!(legacy.choice_clean + legacy.choice_failed, 0);
    }

    #[test]
    fn the_probe_prompt_scores_its_own_ideal_answer_as_clean() {
        let ideal = r#"{"thoughts": "write it", "action": "write_file", "args": {"path": "probe.txt", "content": "hello\nshe said \"hi\""}}"#;
        assert_eq!(score_action(ideal), ActionScore::Clean);
        assert!(PROBE_SYSTEM.contains("probe.txt"));
    }
}

use std::path::{Path, PathBuf};

use lattice_agent::kernel::probe::{score_action, verdict_for, ActionScore};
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

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ProbeRecord {
    pub model_id: String,
    pub harness_version: String,
    pub reliability: f32,
    pub agent_profile: String,
    pub clean: u32,
    pub repaired: u32,
    pub failed: u32,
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
    }
}

pub struct ProfileProber {
    cache_dir: PathBuf,
    samples: u32,
}

impl ProfileProber {
    pub fn new(data_dir: impl Into<PathBuf>) -> Self {
        Self {
            cache_dir: data_dir.into(),
            samples: 3,
        }
    }

    pub fn with_samples(mut self, samples: u32) -> Self {
        self.samples = samples.max(1);
        self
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
        };
        request
    }

    pub async fn measure(&self, backend: &dyn ModelBackend) -> HarnessResult<ProbeRecord> {
        let profile = backend.profile();
        let model_id = profile.model_id.as_str().to_string();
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
        let record = summarize(&model_id, &scores);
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
    fn the_probe_prompt_scores_its_own_ideal_answer_as_clean() {
        let ideal = r#"{"thoughts": "write it", "action": "write_file", "args": {"path": "probe.txt", "content": "hello\nshe said \"hi\""}}"#;
        assert_eq!(score_action(ideal), ActionScore::Clean);
        assert!(PROBE_SYSTEM.contains("probe.txt"));
    }
}

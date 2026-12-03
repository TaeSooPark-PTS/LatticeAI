use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

pub const RELIABLE_RATE: f32 = 0.8;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CapabilitySignal {
    ActionJson,
    NumberedChoice,
    Grounding,
    LongContext,
    KoreanInstruction,
    Abstention,
}

impl CapabilitySignal {
    pub fn label(self) -> &'static str {
        match self {
            CapabilitySignal::ActionJson => "action_json",
            CapabilitySignal::NumberedChoice => "numbered_choice",
            CapabilitySignal::Grounding => "grounding",
            CapabilitySignal::LongContext => "long_context",
            CapabilitySignal::KoreanInstruction => "korean_instruction",
            CapabilitySignal::Abstention => "abstention",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Observation {
    pub observed: u32,
    pub passed: u32,
    pub repaired: u32,
    pub measured_at_ms: u64,
    pub valid_for_ms: u64,
}

impl Observation {
    pub fn new(observed: u32, passed: u32, repaired: u32, measured_at_ms: u64) -> Self {
        Self {
            observed,
            passed: passed.min(observed),
            repaired: repaired.min(observed.saturating_sub(passed.min(observed))),
            measured_at_ms,
            valid_for_ms: 0,
        }
    }

    pub fn valid_for(mut self, valid_for_ms: u64) -> Self {
        self.valid_for_ms = valid_for_ms;
        self
    }

    pub fn rate(&self) -> Option<f32> {
        if self.observed == 0 {
            return None;
        }
        let weighted = self.passed as f32 + 0.5 * self.repaired as f32;
        Some(weighted / self.observed as f32)
    }

    pub fn fresh_at(&self, now_ms: u64) -> bool {
        self.valid_for_ms == 0 || now_ms <= self.measured_at_ms.saturating_add(self.valid_for_ms)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum Measured {
    Unmeasured,
    Stale { rate: f32 },
    Rate { rate: f32 },
}

impl Measured {
    pub fn usable_rate(self) -> Option<f32> {
        match self {
            Measured::Rate { rate } => Some(rate),
            Measured::Unmeasured | Measured::Stale { .. } => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct MeasurementKey {
    pub artifact: String,
    pub backend: String,
    pub template: String,
    pub context_tokens: u32,
    pub probe_version: String,
}

impl MeasurementKey {
    pub fn session_scoped(&self) -> bool {
        self.artifact.trim().is_empty()
    }

    pub fn cache_key(&self) -> String {
        format!(
            "{}|{}|{}|{}|{}",
            self.probe_version, self.backend, self.artifact, self.template, self.context_tokens
        )
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CapabilityMeasurement {
    pub key: MeasurementKey,
    #[serde(default)]
    pub signals: BTreeMap<CapabilitySignal, Observation>,
}

impl CapabilityMeasurement {
    pub fn new(key: MeasurementKey) -> Self {
        Self {
            key,
            signals: BTreeMap::new(),
        }
    }

    pub fn record(&mut self, signal: CapabilitySignal, observation: Observation) {
        if observation.observed > 0 {
            self.signals.insert(signal, observation);
        }
    }

    pub fn measured(&self, signal: CapabilitySignal, now_ms: u64) -> Measured {
        match self.signals.get(&signal) {
            None => Measured::Unmeasured,
            Some(observation) => match observation.rate() {
                None => Measured::Unmeasured,
                Some(rate) if observation.fresh_at(now_ms) => Measured::Rate { rate },
                Some(rate) => Measured::Stale { rate },
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key() -> MeasurementKey {
        MeasurementKey {
            artifact: "sha256:abc".into(),
            backend: "llama_cpp".into(),
            template: "chatml".into(),
            context_tokens: 8192,
            probe_version: "1".into(),
        }
    }

    #[test]
    fn a_signal_never_observed_is_unmeasured_not_zero() {
        let measurement = CapabilityMeasurement::new(key());
        assert_eq!(
            measurement.measured(CapabilitySignal::NumberedChoice, 0),
            Measured::Unmeasured
        );
        let mut empty = CapabilityMeasurement::new(key());
        empty.record(CapabilitySignal::ActionJson, Observation::new(0, 0, 0, 1));
        assert!(empty.signals.is_empty());
    }

    #[test]
    fn rates_weigh_repairs_at_half_and_expire_into_stale() {
        let mut measurement = CapabilityMeasurement::new(key());
        measurement.record(
            CapabilitySignal::ActionJson,
            Observation::new(4, 2, 2, 1_000).valid_for(500),
        );
        assert_eq!(
            measurement.measured(CapabilitySignal::ActionJson, 1_200),
            Measured::Rate { rate: 0.75 }
        );
        assert_eq!(
            measurement.measured(CapabilitySignal::ActionJson, 2_000),
            Measured::Stale { rate: 0.75 }
        );
        assert_eq!(Measured::Stale { rate: 0.75 }.usable_rate(), None);
    }

    #[test]
    fn the_cache_key_names_artifact_backend_template_and_context() {
        let key = key();
        assert_eq!(key.cache_key(), "1|llama_cpp|sha256:abc|chatml|8192");
        assert!(!key.session_scoped());
        let endpoint = MeasurementKey {
            artifact: String::new(),
            ..key
        };
        assert!(endpoint.session_scoped());
    }

    #[test]
    fn observations_clamp_impossible_counts() {
        let observation = Observation::new(2, 5, 9, 0);
        assert_eq!(observation.passed, 2);
        assert_eq!(observation.repaired, 0);
        assert_eq!(observation.rate(), Some(1.0));
    }
}

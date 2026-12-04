pub use lattice_harness_api::model::{load_recommended_sampling, parse_generation_config};
use lattice_harness_api::model::{DecisionCode, SamplingIntent, SamplingParams, TaskClass};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SamplingSource {
    CallerOverride,
    DeterministicIntent,
    MeasuredProfile,
    ModelMetadata,
    TaskDefault,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ResolvedSampling {
    pub params: SamplingParams,
    pub source: SamplingSource,
    pub decisions: Vec<DecisionCode>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EngineSamplingCaps {
    pub top_k: bool,
    pub min_p: bool,
    pub presence_penalty: bool,
    pub repeat_penalty: bool,
    pub dry: bool,
    pub seed: bool,
}

impl EngineSamplingCaps {
    pub const LLAMA_CPP: Self = Self {
        top_k: true,
        min_p: true,
        presence_penalty: true,
        repeat_penalty: true,
        dry: true,
        seed: true,
    };

    pub const MLX: Self = Self {
        top_k: true,
        min_p: true,
        presence_penalty: true,
        repeat_penalty: true,
        dry: false,
        seed: true,
    };

    pub const OLLAMA: Self = Self {
        top_k: true,
        min_p: true,
        presence_penalty: true,
        repeat_penalty: true,
        dry: false,
        seed: true,
    };

    pub const OPENAI_COMPAT: Self = Self {
        top_k: false,
        min_p: false,
        presence_penalty: true,
        repeat_penalty: false,
        dry: false,
        seed: true,
    };
}

pub struct SamplingResolver;

impl SamplingResolver {
    pub fn default_for(task: TaskClass) -> SamplingParams {
        match task {
            TaskClass::AgentAction | TaskClass::Extraction | TaskClass::Probe => SamplingParams {
                temperature: 0.1,
                top_p: 1.0,
                ..SamplingParams::default()
            },
            TaskClass::AgentPlan => SamplingParams {
                temperature: 0.6,
                top_p: 0.95,
                min_p: Some(0.05),
                ..SamplingParams::default()
            },
            TaskClass::Chat | TaskClass::GroundedAnswer => SamplingParams {
                temperature: 0.7,
                top_p: 0.9,
                min_p: Some(0.05),
                ..SamplingParams::default()
            },
            TaskClass::Code => SamplingParams {
                temperature: 0.25,
                top_p: 0.95,
                min_p: Some(0.05),
                ..SamplingParams::default()
            },
            TaskClass::Summarize => SamplingParams {
                temperature: 0.3,
                top_p: 0.9,
                ..SamplingParams::default()
            },
        }
    }

    pub fn resolve(
        task: TaskClass,
        intent: &SamplingIntent,
        measured: Option<&SamplingParams>,
        metadata_recommended: Option<&SamplingParams>,
        caps: EngineSamplingCaps,
    ) -> ResolvedSampling {
        let (mut params, source) = match intent {
            SamplingIntent::Override(custom) => (custom.clone(), SamplingSource::CallerOverride),
            SamplingIntent::Deterministic => (
                SamplingParams {
                    temperature: 0.0,
                    top_p: 1.0,
                    ..SamplingParams::default()
                },
                SamplingSource::DeterministicIntent,
            ),
            SamplingIntent::ProfileDefault => {
                if let Some(best) = measured {
                    (best.clone(), SamplingSource::MeasuredProfile)
                } else if let Some(recommended) = metadata_recommended {
                    if matches!(
                        task,
                        TaskClass::AgentAction | TaskClass::Extraction | TaskClass::Probe
                    ) {
                        (Self::default_for(task), SamplingSource::TaskDefault)
                    } else {
                        (recommended.clone(), SamplingSource::ModelMetadata)
                    }
                } else {
                    (Self::default_for(task), SamplingSource::TaskDefault)
                }
            }
        };
        let mut decisions = Vec::new();
        let mut dropped = false;
        if !caps.top_k && params.top_k.take().is_some() {
            dropped = true;
        }
        if !caps.min_p && params.min_p.take().is_some() {
            dropped = true;
        }
        if !caps.presence_penalty && params.presence_penalty.take().is_some() {
            dropped = true;
        }
        if !caps.repeat_penalty && params.repeat_penalty.take().is_some() {
            dropped = true;
        }
        if !caps.dry && params.dry.take().is_some() {
            dropped = true;
        }
        if !caps.seed && params.seed.take().is_some() {
            dropped = true;
        }
        if dropped {
            decisions.push(DecisionCode::SamplingParamDropped);
        }
        ResolvedSampling {
            params,
            source,
            decisions,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lattice_harness_api::model::DryParams;

    #[test]
    fn precedence_follows_override_then_measured_then_metadata_then_default() {
        let meta = SamplingParams {
            temperature: 0.65,
            top_p: 0.92,
            top_k: Some(40),
            min_p: Some(0.04),
            ..SamplingParams::default()
        };
        let measured = SamplingParams {
            temperature: 0.55,
            top_p: 0.88,
            ..SamplingParams::default()
        };
        let custom = SamplingParams {
            temperature: 0.9,
            dry: Some(DryParams {
                multiplier: 0.8,
                base: 1.75,
                allowed_length: 2,
                penalty_last_n: Some(256),
            }),
            ..SamplingParams::default()
        };

        let r1 = SamplingResolver::resolve(
            TaskClass::Chat,
            &SamplingIntent::Override(custom),
            Some(&measured),
            Some(&meta),
            EngineSamplingCaps::MLX,
        );
        assert_eq!(r1.source, SamplingSource::CallerOverride);
        assert!(r1.params.dry.is_none());
        assert_eq!(r1.decisions, vec![DecisionCode::SamplingParamDropped]);

        let r2 = SamplingResolver::resolve(
            TaskClass::Chat,
            &SamplingIntent::ProfileDefault,
            Some(&measured),
            Some(&meta),
            EngineSamplingCaps::LLAMA_CPP,
        );
        assert_eq!(r2.source, SamplingSource::MeasuredProfile);
        assert!((r2.params.temperature - 0.55).abs() < 1e-5);

        let r3 = SamplingResolver::resolve(
            TaskClass::Chat,
            &SamplingIntent::ProfileDefault,
            None,
            Some(&meta),
            EngineSamplingCaps::LLAMA_CPP,
        );
        assert_eq!(r3.source, SamplingSource::ModelMetadata);
        assert_eq!(r3.params.top_k, Some(40));

        let r4 = SamplingResolver::resolve(
            TaskClass::AgentAction,
            &SamplingIntent::ProfileDefault,
            None,
            Some(&meta),
            EngineSamplingCaps::LLAMA_CPP,
        );
        assert_eq!(r4.source, SamplingSource::TaskDefault);
        assert!(r4.params.temperature <= 0.2);
    }

    #[test]
    fn parses_generation_config_json() {
        let parsed = parse_generation_config(
            r#"{"temperature": 0.6, "top_p": 0.95, "top_k": 20, "min_p": 0.05, "repetition_penalty": 1.1, "presence_penalty": 0.2}"#,
        )
        .expect("parse");
        assert!((parsed.temperature - 0.6).abs() < 1e-5);
        assert!((parsed.top_p - 0.95).abs() < 1e-5);
        assert_eq!(parsed.top_k, Some(20));
        assert_eq!(parsed.min_p, Some(0.05));
        assert_eq!(parsed.repeat_penalty.map(|r| r.penalty), Some(1.1));
        assert_eq!(parsed.presence_penalty, Some(0.2));
    }
}

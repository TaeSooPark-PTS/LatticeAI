use std::collections::HashMap;

use lattice_harness_api::model::{GenerationRequest, ModelBackend};
use lattice_harness_api::HarnessResult;

#[derive(Debug, Clone, PartialEq)]
pub enum VerificationOutcome {
    Pass { score: f32 },
    Fail { reason: String },
}

pub trait CandidateVerifier: Send + Sync {
    fn verify(&self, candidate: &str) -> VerificationOutcome;
}

#[derive(Debug, Clone, PartialEq)]
pub enum ComputeVerdict {
    Verified {
        text: String,
        score: f32,
        attempts: usize,
        passed_attempts: usize,
    },
    NeedsReview {
        attempts: usize,
        reasons: Vec<String>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ComputePolicy {
    pub difficulty_threshold: f32,
    pub capability_floor: f32,
    pub max_samples: usize,
    pub min_majority_ratio: f32,
}

impl Default for ComputePolicy {
    fn default() -> Self {
        Self {
            difficulty_threshold: 0.65,
            capability_floor: 0.75,
            max_samples: 4,
            min_majority_ratio: 0.5,
        }
    }
}

pub struct ComputeController {
    policy: ComputePolicy,
}

impl ComputeController {
    pub fn new(policy: ComputePolicy) -> Self {
        Self { policy }
    }

    pub fn should_scale(
        &self,
        difficulty: f32,
        area_capability: f32,
        deadline_allows: bool,
    ) -> bool {
        deadline_allows
            && difficulty >= self.policy.difficulty_threshold
            && area_capability < self.policy.capability_floor
    }

    pub async fn best_of_n(
        &self,
        backend: &dyn ModelBackend,
        base_request: GenerationRequest,
        samples: usize,
        verifier: &dyn CandidateVerifier,
    ) -> HarnessResult<ComputeVerdict> {
        let n = samples.clamp(1, self.policy.max_samples.max(1));
        let mut best: Option<(f32, String)> = None;
        let mut passed_attempts = 0usize;
        let mut reasons = Vec::new();
        let mut shared = lattice_harness_api::model_kv::SharedPrompt::default();
        for idx in 0..n {
            let mut req = base_request.clone();
            req.sampling.seed = Some(req.sampling.seed.unwrap_or(100).saturating_add(idx as u64));
            let mut attempt = lattice_harness_api::model_kv::KvAttempt::new(Some(&mut shared));
            let resp = backend.generate_kv(req, &mut attempt).await?;
            match verifier.verify(&resp.text) {
                VerificationOutcome::Pass { score } => {
                    passed_attempts += 1;
                    if best
                        .as_ref()
                        .is_none_or(|(best_score, _)| score > *best_score)
                    {
                        best = Some((score, resp.text));
                    }
                }
                VerificationOutcome::Fail { reason } => reasons.push(reason),
            }
        }
        match best {
            Some((score, text)) => Ok(ComputeVerdict::Verified {
                text,
                score,
                attempts: n,
                passed_attempts,
            }),
            None => Ok(ComputeVerdict::NeedsReview {
                attempts: n,
                reasons,
            }),
        }
    }

    pub async fn self_consistency(
        &self,
        backend: &dyn ModelBackend,
        base_request: GenerationRequest,
        samples: usize,
    ) -> HarnessResult<ComputeVerdict> {
        let n = samples.clamp(1, self.policy.max_samples.max(1));
        let mut counts: HashMap<String, (usize, String)> = HashMap::new();
        let mut shared = lattice_harness_api::model_kv::SharedPrompt::default();
        for idx in 0..n {
            let mut req = base_request.clone();
            req.sampling.seed = Some(req.sampling.seed.unwrap_or(200).saturating_add(idx as u64));
            let mut attempt = lattice_harness_api::model_kv::KvAttempt::new(Some(&mut shared));
            let resp = backend.generate_kv(req, &mut attempt).await?;
            let normalized = resp.text.trim().to_ascii_lowercase();
            if normalized.is_empty() {
                continue;
            }
            let entry = counts
                .entry(normalized)
                .or_insert_with(|| (0, resp.text.trim().to_string()));
            entry.0 += 1;
        }
        let winner = counts.into_values().max_by_key(|(count, _)| *count);
        match winner {
            Some((votes, text)) if (votes as f32 / n as f32) >= self.policy.min_majority_ratio => {
                Ok(ComputeVerdict::Verified {
                    text,
                    score: votes as f32 / n as f32,
                    attempts: n,
                    passed_attempts: votes,
                })
            }
            _ => Ok(ComputeVerdict::NeedsReview {
                attempts: n,
                reasons: vec!["no_majority_consensus".into()],
            }),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mock::{mock_profile, ScriptedBackend};
    use lattice_harness_api::model::{ChatMessage, ModelTier, Role};

    struct JsonVerifier;

    impl CandidateVerifier for JsonVerifier {
        fn verify(&self, candidate: &str) -> VerificationOutcome {
            match serde_json::from_str::<serde_json::Value>(candidate) {
                Ok(v) if v.get("ok").and_then(|b| b.as_bool()) == Some(true) => {
                    VerificationOutcome::Pass { score: 1.0 }
                }
                _ => VerificationOutcome::Fail {
                    reason: "invalid json".into(),
                },
            }
        }
    }

    #[tokio::test]
    async fn best_of_n_picks_verified_candidate_and_fails_closed_when_all_fail() {
        let controller = ComputeController::new(ComputePolicy::default());
        assert!(controller.should_scale(0.8, 0.5, true));
        assert!(!controller.should_scale(0.8, 0.9, true));

        let profile = mock_profile("small-model", ModelTier::Slm);
        let backend = ScriptedBackend::new(profile.clone());
        backend.push_text("not json");
        backend.push_text("{\"ok\": true}");
        backend.push_text("still broken");

        let req = GenerationRequest::new(
            profile.model_id.clone(),
            vec![ChatMessage::text(Role::User, "emit json")],
        );
        let verdict = controller
            .best_of_n(&backend, req.clone(), 3, &JsonVerifier)
            .await
            .expect("best_of_n");
        assert!(matches!(
            verdict,
            ComputeVerdict::Verified {
                passed_attempts: 1,
                ..
            }
        ));

        let failing_backend = ScriptedBackend::new(profile);
        failing_backend.push_text("bad1");
        failing_backend.push_text("bad2");
        let closed = controller
            .best_of_n(&failing_backend, req, 2, &JsonVerifier)
            .await
            .expect("closed");
        assert!(matches!(
            closed,
            ComputeVerdict::NeedsReview { attempts: 2, .. }
        ));
    }

    #[tokio::test]
    async fn self_consistency_requires_majority_or_returns_needs_review() {
        let controller = ComputeController::new(ComputePolicy::default());
        let profile = mock_profile("small-model", ModelTier::Slm);
        let backend = ScriptedBackend::new(profile.clone());
        backend.push_text("42");
        backend.push_text("41");
        backend.push_text("42");

        let req =
            GenerationRequest::new(profile.model_id, vec![ChatMessage::text(Role::User, "6*7")]);
        let verdict = controller
            .self_consistency(&backend, req, 3)
            .await
            .expect("sc");
        assert!(matches!(
            verdict,
            ComputeVerdict::Verified { ref text, passed_attempts: 2, .. } if text == "42"
        ));
    }
}

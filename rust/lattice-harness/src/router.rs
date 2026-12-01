use std::cmp::Ordering;
use std::sync::Arc;

use lattice_harness_api::ids::ModelId;
use lattice_harness_api::model::{
    Difficulty, ModelBackend, ModelCapabilityProfile, ModelRouter, ModelTier, RoutingDecision,
    RoutingRequest,
};
use lattice_harness_api::{HarnessError, HarnessResult};

use crate::strategy::select_mode;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RouterConfig {
    pub slm_max_difficulty: f32,
    pub mid_max_difficulty: f32,
    pub escalate_after_failures: u32,
    pub prefer_local: bool,
    pub min_headroom_tokens: u32,
}

impl Default for RouterConfig {
    fn default() -> Self {
        Self {
            slm_max_difficulty: 0.35,
            mid_max_difficulty: 0.70,
            escalate_after_failures: 2,
            prefer_local: true,
            min_headroom_tokens: 1024,
        }
    }
}

pub fn target_tier(config: &RouterConfig, difficulty: f32, prior_failures: u32) -> ModelTier {
    let base = if difficulty <= config.slm_max_difficulty {
        0
    } else if difficulty <= config.mid_max_difficulty {
        1
    } else {
        2
    };
    let bump = prior_failures
        .checked_div(config.escalate_after_failures)
        .unwrap_or(0);
    match (base + bump).min(2) {
        0 => ModelTier::Slm,
        1 => ModelTier::Mid,
        _ => ModelTier::Frontier,
    }
}

pub fn estimate_difficulty(task: &str, tool_count: usize, context_tokens: u32) -> Difficulty {
    const MULTI_STEP: [&str; 8] = [
        "then",
        "after that",
        "step",
        "refactor",
        "migrate",
        "implement",
        "debug",
        "design",
    ];
    const CODE: [&str; 6] = ["fn ", "def ", "class ", "stack trace", "error", "compile"];
    let lower = task.to_lowercase();
    let mut score = 0.10f32;
    let mut signals: Vec<String> = Vec::new();
    let words = task.split_whitespace().count();
    if words > 60 {
        score += 0.20;
        signals.push("long_task".to_string());
    } else if words > 20 {
        score += 0.10;
        signals.push("medium_task".to_string());
    }
    let multi = MULTI_STEP
        .iter()
        .filter(|keyword| lower.contains(**keyword))
        .count();
    if multi > 0 {
        score += 0.10 * multi.min(3) as f32;
        signals.push("multi_step".to_string());
    }
    if CODE.iter().any(|keyword| lower.contains(*keyword)) {
        score += 0.15;
        signals.push("code".to_string());
    }
    if tool_count > 8 {
        score += 0.10;
        signals.push("many_tools".to_string());
    }
    if context_tokens > 8000 {
        score += 0.15;
        signals.push("large_context".to_string());
    }
    Difficulty {
        score: score.min(1.0),
        signals,
    }
}

fn tier_distance(profile: &ModelCapabilityProfile, target: i32) -> i32 {
    let rank = profile.tier.rank();
    if rank >= target {
        rank - target
    } else {
        10 + (target - rank)
    }
}

fn locality_rank(profile: &ModelCapabilityProfile, prefer_local: bool) -> u8 {
    if prefer_local && profile.is_local() {
        0
    } else {
        1
    }
}

pub struct CascadeRouter {
    config: RouterConfig,
    lanes: Vec<(ModelCapabilityProfile, Arc<dyn ModelBackend>)>,
}

impl CascadeRouter {
    pub fn new(config: RouterConfig) -> Self {
        Self {
            config,
            lanes: Vec::new(),
        }
    }

    pub fn register(&mut self, backend: Arc<dyn ModelBackend>) {
        let profile = backend.profile();
        self.lanes
            .retain(|(existing, _)| existing.model_id != profile.model_id);
        self.lanes.push((profile, backend));
    }

    pub fn with_backend(mut self, backend: Arc<dyn ModelBackend>) -> Self {
        self.register(backend);
        self
    }

    pub fn profiles(&self) -> Vec<ModelCapabilityProfile> {
        self.lanes
            .iter()
            .map(|(profile, _)| profile.clone())
            .collect()
    }
}

impl ModelRouter for CascadeRouter {
    fn route(&self, request: &RoutingRequest) -> HarnessResult<RoutingDecision> {
        let target = target_tier(
            &self.config,
            request.difficulty.score,
            request.prior_failures,
        )
        .rank();
        let needed = request
            .estimated_input_tokens
            .saturating_add(self.config.min_headroom_tokens);
        let cloud_allowed = request.allow_cloud && !request.sensitive;
        let mut candidates: Vec<&ModelCapabilityProfile> = self
            .lanes
            .iter()
            .map(|(profile, _)| profile)
            .filter(|profile| !request.excluded.contains(&profile.model_id))
            .filter(|profile| profile.is_local() || cloud_allowed)
            .filter(|profile| !request.needs_vision || profile.vision)
            .filter(|profile| profile.context_window >= needed)
            .collect();
        if candidates.is_empty() {
            return Err(HarnessError::not_found(
                "no eligible model for this request",
            ));
        }
        let prefer_local = self.config.prefer_local;
        candidates.sort_by(|left, right| {
            tier_distance(left, target)
                .cmp(&tier_distance(right, target))
                .then_with(|| {
                    locality_rank(left, prefer_local).cmp(&locality_rank(right, prefer_local))
                })
                .then_with(|| {
                    left.cost_per_mtok_in
                        .partial_cmp(&right.cost_per_mtok_in)
                        .unwrap_or(Ordering::Equal)
                })
                .then_with(|| left.model_id.cmp(&right.model_id))
        });
        let chosen = candidates[0];
        Ok(RoutingDecision {
            model: chosen.model_id.clone(),
            mode: select_mode(chosen),
            tier: chosen.tier,
            reason: format!(
                "difficulty {:.2}, prior failures {}, target tier rank {target}",
                request.difficulty.score, request.prior_failures
            ),
        })
    }

    fn backend(&self, model: &ModelId) -> Option<Arc<dyn ModelBackend>> {
        self.lanes
            .iter()
            .find(|(profile, _)| &profile.model_id == model)
            .map(|(_, backend)| Arc::clone(backend))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mock::{mock_profile, ScriptedBackend};
    use lattice_harness_api::model::{ModelLocality, TaskKind};

    fn request(score: f32) -> RoutingRequest {
        RoutingRequest {
            task_kind: TaskKind::Execute,
            difficulty: Difficulty {
                score,
                signals: Vec::new(),
            },
            needs_tools: true,
            needs_vision: false,
            estimated_input_tokens: 500,
            prior_failures: 0,
            allow_cloud: true,
            sensitive: false,
            excluded: Vec::new(),
        }
    }

    fn router() -> CascadeRouter {
        let mut frontier = mock_profile("frontier", ModelTier::Frontier);
        frontier.locality = ModelLocality::Cloud;
        frontier.context_window = 200_000;
        frontier.cost_per_mtok_in = 3.0;
        CascadeRouter::new(RouterConfig::default())
            .with_backend(Arc::new(ScriptedBackend::new(mock_profile(
                "slm",
                ModelTier::Slm,
            ))))
            .with_backend(Arc::new(ScriptedBackend::new(mock_profile(
                "mid",
                ModelTier::Mid,
            ))))
            .with_backend(Arc::new(ScriptedBackend::new(frontier)))
    }

    #[test]
    fn difficulty_picks_the_tier() {
        let router = router();
        assert_eq!(
            router.route(&request(0.1)).expect("slm").model.as_str(),
            "slm"
        );
        assert_eq!(
            router.route(&request(0.5)).expect("mid").model.as_str(),
            "mid"
        );
        assert_eq!(
            router
                .route(&request(0.9))
                .expect("frontier")
                .model
                .as_str(),
            "frontier"
        );
    }

    #[test]
    fn failures_and_exclusions_escalate() {
        let router = router();
        let mut escalated = request(0.1);
        escalated.prior_failures = 2;
        assert_eq!(router.route(&escalated).expect("mid").model.as_str(), "mid");
        escalated.excluded.push(ModelId::new("mid"));
        assert_eq!(
            router.route(&escalated).expect("frontier").model.as_str(),
            "frontier"
        );
    }

    #[test]
    fn sensitive_requests_never_leave_the_machine() {
        let router = router();
        let mut sensitive = request(0.95);
        sensitive.sensitive = true;
        assert_eq!(
            router.route(&sensitive).expect("local").model.as_str(),
            "mid"
        );
        sensitive.excluded = vec![ModelId::new("mid"), ModelId::new("slm")];
        assert!(router.route(&sensitive).is_err());
    }

    #[test]
    fn the_context_window_filters_candidates() {
        let router = router();
        let mut large = request(0.1);
        large.estimated_input_tokens = 50_000;
        assert_eq!(
            router.route(&large).expect("frontier").model.as_str(),
            "frontier"
        );
    }
}

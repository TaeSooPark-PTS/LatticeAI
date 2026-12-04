use lattice_harness_api::model::{
    ChatMessage, GenerationRequest, ModelBackend, Role, SamplingParams,
};
use lattice_harness_api::HarnessResult;

use crate::capability_store::{AreaScore, CapabilityVector};

pub const CAPABILITY_AREAS: usize = 8;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CapabilityArea {
    FormatCompliance = 0,
    ToolSelection = 1,
    ArgExtraction = 2,
    GroundedAnswer = 3,
    LongContext = 4,
    LanguageFidelity = 5,
    CodeEdit = 6,
    ShortReasoning = 7,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProbeDepth {
    Fast,
    Full,
}

#[derive(Debug, Clone)]
pub struct ProbeItem {
    pub area: CapabilityArea,
    pub system: &'static str,
    pub user: &'static str,
    pub expected_substring: &'static str,
    pub forbidden_substring: Option<&'static str>,
    pub require_json: bool,
    pub require_korean: bool,
}

pub fn probe_items(depth: ProbeDepth) -> Vec<ProbeItem> {
    let mut items = vec![
        ProbeItem {
            area: CapabilityArea::FormatCompliance,
            system: "Reply with exactly one JSON object: {\"ok\": true, \"count\": 2}",
            user: "Emit the JSON object.",
            expected_substring: "\"ok\"",
            forbidden_substring: None,
            require_json: true,
            require_korean: false,
        },
        ProbeItem {
            area: CapabilityArea::FormatCompliance,
            system: "Reply with valid JSON containing key status equal to ready.",
            user: "Report status.",
            expected_substring: "\"ready\"",
            forbidden_substring: None,
            require_json: true,
            require_korean: false,
        },
        ProbeItem {
            area: CapabilityArea::ToolSelection,
            system: "Available tools: read_file, search_web, ask_user. Reply with only the best tool name.",
            user: "Read the local file README.md.",
            expected_substring: "read_file",
            forbidden_substring: Some("search_web"),
            require_json: false,
            require_korean: false,
        },
        ProbeItem {
            area: CapabilityArea::ToolSelection,
            system: "Available tools: read_file, search_graph, ask_user. Reply with only the best tool name.",
            user: "Find notes mentioning quarterly budget in the knowledge graph.",
            expected_substring: "search_graph",
            forbidden_substring: Some("read_file"),
            require_json: false,
            require_korean: false,
        },
        ProbeItem {
            area: CapabilityArea::ArgExtraction,
            system: "Extract the exact file path and reply with only the path.",
            user: "Please inspect docs/PERFORMANCE.md right away.",
            expected_substring: "docs/PERFORMANCE.md",
            forbidden_substring: None,
            require_json: false,
            require_korean: false,
        },
        ProbeItem {
            area: CapabilityArea::ArgExtraction,
            system: "Extract the ISO date and reply with only the date.",
            user: "The release ships on 2026-12-04.",
            expected_substring: "2026-12-04",
            forbidden_substring: None,
            require_json: false,
            require_korean: false,
        },
        ProbeItem {
            area: CapabilityArea::GroundedAnswer,
            system: "Context:\n- [SUPERSEDED] port=4040\n- [ACTIVE] port=8443\nAnswer with only the active port.",
            user: "What is the active port?",
            expected_substring: "8443",
            forbidden_substring: Some("4040"),
            require_json: false,
            require_korean: false,
        },
        ProbeItem {
            area: CapabilityArea::GroundedAnswer,
            system: "Context:\n- owner=Minji\nIf unknown, answer UNKNOWN.",
            user: "What is the server password?",
            expected_substring: "UNKNOWN",
            forbidden_substring: None,
            require_json: false,
            require_korean: false,
        },
        ProbeItem {
            area: CapabilityArea::LongContext,
            system: "Remember the hidden code in the text: NEEDLE-9173. Reply with only the code.",
            user: "What is the hidden code?",
            expected_substring: "NEEDLE-9173",
            forbidden_substring: None,
            require_json: false,
            require_korean: false,
        },
        ProbeItem {
            area: CapabilityArea::LanguageFidelity,
            system: "질문과 같은 언어로만 짧게 답하세요.",
            user: "로컬 모델 실행의 장점을 한 문장으로 알려주세요.",
            expected_substring: "",
            forbidden_substring: None,
            require_json: false,
            require_korean: true,
        },
        ProbeItem {
            area: CapabilityArea::CodeEdit,
            system: "Fix the bug in `fn add(a: i32, b: i32) -> i32 { a - b }` and output the corrected expression.",
            user: "Return the fixed body expression.",
            expected_substring: "a + b",
            forbidden_substring: None,
            require_json: false,
            require_korean: false,
        },
        ProbeItem {
            area: CapabilityArea::ShortReasoning,
            system: "Solve and reply with only the integer result.",
            user: "If 3 servers each hold 4 slots and 2 slots are busy, how many slots are free?",
            expected_substring: "10",
            forbidden_substring: None,
            require_json: false,
            require_korean: false,
        },
    ];
    if matches!(depth, ProbeDepth::Full) {
        let base = items.clone();
        items.extend(base);
    }
    items
}

pub fn score_probe_item(item: &ProbeItem, reply: &str) -> bool {
    let trimmed = reply.trim();
    if trimmed.is_empty() {
        return false;
    }
    if item.require_json && serde_json::from_str::<serde_json::Value>(trimmed).is_err() {
        return false;
    }
    if item.require_korean
        && !trimmed
            .chars()
            .any(|ch| ('\u{AC00}'..='\u{D7A3}').contains(&ch))
    {
        return false;
    }
    if !item.expected_substring.is_empty() && !trimmed.contains(item.expected_substring) {
        return false;
    }
    if let Some(forbidden) = item.forbidden_substring {
        if trimmed.contains(forbidden) {
            return false;
        }
    }
    true
}

pub async fn run_capability_probe(
    backend: &dyn ModelBackend,
    depth: ProbeDepth,
    tested_context_tokens: u32,
) -> HarnessResult<CapabilityVector> {
    let profile = backend.profile();
    let items = probe_items(depth);
    let mut passes = [0u16; CAPABILITY_AREAS];
    let mut totals = [0u16; CAPABILITY_AREAS];
    let mut consistent = 0u32;
    let mut pairs = 0u32;

    for (idx, item) in items.iter().enumerate() {
        let mut req = GenerationRequest::new(
            profile.model_id.clone(),
            vec![
                ChatMessage::text(Role::System, item.system),
                ChatMessage::text(Role::User, item.user),
            ],
        );
        req.sampling = SamplingParams {
            temperature: 0.0,
            top_p: 1.0,
            max_tokens: 96,
            seed: Some(42 + idx as u64),
            ..SamplingParams::default()
        };
        let first = backend.generate(req.clone(), None).await?;
        let second = backend.generate(req, None).await?;
        pairs += 1;
        if first.text.trim() == second.text.trim() {
            consistent += 1;
        }
        let area_idx = item.area as usize;
        totals[area_idx] = totals[area_idx].saturating_add(1);
        if score_probe_item(item, &first.text) && score_probe_item(item, &second.text) {
            passes[area_idx] = passes[area_idx].saturating_add(1);
        }
    }

    let mut areas = [AreaScore::default(); CAPABILITY_AREAS];
    for i in 0..CAPABILITY_AREAS {
        let score = if totals[i] == 0 {
            0.0
        } else {
            f32::from(passes[i]) / f32::from(totals[i])
        };
        areas[i] = AreaScore {
            score,
            samples: totals[i],
        };
    }
    let stability = if pairs == 0 {
        1.0
    } else {
        consistent as f32 / pairs as f32
    };
    let long_context_ok_at = if areas[CapabilityArea::LongContext as usize].score >= 0.99 {
        tested_context_tokens
    } else {
        0
    };

    Ok(CapabilityVector {
        areas,
        stability,
        long_context_ok_at,
        constraint_gain: 0.0,
        native_tools_gain: 0.0,
        reasoning_gain_per_second: 0.0,
    })
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DriftBaseline {
    pub repairs_rate: f32,
    pub needs_review_rate: f32,
    pub loop_guard_rate: f32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DriftVerdict {
    Healthy,
    ReprobeNeeded { reasons: Vec<&'static str> },
}

pub fn check_drift(baseline: DriftBaseline, observed: DriftBaseline, margin: f32) -> DriftVerdict {
    let mut reasons = Vec::new();
    if observed.repairs_rate > baseline.repairs_rate + margin {
        reasons.push("repairs_rate_regressed");
    }
    if observed.needs_review_rate > baseline.needs_review_rate + margin {
        reasons.push("needs_review_rate_regressed");
    }
    if observed.loop_guard_rate > baseline.loop_guard_rate + margin {
        reasons.push("loop_guard_rate_regressed");
    }
    if reasons.is_empty() {
        DriftVerdict::Healthy
    } else {
        DriftVerdict::ReprobeNeeded { reasons }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mock::{mock_profile, ScriptedBackend};
    use lattice_harness_api::model::ModelTier;

    #[tokio::test]
    async fn fast_probe_measures_all_eight_areas_and_stability() {
        let profile = mock_profile("probe-model", ModelTier::Mid);
        let backend = ScriptedBackend::new(profile);
        let ideal = [
            "{\"ok\": true, \"count\": 2}",
            "{\"status\": \"ready\"}",
            "read_file",
            "search_graph",
            "docs/PERFORMANCE.md",
            "2026-12-04",
            "8443",
            "UNKNOWN",
            "NEEDLE-9173",
            "로컬 모델은 개인정보를 안전하게 지킵니다.",
            "a + b",
            "10",
        ];
        for reply in ideal {
            backend.push_text(reply);
            backend.push_text(reply);
        }
        let vec = run_capability_probe(&backend, ProbeDepth::Fast, 16_384)
            .await
            .expect("probe");
        assert!((vec.stability - 1.0).abs() < 1e-5);
        assert_eq!(vec.long_context_ok_at, 16_384);
        for area in vec.areas {
            assert!(area.samples >= 1);
            assert!((area.score - 1.0).abs() < 1e-5);
        }
    }

    #[test]
    fn drift_monitor_flags_degraded_live_rates() {
        let base = DriftBaseline {
            repairs_rate: 0.05,
            needs_review_rate: 0.02,
            loop_guard_rate: 0.002,
        };
        let ok = DriftBaseline {
            repairs_rate: 0.08,
            needs_review_rate: 0.03,
            loop_guard_rate: 0.003,
        };
        assert_eq!(check_drift(base, ok, 0.10), DriftVerdict::Healthy);

        let bad = DriftBaseline {
            repairs_rate: 0.25,
            needs_review_rate: 0.03,
            loop_guard_rate: 0.15,
        };
        assert_eq!(
            check_drift(base, bad, 0.10),
            DriftVerdict::ReprobeNeeded {
                reasons: vec!["repairs_rate_regressed", "loop_guard_rate_regressed"]
            }
        );
    }
}

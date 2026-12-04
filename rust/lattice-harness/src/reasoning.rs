use lattice_harness_api::model::{
    DecisionCode, GenerationRequest, ModelBackend, ReasoningControl, TaskClass,
};
use lattice_harness_api::HarnessResult;

const MAX_TRACE_BYTES: usize = 4096;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ThinkingDelimiters {
    pub open: String,
    pub close: String,
    pub supports_enable_thinking_var: bool,
    pub supports_reasoning_effort_var: bool,
}

impl Default for ThinkingDelimiters {
    fn default() -> Self {
        Self {
            open: "<think>".into(),
            close: "</think>".into(),
            supports_enable_thinking_var: false,
            supports_reasoning_effort_var: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BudgetForcedResult {
    pub answer: String,
    pub think_trace: String,
    pub forced_close: bool,
    pub decisions: Vec<DecisionCode>,
}

pub struct ReasoningPlanner;

impl ReasoningPlanner {
    pub fn detect_from_template(template: &str) -> Option<ThinkingDelimiters> {
        let supports_enable_thinking_var = template.contains("enable_thinking");
        let supports_reasoning_effort_var = template.contains("reasoning_effort");
        for (open, close) in [
            ("<think>", "</think>"),
            ("<thinking>", "</thinking>"),
            ("<reasoning>", "</reasoning>"),
            ("<|channel|>analysis", "<|channel|>final"),
        ] {
            if template.contains(open) || template.contains(close) {
                return Some(ThinkingDelimiters {
                    open: open.into(),
                    close: close.into(),
                    supports_enable_thinking_var,
                    supports_reasoning_effort_var,
                });
            }
        }
        if supports_enable_thinking_var || supports_reasoning_effort_var {
            return Some(ThinkingDelimiters {
                supports_enable_thinking_var,
                supports_reasoning_effort_var,
                ..ThinkingDelimiters::default()
            });
        }
        None
    }

    pub fn policy_for(task: TaskClass, deep_think_enabled: bool) -> ReasoningControl {
        match task {
            TaskClass::AgentAction | TaskClass::Extraction | TaskClass::Probe => {
                ReasoningControl::Off
            }
            TaskClass::AgentPlan => ReasoningControl::Budget {
                max_think_tokens: 1536,
            },
            TaskClass::GroundedAnswer => ReasoningControl::Budget {
                max_think_tokens: 512,
            },
            TaskClass::Chat => {
                if deep_think_enabled {
                    ReasoningControl::Auto
                } else {
                    ReasoningControl::Off
                }
            }
            TaskClass::Code => ReasoningControl::Budget {
                max_think_tokens: 512,
            },
            TaskClass::Summarize => ReasoningControl::Off,
        }
    }

    pub fn split_thinking(text: &str, delimiters: &ThinkingDelimiters) -> (String, String) {
        if let Some(end_idx) = text.find(&delimiters.close) {
            let think_raw = &text[..end_idx];
            let think = think_raw
                .strip_prefix(&delimiters.open)
                .unwrap_or(think_raw)
                .trim();
            let answer = text[end_idx + delimiters.close.len()..].trim();
            (truncate_utf8(think, MAX_TRACE_BYTES), answer.to_string())
        } else {
            (String::new(), text.trim().to_string())
        }
    }

    pub async fn execute_budget_forced(
        backend: &dyn ModelBackend,
        base_request: GenerationRequest,
        delimiters: &ThinkingDelimiters,
        max_think_tokens: u32,
    ) -> HarnessResult<BudgetForcedResult> {
        let mut phase_a = base_request.clone();
        phase_a.sampling.max_tokens = max_think_tokens.max(1);
        if !phase_a.sampling.stop.contains(&delimiters.close) {
            phase_a.sampling.stop.push(delimiters.close.clone());
        }
        let resp_a = backend.generate(phase_a, None).await?;
        let mut decisions = Vec::new();
        let closed_naturally = resp_a.text.contains(&delimiters.close);
        let forced_close = !closed_naturally;
        if forced_close {
            decisions.push(DecisionCode::ThinkBudgetForced);
        }
        let combined_prefix = if closed_naturally {
            format!("{}\n", resp_a.text)
        } else {
            format!("{}{}\n", resp_a.text, delimiters.close)
        };
        let mut phase_b = base_request;
        phase_b.prefill = format!("{}{}", phase_b.prefill, combined_prefix);
        let resp_b = backend.generate(phase_b, None).await?;
        let (think_trace, _) = Self::split_thinking(&combined_prefix, delimiters);
        let answer = resp_b
            .text
            .strip_prefix(&combined_prefix)
            .unwrap_or(&resp_b.text)
            .trim()
            .to_string();
        Ok(BudgetForcedResult {
            answer,
            think_trace,
            forced_close,
            decisions,
        })
    }
}

fn truncate_utf8(text: &str, max_bytes: usize) -> String {
    if text.len() <= max_bytes {
        return text.to_string();
    }
    let mut end = max_bytes;
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    text[..end].to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mock::{mock_profile, ScriptedBackend};
    use lattice_harness_api::model::{ChatMessage, ModelTier, Role};

    #[test]
    fn detects_delimiters_from_template_without_model_name_branching() {
        let t1 = "{% if enable_thinking %}<think>{% endif %}... </think>";
        let d1 = ReasoningPlanner::detect_from_template(t1).expect("detected");
        assert_eq!(d1.open, "<think>");
        assert_eq!(d1.close, "</think>");
        assert!(d1.supports_enable_thinking_var);

        let t2 = "<|channel|>analysis{{ thought }}<|channel|>final{{ answer }}";
        let d2 = ReasoningPlanner::detect_from_template(t2).expect("channel");
        assert_eq!(d2.open, "<|channel|>analysis");
        assert_eq!(d2.close, "<|channel|>final");

        assert!(ReasoningPlanner::detect_from_template("plain template").is_none());
    }

    #[tokio::test]
    async fn forces_think_close_delimiter_when_phase_a_hits_budget() {
        let profile = mock_profile("think-model", ModelTier::Mid);
        let backend = ScriptedBackend::new(profile.clone());
        backend.push_text("<think>still reasoning without closing");
        backend.push_text("42");

        let req = GenerationRequest::new(
            profile.model_id,
            vec![ChatMessage::text(Role::User, "What is 6*7?")],
        );
        let delim = ThinkingDelimiters::default();
        let out = ReasoningPlanner::execute_budget_forced(&backend, req, &delim, 64)
            .await
            .expect("forced");
        assert!(out.forced_close);
        assert_eq!(out.decisions, vec![DecisionCode::ThinkBudgetForced]);
        assert_eq!(out.answer, "42");
        assert!(out.think_trace.contains("still reasoning"));
    }
}

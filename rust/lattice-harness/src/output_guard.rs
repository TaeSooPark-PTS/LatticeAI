use std::collections::HashMap;

use lattice_harness_api::model::{DecisionCode, DryParams, RepairKind, SamplingParams};

pub const LOOP_WINDOW_TOKENS: usize = 32;
pub const LOOP_WINDOW_REPEATS: usize = 3;
pub const LOOP_LINE_REPEATS: usize = 4;
pub const RETRY_PRESENCE_BUMP: f32 = 0.3;

const THINK_OPENERS: &[(&str, &str)] = &[
    ("<think>", "</think>"),
    ("<thinking>", "</thinking>"),
    ("<reasoning>", "</reasoning>"),
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LoopTrigger {
    RepeatedTokenWindow { repeats: usize },
    RepeatedLine { repeats: usize },
    UnclosedThinkBudget { think_tokens: u32, budget: u32 },
}

#[derive(Debug, Clone)]
pub struct OutputGuard {
    window_tokens: usize,
    window_repeats: usize,
    line_repeats: usize,
    max_think_tokens: Option<u32>,
    buffer: String,
    trigger: Option<LoopTrigger>,
}

impl Default for OutputGuard {
    fn default() -> Self {
        Self::new(None)
    }
}

impl OutputGuard {
    pub fn new(max_think_tokens: Option<u32>) -> Self {
        Self {
            window_tokens: LOOP_WINDOW_TOKENS,
            window_repeats: LOOP_WINDOW_REPEATS,
            line_repeats: LOOP_LINE_REPEATS,
            max_think_tokens,
            buffer: String::new(),
            trigger: None,
        }
    }

    pub fn push(&mut self, delta: &str) -> Option<&LoopTrigger> {
        if self.trigger.is_some() {
            return self.trigger.as_ref();
        }
        self.buffer.push_str(delta);
        self.trigger = self.inspect(&self.buffer);
        self.trigger.as_ref()
    }

    pub fn triggered(&self) -> Option<&LoopTrigger> {
        self.trigger.as_ref()
    }

    pub fn inspect(&self, text: &str) -> Option<LoopTrigger> {
        if let Some(budget) = self.max_think_tokens {
            if let Some(think_tokens) = unclosed_think_tokens(text) {
                if think_tokens > budget {
                    return Some(LoopTrigger::UnclosedThinkBudget {
                        think_tokens,
                        budget,
                    });
                }
            }
        }
        if let Some(repeats) = repeated_line_count(text, self.line_repeats) {
            return Some(LoopTrigger::RepeatedLine { repeats });
        }
        if let Some(repeats) = repeated_window_count(text, self.window_tokens, self.window_repeats)
        {
            return Some(LoopTrigger::RepeatedTokenWindow { repeats });
        }
        None
    }

    pub fn retry_sampling(base: &SamplingParams) -> (SamplingParams, RepairKind, DecisionCode) {
        let mut next = base.clone();
        let bumped = (next.presence_penalty.unwrap_or(0.0) + RETRY_PRESENCE_BUMP).min(2.0);
        next.presence_penalty = Some(bumped);
        if next.dry.is_none() {
            next.dry = Some(DryParams {
                multiplier: 0.8,
                base: 1.75,
                allowed_length: 2,
                penalty_last_n: Some(512),
            });
        }
        (
            next,
            RepairKind::LoopGuardRetry,
            DecisionCode::LoopGuardTriggered,
        )
    }
}

fn unclosed_think_tokens(text: &str) -> Option<u32> {
    for (open, close) in THINK_OPENERS {
        if let Some(start) = text.rfind(open) {
            let after_open = &text[start + open.len()..];
            if !after_open.contains(close) {
                let words = after_open.split_whitespace().count();
                let chars_est = after_open.chars().count() / 4;
                let estimate = words.max(chars_est);
                return Some(u32::try_from(estimate).unwrap_or(u32::MAX));
            }
        }
    }
    None
}

fn repeated_line_count(text: &str, threshold: usize) -> Option<usize> {
    let mut counts: HashMap<&str, usize> = HashMap::new();
    for raw in text.lines() {
        let trimmed = raw.trim();
        if trimmed.len() < 8 {
            continue;
        }
        let entry = counts.entry(trimmed).or_insert(0);
        *entry += 1;
        if *entry >= threshold {
            return Some(*entry);
        }
    }
    None
}

fn repeated_window_count(text: &str, window: usize, threshold: usize) -> Option<usize> {
    if window == 0 {
        return None;
    }
    let tokens: Vec<&str> = text.split_whitespace().collect();
    if tokens.len() < window * threshold {
        return None;
    }
    let mut counts: HashMap<&[&str], usize> = HashMap::new();
    for start in 0..=tokens.len() - window {
        let slice = &tokens[start..start + window];
        let entry = counts.entry(slice).or_insert(0);
        *entry += 1;
        if *entry >= threshold {
            return Some(*entry);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_repeated_32_token_window() {
        let block = (0..32)
            .map(|i| format!("tok{i}"))
            .collect::<Vec<_>>()
            .join(" ");
        let mut guard = OutputGuard::new(None);
        assert!(guard.push(&format!("{block} ")).is_none());
        assert!(guard.push(&format!("{block} ")).is_none());
        assert_eq!(
            guard.push(&block),
            Some(&LoopTrigger::RepeatedTokenWindow { repeats: 3 })
        );
    }

    #[test]
    fn detects_same_line_four_times() {
        let mut guard = OutputGuard::new(None);
        let line = "Checking workspace file status now.\n";
        assert!(guard.push(line).is_none());
        assert!(guard.push(line).is_none());
        assert!(guard.push(line).is_none());
        assert_eq!(
            guard.push(line),
            Some(&LoopTrigger::RepeatedLine { repeats: 4 })
        );
    }

    #[test]
    fn detects_unclosed_think_budget() {
        let mut guard = OutputGuard::new(Some(10));
        let thought = format!("<think>{}", "reasoning ".repeat(15));
        assert!(matches!(
            guard.push(&thought),
            Some(LoopTrigger::UnclosedThinkBudget { budget: 10, .. })
        ));

        let mut closed_guard = OutputGuard::new(Some(10));
        let closed = format!("<think>{}</think>Final answer.", "reasoning ".repeat(15));
        assert!(closed_guard.push(&closed).is_none());
    }

    #[test]
    fn retry_sampling_bumps_presence_and_enables_dry() {
        let base = SamplingParams::default();
        let (retry, repair, decision) = OutputGuard::retry_sampling(&base);
        assert_eq!(repair, RepairKind::LoopGuardRetry);
        assert_eq!(decision, DecisionCode::LoopGuardTriggered);
        assert!((retry.presence_penalty.unwrap_or(0.0) - 0.3).abs() < 1e-5);
        assert!(retry.dry.is_some());
    }
}

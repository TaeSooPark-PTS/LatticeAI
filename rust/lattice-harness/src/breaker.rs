use std::collections::BTreeMap;

use lattice_harness_api::tool::{BreakerAction, FailureSignature};
use serde_json::Value;

use lattice_base::runtime::{canonical_json, sha256_hex};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BreakerConfig {
    pub switch_after: u32,
    pub escalate_after: u32,
    pub abort_after: u32,
    pub total_failure_cap: u32,
}

impl Default for BreakerConfig {
    fn default() -> Self {
        Self {
            switch_after: 2,
            escalate_after: 3,
            abort_after: 5,
            total_failure_cap: 12,
        }
    }
}

pub fn normalize_error(error: &str) -> String {
    let mut out = String::new();
    let mut last_digit = false;
    let mut last_space = false;
    for ch in error.trim().chars().flat_map(char::to_lowercase) {
        if ch.is_ascii_digit() {
            if !last_digit {
                out.push('#');
            }
            last_digit = true;
            last_space = false;
        } else if ch.is_whitespace() {
            if !last_space {
                out.push(' ');
            }
            last_space = true;
            last_digit = false;
        } else {
            out.push(ch);
            last_digit = false;
            last_space = false;
        }
        if out.len() >= 200 {
            break;
        }
    }
    out
}

pub fn signature(scope: &str, subject: &str, arguments: &Value, error: &str) -> FailureSignature {
    FailureSignature {
        scope: scope.to_string(),
        digest: sha256_hex(&[
            scope,
            subject,
            &canonical_json(arguments),
            &normalize_error(error),
        ]),
    }
}

#[derive(Debug, Clone)]
pub struct CircuitBreaker {
    config: BreakerConfig,
    counts: BTreeMap<String, u32>,
    total: u32,
}

impl CircuitBreaker {
    pub fn new(config: BreakerConfig) -> Self {
        Self {
            config,
            counts: BTreeMap::new(),
            total: 0,
        }
    }

    pub fn record_failure(&mut self, signature: &FailureSignature) -> (u32, BreakerAction) {
        self.total += 1;
        let entry = self.counts.entry(signature.digest.clone()).or_insert(0);
        *entry += 1;
        let count = *entry;
        let action =
            if count >= self.config.abort_after || self.total >= self.config.total_failure_cap {
                BreakerAction::Abort
            } else if count >= self.config.escalate_after {
                BreakerAction::Escalate
            } else if count >= self.config.switch_after {
                BreakerAction::SwitchStrategy
            } else {
                BreakerAction::Continue
            };
        (count, action)
    }

    pub fn failures_for(&self, signature: &FailureSignature) -> u32 {
        self.counts.get(&signature.digest).copied().unwrap_or(0)
    }

    pub fn total_failures(&self) -> u32 {
        self.total
    }

    pub fn reset(&mut self) {
        self.counts.clear();
        self.total = 0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn identical_failures_walk_the_ladder() {
        let mut breaker = CircuitBreaker::new(BreakerConfig::default());
        let failure = signature("tool", "read_file", &json!({"path": "a"}), "No such file");
        let actions: Vec<BreakerAction> =
            (0..5).map(|_| breaker.record_failure(&failure).1).collect();
        assert_eq!(
            actions,
            vec![
                BreakerAction::Continue,
                BreakerAction::SwitchStrategy,
                BreakerAction::Escalate,
                BreakerAction::Escalate,
                BreakerAction::Abort,
            ]
        );
        assert_eq!(breaker.failures_for(&failure), 5);
    }

    #[test]
    fn signatures_ignore_key_order_numbers_and_case() {
        let left = signature(
            "tool",
            "run",
            &json!({"a": 1, "b": 2}),
            "Timeout after 30 seconds",
        );
        let right = signature(
            "tool",
            "run",
            &json!({"b": 2, "a": 1}),
            "timeout after 45  seconds",
        );
        assert_eq!(left, right);
        let other = signature(
            "tool",
            "run",
            &json!({"a": 2, "b": 2}),
            "Timeout after 30 seconds",
        );
        assert_ne!(left, other);
    }

    #[test]
    fn distinct_failures_still_hit_the_total_cap() {
        let mut breaker = CircuitBreaker::new(BreakerConfig::default());
        let mut last = BreakerAction::Continue;
        for index in 0..12 {
            let failure = signature("tool", &format!("tool-{index}-x"), &Value::Null, "boom");
            last = breaker.record_failure(&failure).1;
        }
        assert_eq!(last, BreakerAction::Abort);
        assert_eq!(breaker.total_failures(), 12);
    }
}

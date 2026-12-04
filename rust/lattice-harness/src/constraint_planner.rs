use serde::{Deserialize, Serialize};

pub const MIN_FORMAT_VALID_RATE: f32 = 0.995;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConstraintStrategy {
    PromptAndRepair,
    JsonSchema,
    GbnfGrammar,
    ThinkThenConstrain,
    NativeTools,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct StrategyTrial {
    pub strategy: ConstraintStrategy,
    pub format_valid_rate: f32,
    pub tool_accuracy: f32,
    pub arg_accuracy: f32,
    pub median_latency_ms: u32,
}

impl StrategyTrial {
    pub fn combined_accuracy(self) -> f32 {
        self.tool_accuracy + self.arg_accuracy
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct SelectedConstraintStrategy {
    pub strategy: ConstraintStrategy,
    pub constraint_gain: f32,
    pub native_tools_gain: f32,
}

pub struct ConstraintPlanner;

impl ConstraintPlanner {
    pub fn select(
        trials: &[StrategyTrial],
        engine_supports_constraints: bool,
        engine_supports_native_tools: bool,
    ) -> SelectedConstraintStrategy {
        let baseline = trials
            .iter()
            .find(|t| t.strategy == ConstraintStrategy::PromptAndRepair)
            .copied();
        let base_acc = baseline.map_or(0.0, StrategyTrial::combined_accuracy);

        let supported = |s: ConstraintStrategy| match s {
            ConstraintStrategy::PromptAndRepair => true,
            ConstraintStrategy::JsonSchema
            | ConstraintStrategy::GbnfGrammar
            | ConstraintStrategy::ThinkThenConstrain => engine_supports_constraints,
            ConstraintStrategy::NativeTools => engine_supports_native_tools,
        };

        let mut eligible: Vec<StrategyTrial> = trials
            .iter()
            .copied()
            .filter(|t| supported(t.strategy) && t.format_valid_rate >= MIN_FORMAT_VALID_RATE)
            .collect();

        eligible.sort_by(|a, b| {
            b.combined_accuracy()
                .partial_cmp(&a.combined_accuracy())
                .unwrap_or(std::cmp::Ordering::Equal)
                .then_with(|| a.median_latency_ms.cmp(&b.median_latency_ms))
        });

        let chosen = eligible
            .first()
            .map(|t| t.strategy)
            .unwrap_or(ConstraintStrategy::PromptAndRepair);

        let best_constrained = trials
            .iter()
            .filter(|t| {
                matches!(
                    t.strategy,
                    ConstraintStrategy::JsonSchema
                        | ConstraintStrategy::GbnfGrammar
                        | ConstraintStrategy::ThinkThenConstrain
                )
            })
            .map(|t| t.combined_accuracy())
            .fold(base_acc, f32::max);
        let native_acc = trials
            .iter()
            .find(|t| t.strategy == ConstraintStrategy::NativeTools)
            .map_or(base_acc, |t| t.combined_accuracy());

        SelectedConstraintStrategy {
            strategy: chosen,
            constraint_gain: best_constrained - base_acc,
            native_tools_gain: native_acc - base_acc,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selects_highest_accuracy_above_99_5_validity_and_breaks_ties_by_latency() {
        let trials = [
            StrategyTrial {
                strategy: ConstraintStrategy::PromptAndRepair,
                format_valid_rate: 0.92,
                tool_accuracy: 0.80,
                arg_accuracy: 0.75,
                median_latency_ms: 100,
            },
            StrategyTrial {
                strategy: ConstraintStrategy::JsonSchema,
                format_valid_rate: 1.0,
                tool_accuracy: 0.90,
                arg_accuracy: 0.85,
                median_latency_ms: 140,
            },
            StrategyTrial {
                strategy: ConstraintStrategy::GbnfGrammar,
                format_valid_rate: 1.0,
                tool_accuracy: 0.90,
                arg_accuracy: 0.85,
                median_latency_ms: 110,
            },
            StrategyTrial {
                strategy: ConstraintStrategy::NativeTools,
                format_valid_rate: 0.98,
                tool_accuracy: 0.95,
                arg_accuracy: 0.95,
                median_latency_ms: 95,
            },
        ];
        let picked = ConstraintPlanner::select(&trials, true, true);
        assert_eq!(picked.strategy, ConstraintStrategy::GbnfGrammar);
        assert!(picked.constraint_gain > 0.19);
        assert!(picked.native_tools_gain > 0.34);

        let fallback = ConstraintPlanner::select(&trials, false, false);
        assert_eq!(fallback.strategy, ConstraintStrategy::PromptAndRepair);
    }
}

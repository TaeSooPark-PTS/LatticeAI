use lattice_harness_api::eval::{
    Comparison, EvalGateReport, EvalMetric, GateOutcome, GateThreshold, MetricValue,
};

pub fn default_thresholds() -> Vec<GateThreshold> {
    vec![
        GateThreshold {
            metric: EvalMetric::RagRecallAtK { k: 5 },
            comparison: Comparison::AtLeast,
            threshold: 0.80,
            min_samples: 20,
        },
        GateThreshold {
            metric: EvalMetric::ToolCallAccuracy,
            comparison: Comparison::AtLeast,
            threshold: 0.90,
            min_samples: 20,
        },
        GateThreshold {
            metric: EvalMetric::CodeExecPassRate,
            comparison: Comparison::AtLeast,
            threshold: 0.80,
            min_samples: 10,
        },
        GateThreshold {
            metric: EvalMetric::ComputerUseSuccessRate,
            comparison: Comparison::AtLeast,
            threshold: 0.70,
            min_samples: 10,
        },
        GateThreshold {
            metric: EvalMetric::CostPerSuccess,
            comparison: Comparison::AtMost,
            threshold: 0.50,
            min_samples: 10,
        },
    ]
}

pub fn evaluate_gates(thresholds: &[GateThreshold], values: &[MetricValue]) -> EvalGateReport {
    let mut outcomes = Vec::with_capacity(thresholds.len());
    for threshold in thresholds {
        let observed = values
            .iter()
            .find(|value| value.metric == threshold.metric)
            .copied();
        let (passed, reason) = match observed {
            None => (false, "no observation for this metric".to_string()),
            Some(value) if value.samples < threshold.min_samples => (
                false,
                format!(
                    "{} samples, {} required",
                    value.samples, threshold.min_samples
                ),
            ),
            Some(value) if !value.value.is_finite() => {
                (false, "observation is not a finite number".to_string())
            }
            Some(value) => {
                let passed = match threshold.comparison {
                    Comparison::AtLeast => value.value >= threshold.threshold,
                    Comparison::AtMost => value.value <= threshold.threshold,
                };
                (
                    passed,
                    format!("observed {} against {}", value.value, threshold.threshold),
                )
            }
        };
        outcomes.push(GateOutcome {
            threshold: *threshold,
            observed,
            passed,
            reason,
        });
    }
    EvalGateReport {
        passed: !outcomes.is_empty() && outcomes.iter().all(|outcome| outcome.passed),
        outcomes,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn value(metric: EvalMetric, value: f64, samples: u64) -> MetricValue {
        MetricValue {
            metric,
            value,
            samples,
        }
    }

    fn passing() -> Vec<MetricValue> {
        vec![
            value(EvalMetric::RagRecallAtK { k: 5 }, 0.91, 50),
            value(EvalMetric::ToolCallAccuracy, 0.95, 40),
            value(EvalMetric::CodeExecPassRate, 0.85, 20),
            value(EvalMetric::ComputerUseSuccessRate, 0.75, 12),
            value(EvalMetric::CostPerSuccess, 0.02, 30),
        ]
    }

    #[test]
    fn all_metrics_within_bounds_pass() {
        assert!(evaluate_gates(&default_thresholds(), &passing()).passed);
    }

    #[test]
    fn a_missing_metric_fails_closed() {
        let mut values = passing();
        values.remove(3);
        let report = evaluate_gates(&default_thresholds(), &values);
        assert!(!report.passed);
        assert!(report.outcomes[3].observed.is_none());
    }

    #[test]
    fn too_few_samples_or_a_wrong_k_fail() {
        let mut values = passing();
        values[1] = value(EvalMetric::ToolCallAccuracy, 1.0, 3);
        assert!(!evaluate_gates(&default_thresholds(), &values).passed);
        let mut values = passing();
        values[0] = value(EvalMetric::RagRecallAtK { k: 10 }, 0.99, 50);
        assert!(!evaluate_gates(&default_thresholds(), &values).passed);
    }

    #[test]
    fn cost_is_an_upper_bound_and_no_thresholds_is_not_a_pass() {
        let mut values = passing();
        values[4] = value(EvalMetric::CostPerSuccess, 0.75, 30);
        assert!(!evaluate_gates(&default_thresholds(), &values).passed);
        assert!(!evaluate_gates(&[], &passing()).passed);
    }
}

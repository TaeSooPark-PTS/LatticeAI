use lattice_store_api::task_spec::{CaseResult, SpecBody, TrialCase, TrialReport};

use super::adjudicate::adjudicate;
use super::draft::flag_embedded_instructions;

pub fn run_trial(body: &SpecBody, cases: &[TrialCase]) -> TrialReport {
    let results: Vec<CaseResult> = cases
        .iter()
        .map(|case| {
            let adjudication = adjudicate(body, &case.source, &case.proposed);
            let mut mismatches = Vec::new();
            for (name, expected) in &case.expected {
                let actual = adjudication
                    .outcome(name)
                    .and_then(|outcome| outcome.verdict.final_value())
                    .unwrap_or("");
                if actual.trim() != expected.trim() {
                    mismatches.push(format!(
                        "{name}: expected `{}`, got `{}`",
                        expected.trim(),
                        if actual.is_empty() {
                            "(review)"
                        } else {
                            actual.trim()
                        }
                    ));
                }
            }
            CaseResult {
                example_id: case.example_id.clone(),
                passed: mismatches.is_empty(),
                mismatches,
                adjudication,
                injection_flags: flag_embedded_instructions(&case.source),
            }
        })
        .collect();
    let passed = !results.is_empty() && results.iter().all(|case| case.passed);
    TrialReport {
        cases: results,
        passed,
    }
}

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use super::adjudicate::{adjudicate, Adjudication, ProposedField};
use super::draft::flag_embedded_instructions;
use super::SpecBody;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TrialCase {
    pub example_id: String,
    pub source: String,
    pub proposed: Vec<ProposedField>,
    pub expected: BTreeMap<String, String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CaseResult {
    pub example_id: String,
    pub passed: bool,
    pub mismatches: Vec<String>,
    pub adjudication: Adjudication,
    #[serde(default)]
    pub injection_flags: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TrialReport {
    pub cases: Vec<CaseResult>,
    pub passed: bool,
}

impl TrialReport {
    pub fn passed_count(&self) -> usize {
        self.cases.iter().filter(|case| case.passed).count()
    }
}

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

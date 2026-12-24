use lattice_store_api::task_spec::{
    Adjudication, CaseResult, ExampleRef, SpecBody, TrialCase, TrialReport,
};

use super::adjudicate::adjudicate;
use super::draft::flag_embedded_instructions;

fn answer<'a>(adjudication: &'a Adjudication, name: &str) -> &'a str {
    adjudication
        .outcome(name)
        .and_then(|outcome| outcome.verdict.final_value())
        .unwrap_or("")
        .trim()
}

fn covers(case: &TrialCase, result: &CaseResult, example: &ExampleRef) -> bool {
    let same_source = example
        .source_text
        .as_deref()
        .is_some_and(|source| source.trim() == case.source.trim());
    same_source
        && example
            .expected
            .iter()
            .all(|(name, value)| answer(&result.adjudication, name) == value.trim())
}

fn untried(body: &SpecBody, cases: &[TrialCase], results: &[CaseResult]) -> Vec<CaseResult> {
    let tried = |example: &ExampleRef| {
        cases
            .iter()
            .zip(results)
            .any(|(case, result)| covers(case, result, example))
    };
    body.examples
        .iter()
        .filter(|example| example.source_text.is_some() && !example.expected.is_empty())
        .filter(|example| !tried(example))
        .map(|example| CaseResult {
            example_id: example.id.clone(),
            passed: false,
            mismatches: vec!["no case of the trial gives the answers of this saved example".into()],
            adjudication: Adjudication { fields: Vec::new() },
            injection_flags: Vec::new(),
        })
        .collect()
}

/// Judges every case and every saved example of the revision.
///
/// A case that expects nothing, or expects a field the task does not have, fails: it would
/// otherwise pass without testing anything.
pub fn run_trial(body: &SpecBody, cases: &[TrialCase]) -> TrialReport {
    let mut results: Vec<CaseResult> = cases
        .iter()
        .map(|case| {
            let adjudication = adjudicate(body, &case.source, &case.proposed);
            let mut mismatches = Vec::new();
            if case.expected.is_empty() {
                mismatches.push("the case states no expected answer".into());
            }
            for (name, expected) in &case.expected {
                if body.field(name).is_none() {
                    mismatches.push(format!("{name}: the task has no such field"));
                    continue;
                }
                if expected.trim().is_empty() {
                    mismatches.push(format!("{name}: the expected answer is blank"));
                    continue;
                }
                let actual = answer(&adjudication, name);
                if actual != expected.trim() {
                    mismatches.push(format!(
                        "{name}: expected `{}`, got `{}`",
                        expected.trim(),
                        if actual.is_empty() {
                            "(review)"
                        } else {
                            actual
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
    let missing = untried(body, cases, &results);
    results.extend(missing);
    let passed = !cases.is_empty() && !results.is_empty() && results.iter().all(|case| case.passed);
    TrialReport {
        cases: results,
        passed,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lattice_store_api::task_spec::{FieldKind, FieldSpec, ProposedField};

    const NOTE: &str = "견적서는 김민수가 담당하기로 함.";

    fn body(examples: Vec<ExampleRef>) -> SpecBody {
        SpecBody {
            goal: "담당자 정리".into(),
            fields: vec![FieldSpec::new("담당자", FieldKind::Person)],
            rules: Vec::new(),
            suggestions: Vec::new(),
            allowed_tools: Vec::new(),
            examples,
            correction_ids: Vec::new(),
        }
    }

    fn case(source: &str, expected: &[(&str, &str)]) -> TrialCase {
        TrialCase {
            example_id: "case".into(),
            source: source.into(),
            proposed: vec![ProposedField {
                name: "담당자".into(),
                value: "김민수".into(),
                evidence: Some("견적서는 김민수가 담당하기로 함".into()),
            }],
            expected: expected
                .iter()
                .map(|(name, value)| (name.to_string(), value.to_string()))
                .collect(),
        }
    }

    #[test]
    fn a_case_that_tests_nothing_does_not_pass() {
        let body = body(Vec::new());
        assert!(run_trial(&body, &[case(NOTE, &[("담당자", "김민수")])]).passed);
        assert!(!run_trial(&body, &[case(NOTE, &[])]).passed);
        assert!(!run_trial(&body, &[case(NOTE, &[("담당자", " ")])]).passed);
        assert!(!run_trial(&body, &[case(NOTE, &[("부서", "")])]).passed);
        assert!(!run_trial(&body, &[]).passed);
    }

    #[test]
    fn a_saved_example_left_out_of_the_trial_fails_it() {
        let example = ExampleRef {
            id: "ex:1".into(),
            source_ref: None,
            source_sha256: None,
            source_text: Some("참석: 박영희".into()),
            expected: [("담당자".to_string(), "미정".to_string())].into(),
            counterexample: true,
            note: String::new(),
        };
        let body = body(vec![example]);
        let report = run_trial(&body, &[case(NOTE, &[("담당자", "김민수")])]);
        assert!(!report.passed);
        assert_eq!(report.cases[1].example_id, "ex:1");
        let mut mentioned = case("참석: 박영희", &[("담당자", "미정")]);
        mentioned.proposed[0].value.clear();
        mentioned.proposed[0].evidence = None;
        let both = [case(NOTE, &[("담당자", "김민수")]), mentioned];
        let report = run_trial(&body, &both);
        assert!(report.passed, "{report:?}");
        assert_eq!(report.cases.len(), 2);
    }
}

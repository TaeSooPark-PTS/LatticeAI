//! Access policies: who can get in although nobody should, and who cannot although they must?

use lattice_pack_sdk::{Host, PackError, PackResult};
use serde::{Deserialize, Serialize};

use crate::check::{Checked, Result};
use crate::input::{assigned, rules, variables, Assigned, RuleInput, VariableInput};
use crate::language::Names;
use crate::problem::{truth, Problem, Rule, Term};
use crate::solve::{Answer, Named, Session};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Effect {
    Allow,
    Deny,
}

#[derive(Debug, Deserialize)]
struct PolicyInput {
    name: String,
    effect: Effect,
    when: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Must {
    /// Access is never allowed in this case.
    NeverAllowed,
    /// Access is always allowed in this case.
    AlwaysAllowed,
}

#[derive(Debug, Deserialize)]
struct ExpectedInput {
    name: String,
    must: Must,
    when: String,
}

#[derive(Debug, Deserialize)]
pub struct AccessInput {
    attributes: Vec<VariableInput>,
    /// What is true about every request, such as `부서 = "외부" -> not 정규직`.
    #[serde(default)]
    facts: Vec<RuleInput>,
    policies: Vec<PolicyInput>,
    expected: Vec<ExpectedInput>,
}

#[derive(Debug, Serialize)]
struct Finding {
    name: String,
    #[serde(flatten)]
    checked: Checked,
    /// Policies that decide about the request in the example.
    #[serde(skip_serializing_if = "Option::is_none")]
    decided_by: Option<Vec<String>>,
}

#[derive(Debug, Serialize)]
pub struct Findings {
    /// Facts that contradict each other, so nothing can be said.
    #[serde(skip_serializing_if = "Option::is_none")]
    contradiction: Option<Vec<Named>>,
    findings: Vec<Finding>,
}

fn condition(names: &Names<'_>, text: &str, at: String) -> PackResult<Term> {
    names.rule(text).map_err(|error| error.at(at))
}

/// A request is allowed if some policy allows it and none denies it.
pub fn access(host: &dyn Host, session: &Session, input: &AccessInput) -> PackResult<Findings> {
    let attributes = variables(&input.attributes, "/attributes")?;
    let names = Names::new(&attributes).map_err(|error| error.at("/attributes"))?;
    let facts = rules(&names, &input.facts, "/facts")?;
    let mut policies: Vec<(&PolicyInput, Term)> = Vec::new();
    for (place, policy) in input.policies.iter().enumerate() {
        if policies.iter().any(|(other, _)| other.name == policy.name) {
            let here = format!("/policies/{place}/name");
            return Err(PackError::invalid("this name is used twice").at(here));
        }
        let when = condition(&names, &policy.when, format!("/policies/{place}/when"))?;
        policies.push((policy, when));
    }
    let expected = input
        .expected
        .iter()
        .enumerate()
        .map(|(place, expected)| {
            let when = condition(&names, &expected.when, format!("/expected/{place}/when"))?;
            Ok((expected, when))
        })
        .collect::<PackResult<Vec<_>>>()?;
    drop(names);
    let some = |effect: Effect| {
        let terms = policies
            .iter()
            .filter(|(policy, _)| policy.effect == effect);
        Term::Or(terms.map(|(_, when)| when.clone()).collect())
    };
    let allowed = Term::And(vec![some(Effect::Allow), some(Effect::Deny).negated()]);
    let base = Problem {
        variables: attributes,
        rules: facts,
    };
    let mut findings = Vec::new();
    for (expected, when) in expected {
        let bad = match expected.must {
            Must::NeverAllowed => allowed.clone(),
            Must::AlwaysAllowed => allowed.clone().negated(),
        };
        let mut problem = base.clone();
        problem.rules.push(Rule {
            name: String::new(),
            term: Term::And(vec![when, bad]),
        });
        let mut decided_by = None;
        let checked = match session.ask(host, &problem)? {
            Answer::Unknown(reason) => Checked::unknown(reason),
            Answer::Possible(values) => {
                let named = policies
                    .iter()
                    .filter(|(_, when)| truth(when, &values) == Some(true))
                    .map(|(policy, _)| policy.name.clone());
                decided_by = Some(named.collect());
                let example: Vec<Assigned> = assigned(&problem.variables, &values);
                Checked::example(Result::Refuted, example)
            }
            Answer::Impossible { parts, smallest } => {
                if parts.iter().all(|part| !part.name.is_empty()) {
                    return Ok(Findings {
                        contradiction: Some(parts),
                        findings: Vec::new(),
                    });
                }
                let parts = parts.into_iter().filter(|part| !part.name.is_empty());
                Checked::parts(Result::Proven, parts.collect(), smallest)
            }
        };
        findings.push(Finding {
            name: expected.name.clone(),
            checked,
            decided_by,
        });
    }
    Ok(Findings {
        contradiction: None,
        findings,
    })
}

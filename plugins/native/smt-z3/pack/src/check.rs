//! Budgets, limits and logic: do the rules fit together, and does a claim follow from them?

use lattice_pack_sdk::{Host, PackResult};
use serde::{Deserialize, Serialize};

use crate::input::{assigned, rules, variables, Assigned, RuleInput, VariableInput};
use crate::language::Names;
use crate::problem::{Problem, Rule};
use crate::solve::{Answer, Named, Reason, Session};

#[derive(Debug, Deserialize)]
pub struct CheckInput {
    variables: Vec<VariableInput>,
    rules: Vec<RuleInput>,
    #[serde(default)]
    claim: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Result {
    /// The rules fit together. `example` fulfils all of them.
    Possible,
    /// The rules contradict each other. `parts` are enough for that.
    Contradiction,
    /// The claim follows from the rules. `parts` are enough for that.
    Proven,
    /// The claim does not follow. `example` fulfils the rules and breaks the claim.
    Refuted,
    /// No answer, for the given reason.
    Unknown,
}

#[derive(Debug, Serialize)]
pub struct Checked {
    pub result: Result,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<Reason>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub example: Option<Vec<Assigned>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub parts: Option<Vec<Named>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub smallest: Option<bool>,
}

impl Checked {
    pub fn unknown(reason: Reason) -> Self {
        Self {
            result: Result::Unknown,
            reason: Some(reason),
            example: None,
            parts: None,
            smallest: None,
        }
    }

    pub fn example(result: Result, example: Vec<Assigned>) -> Self {
        Self {
            result,
            reason: None,
            example: Some(example),
            parts: None,
            smallest: None,
        }
    }

    pub fn parts(result: Result, parts: Vec<Named>, smallest: bool) -> Self {
        Self {
            result,
            reason: None,
            example: None,
            parts: Some(parts),
            smallest: Some(smallest),
        }
    }
}

/// Proves a claim or finds an example against it. Rules that contradict each other would prove
/// anything, so they are looked at first.
pub fn check(host: &dyn Host, session: &Session, input: &CheckInput) -> PackResult<Checked> {
    let variables = variables(&input.variables, "/variables")?;
    let names = Names::new(&variables).map_err(|error| error.at("/variables"))?;
    let rules = rules(&names, &input.rules, "/rules")?;
    let claim = input
        .claim
        .as_deref()
        .map(|claim| names.rule(claim).map_err(|error| error.at("/claim")))
        .transpose()?;
    drop(names);
    let mut problem = Problem { variables, rules };
    let example = match session.ask(host, &problem)? {
        Answer::Unknown(reason) => return Ok(Checked::unknown(reason)),
        Answer::Impossible { parts, smallest } => {
            return Ok(Checked::parts(Result::Contradiction, parts, smallest))
        }
        Answer::Possible(values) => values,
    };
    let Some(claim) = claim else {
        let example = assigned(&problem.variables, &example);
        return Ok(Checked::example(Result::Possible, example));
    };
    // WHY: no rule of the caller can have an empty name, so this one cannot be mistaken.
    problem.rules.push(Rule {
        name: String::new(),
        term: claim.negated(),
    });
    Ok(match session.ask(host, &problem)? {
        Answer::Unknown(reason) => Checked::unknown(reason),
        Answer::Possible(values) => {
            Checked::example(Result::Refuted, assigned(&problem.variables, &values))
        }
        Answer::Impossible { parts, smallest } => {
            let parts = parts.into_iter().filter(|part| !part.name.is_empty());
            Checked::parts(Result::Proven, parts.collect(), smallest)
        }
    })
}

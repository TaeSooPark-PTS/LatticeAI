//! Variables as the caller writes them, and values as the caller reads them.

use lattice_pack_sdk::{PackError, PackResult};
use num_traits::{ToPrimitive, Zero};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value as Json};

use crate::language::Names;
use crate::number::{parse, show, Number};
use crate::problem::{Rule, Sort, Value, Variable};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Bool,
    Whole,
    Decimal,
    Choice,
}

#[derive(Debug, Clone, Deserialize)]
pub struct VariableInput {
    pub name: String,
    pub kind: Kind,
    #[serde(default)]
    pub options: Vec<String>,
    #[serde(default)]
    pub least: Option<String>,
    #[serde(default)]
    pub most: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct RuleInput {
    pub name: String,
    pub rule: String,
}

/// A variable and its value in an example.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Assigned {
    pub name: String,
    pub value: Json,
}

pub fn variables(inputs: &[VariableInput], at: &str) -> PackResult<Vec<Variable>> {
    let mut found = Vec::with_capacity(inputs.len());
    for (place, input) in inputs.iter().enumerate() {
        let here = |field: &str| format!("{at}/{place}{field}");
        if input.name.contains('`') || input.name.trim() != input.name {
            return Err(PackError::invalid("has a ` or spaces at an end").at(here("/name")));
        }
        let mut limits = [None, None];
        for (limit, (field, text)) in limits
            .iter_mut()
            .zip([("/least", &input.least), ("/most", &input.most)])
        {
            if let Some(text) = text {
                if !matches!(input.kind, Kind::Whole | Kind::Decimal) {
                    return Err(PackError::invalid("only numbers have limits").at(here(field)));
                }
                let number = parse(text)
                    .ok_or_else(|| PackError::invalid("is not a number").at(here(field)))?;
                *limit = Some(number);
            }
        }
        let [least, most] = limits;
        let mut options = input.options.clone();
        options.sort();
        options.dedup();
        let proper = options.len() == input.options.len() && !options.is_empty();
        if (input.kind == Kind::Choice) != !input.options.is_empty()
            || (input.kind == Kind::Choice && !proper)
        {
            return Err(PackError::invalid(
                "variables of the kind `choice`, and only they, need different options",
            )
            .at(here("/options")));
        }
        found.push(Variable {
            name: input.name.clone(),
            sort: match input.kind {
                Kind::Bool => Sort::Bool,
                Kind::Whole => Sort::Whole,
                Kind::Decimal => Sort::Decimal,
                Kind::Choice => Sort::Choice(input.options.clone()),
            },
            least,
            most,
        });
    }
    Ok(found)
}

pub fn rules(names: &Names<'_>, inputs: &[RuleInput], at: &str) -> PackResult<Vec<Rule>> {
    let mut found: Vec<Rule> = Vec::with_capacity(inputs.len());
    for (place, input) in inputs.iter().enumerate() {
        if found.iter().any(|rule| rule.name == input.name) {
            return Err(
                PackError::invalid("this name is used twice").at(format!("{at}/{place}/name"))
            );
        }
        let term = names
            .rule(&input.rule)
            .map_err(|error| error.at(format!("{at}/{place}/rule")))?;
        found.push(Rule {
            name: input.name.clone(),
            term,
        });
    }
    Ok(found)
}

fn json_number(number: &Number) -> Json {
    match number.to_integer().to_i64() {
        Some(whole) if number.is_integer() && whole.abs() < 1 << 53 => json!(whole),
        _ => json!(show(number)),
    }
}

/// Shows values under the names of their variables.
pub fn assigned(variables: &[Variable], values: &[Value]) -> Vec<Assigned> {
    variables
        .iter()
        .zip(values)
        .map(|(variable, value)| Assigned {
            name: variable.name.clone(),
            value: match (&variable.sort, value) {
                (_, Value::Bool(truth)) => json!(truth),
                (Sort::Choice(options), Value::Number(number)) => {
                    let place = if *number < Number::zero() {
                        None
                    } else {
                        number.to_integer().to_usize()
                    };
                    json!(place.and_then(|place| options.get(place)))
                }
                (_, Value::Number(number)) => json_number(number),
            },
        })
        .collect()
}

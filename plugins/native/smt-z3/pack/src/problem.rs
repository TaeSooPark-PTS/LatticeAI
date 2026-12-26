//! What is asked: variables, rules over them, and the meaning of both.
//!
//! The meaning is computed here with exact numbers and without Z3, so an answer of Z3 can be
//! checked by something else.

use num_traits::Zero;

use crate::number::Number;

/// Values that a variable can have.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Sort {
    Bool,
    Whole,
    Decimal,
    /// One of these options.
    Choice(Vec<String>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Variable {
    pub name: String,
    pub sort: Sort,
    pub least: Option<Number>,
    pub most: Option<Number>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Value {
    Bool(bool),
    /// Options are their place in the list.
    Number(Number),
}

/// A checked expression. Numbers and options are both numbers here.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Term {
    True(bool),
    Number(Number),
    /// Place of a variable in the problem.
    Variable(usize),
    Not(Box<Term>),
    And(Vec<Term>),
    Or(Vec<Term>),
    /// Equal truth values.
    Same(Box<Term>, Box<Term>),
    Equal(Box<Term>, Box<Term>),
    Less(Box<Term>, Box<Term>),
    LessEqual(Box<Term>, Box<Term>),
    Sum(Vec<Term>),
    Product(Box<Term>, Box<Term>),
    If(Box<Term>, Box<Term>, Box<Term>),
}

impl Term {
    #[must_use]
    pub fn negated(self) -> Self {
        Self::Not(Box::new(self))
    }

    pub fn implies(left: Self, right: Self) -> Self {
        Self::Or(vec![left.negated(), right])
    }

    pub fn times(left: Self, right: Self) -> Self {
        Self::Product(Box::new(left), Box::new(right))
    }

    pub fn minus(left: Self, right: Self) -> Self {
        let less = Self::times(Self::Number(Number::from_integer((-1).into())), right);
        Self::Sum(vec![left, less])
    }

    pub fn less_equal(left: Self, right: Self) -> Self {
        Self::LessEqual(Box::new(left), Box::new(right))
    }
}

/// A rule that has a name, so that an answer can point to it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rule {
    pub name: String,
    pub term: Term,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Problem {
    pub variables: Vec<Variable>,
    pub rules: Vec<Rule>,
}

impl Problem {
    /// The rules together with the limits of the variables, which are rules as well.
    pub fn parts(&self) -> Vec<Part<'_>> {
        let rules = self.rules.iter().map(|rule| Part {
            of: Of::Rule,
            name: &rule.name,
            term: rule.term.clone(),
        });
        let limits = self
            .variables
            .iter()
            .enumerate()
            .filter_map(|(place, variable)| {
                let mut both = Vec::new();
                if let Some(least) = &variable.least {
                    both.push(Term::less_equal(
                        Term::Number(least.clone()),
                        Term::Variable(place),
                    ));
                }
                if let Some(most) = &variable.most {
                    both.push(Term::less_equal(
                        Term::Variable(place),
                        Term::Number(most.clone()),
                    ));
                }
                (!both.is_empty()).then(|| Part {
                    of: Of::Limits,
                    name: &variable.name,
                    term: Term::And(both),
                })
            });
        rules.chain(limits).collect()
    }

    /// Whether the values belong to their variables and fulfil every part.
    pub fn holds(&self, values: &[Value]) -> bool {
        let proper = self.variables.len() == values.len()
            && self.variables.iter().zip(values).all(|(variable, value)| {
                match (&variable.sort, value) {
                    (Sort::Bool, Value::Bool(_)) | (Sort::Decimal, Value::Number(_)) => true,
                    (Sort::Whole, Value::Number(number)) => number.is_integer(),
                    (Sort::Choice(options), Value::Number(number)) => {
                        number.is_integer()
                            && *number >= Number::zero()
                            && *number < Number::from_integer(options.len().into())
                    }
                    _ => false,
                }
            });
        proper
            && self
                .parts()
                .iter()
                .all(|part| truth(&part.term, values) == Some(true))
    }
}

/// What a part of a problem comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Of {
    Rule,
    /// Least and most value of a variable.
    Limits,
}

#[derive(Debug, Clone)]
pub struct Part<'a> {
    pub of: Of,
    pub name: &'a str,
    pub term: Term,
}

/// The truth of an expression, or none if it is not a truth value.
pub fn truth(term: &Term, values: &[Value]) -> Option<bool> {
    match value(term, values)? {
        Value::Bool(truth) => Some(truth),
        Value::Number(_) => None,
    }
}

fn number(term: &Term, values: &[Value]) -> Option<Number> {
    match value(term, values)? {
        Value::Number(number) => Some(number),
        Value::Bool(_) => None,
    }
}

/// Computes an expression.
pub fn value(term: &Term, values: &[Value]) -> Option<Value> {
    let all = |terms: &[Term]| -> Option<Vec<bool>> {
        terms.iter().map(|term| truth(term, values)).collect()
    };
    Some(match term {
        Term::True(truth) => Value::Bool(*truth),
        Term::Number(number) => Value::Number(number.clone()),
        Term::Variable(place) => values.get(*place)?.clone(),
        Term::Not(term) => Value::Bool(!truth(term, values)?),
        Term::And(terms) => Value::Bool(all(terms)?.into_iter().all(|truth| truth)),
        Term::Or(terms) => Value::Bool(all(terms)?.into_iter().any(|truth| truth)),
        Term::Same(a, b) => Value::Bool(truth(a, values)? == truth(b, values)?),
        Term::Equal(a, b) => Value::Bool(number(a, values)? == number(b, values)?),
        Term::Less(a, b) => Value::Bool(number(a, values)? < number(b, values)?),
        Term::LessEqual(a, b) => Value::Bool(number(a, values)? <= number(b, values)?),
        Term::Sum(terms) => {
            let mut sum = Number::zero();
            for term in terms {
                sum += number(term, values)?;
            }
            Value::Number(sum)
        }
        Term::Product(a, b) => Value::Number(number(a, values)? * number(b, values)?),
        Term::If(condition, yes, no) => {
            let chosen = if truth(condition, values)? { yes } else { no };
            value(chosen, values)?
        }
    })
}

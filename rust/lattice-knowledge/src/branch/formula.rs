use lattice_text::numeric::{Decimal, Rounding};

use super::{BranchError, PLACES};
use crate::decision::parse_amount;

const MAX_DEPTH: usize = 32;
const CURRENCIES: [&str; 5] = ["KRW", "USD", "EUR", "JPY", "¥"];

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Amount {
    pub(super) number: Decimal,
    pub(super) unit: String,
}

/// Known names, the longest first, so that a name may contain another one.
pub(super) struct Names(Vec<String>);

impl Names {
    pub(super) fn new<'a>(names: impl Iterator<Item = &'a str>) -> Self {
        let mut all: Vec<String> = names.map(str::to_string).collect();
        all.sort_by_key(|name| std::cmp::Reverse(name.len()));
        Self(all)
    }

    fn at_start_of(&self, text: &str) -> Option<&str> {
        self.0.iter().map(String::as_str).find(|name| {
            text.strip_prefix(name)
                .is_some_and(|rest| !rest.starts_with(|c: char| c.is_alphanumeric() || c == '_'))
        })
    }
}

struct Parser<'a, 'f> {
    formula: &'a str,
    rest: &'a str,
    names: &'a Names,
    value: &'f mut dyn FnMut(&str) -> Result<Amount, BranchError>,
    depth: usize,
}

fn is_operator(c: char) -> bool {
    matches!(c, '+' | '-' | '−' | '*' | '×' | '/' | '÷' | '(' | ')')
}

impl Parser<'_, '_> {
    fn unreadable(&self) -> BranchError {
        BranchError::UnreadableFormula {
            name: self.formula.into(),
        }
    }

    fn take(&mut self, signs: &[char]) -> Option<char> {
        self.rest = self.rest.trim_start();
        let sign = self.rest.chars().next().filter(|c| signs.contains(c))?;
        self.rest = self.rest.get(sign.len_utf8()..)?;
        Some(sign)
    }

    fn sum(&mut self) -> Result<Amount, BranchError> {
        self.depth += 1;
        if self.depth > MAX_DEPTH {
            return Err(self.unreadable());
        }
        let mut total = self.product()?;
        while let Some(sign) = self.take(&['+', '-', '−']) {
            let next = self.product()?;
            let unit = match (total.unit.as_str(), next.unit.as_str()) {
                (left, right) if left == right => left.to_string(),
                // WHY: a bare zero has no unit, everything else would silently mix quantities.
                (left, _) if next.number.is_zero() && next.unit.is_empty() => left.to_string(),
                (left, right) => {
                    return Err(BranchError::UnitMismatch {
                        left: left.into(),
                        right: right.into(),
                    })
                }
            };
            let number = if sign == '+' {
                total.number.checked_add(next.number)
            } else {
                total.number.checked_sub(next.number)
            };
            total = self.kept(number, unit)?;
        }
        self.depth -= 1;
        Ok(total)
    }

    fn kept(&self, number: Option<Decimal>, unit: String) -> Result<Amount, BranchError> {
        number
            .map(|number| Amount { number, unit })
            .ok_or_else(|| BranchError::Overflow {
                name: self.formula.into(),
            })
    }

    fn product(&mut self) -> Result<Amount, BranchError> {
        let mut total = self.factor()?;
        while let Some(sign) = self.take(&['*', '×', '/', '÷']) {
            let next = self.factor()?;
            let dividing = matches!(sign, '/' | '÷');
            if dividing && next.number.is_zero() {
                return Err(BranchError::DivisionByZero {
                    name: self.formula.into(),
                });
            }
            let money = |unit: &str| CURRENCIES.contains(&unit);
            let unit = match (total.unit.as_str(), next.unit.as_str()) {
                (left, "") => left.to_string(),
                ("", _) if dividing => String::new(),
                ("", right) => right.to_string(),
                (left, right) if left == right && dividing => String::new(),
                (left, right) if money(left) && !money(right) => left.to_string(),
                (left, right) if money(right) && !money(left) && !dividing => right.to_string(),
                (left, right) if money(left) || money(right) => {
                    return Err(BranchError::UnitMismatch {
                        left: left.into(),
                        right: right.into(),
                    })
                }
                (left, _) => left.to_string(),
            };
            let number = if dividing {
                total
                    .number
                    .checked_div(next.number, PLACES, Rounding::HalfEven)
            } else {
                total.number.checked_mul(next.number)
            };
            total = self.kept(number, unit)?;
        }
        Ok(total)
    }

    fn factor(&mut self) -> Result<Amount, BranchError> {
        if self.take(&['-', '−']).is_some() {
            self.depth += 1;
            if self.depth > MAX_DEPTH {
                return Err(self.unreadable());
            }
            let value = self.factor()?;
            self.depth -= 1;
            return Ok(Amount {
                number: value.number.negated(),
                unit: value.unit,
            });
        }
        if self.take(&['(']).is_some() {
            let inner = self.sum()?;
            return match self.take(&[')']) {
                Some(_) => Ok(inner),
                None => Err(self.unreadable()),
            };
        }
        let text = self.rest;
        let used = if let Some(name) = self.names.at_start_of(text) {
            self.rest = text.get(name.len()..).unwrap_or("");
            (self.value)(name)?
        } else {
            let end = text.find(is_operator).unwrap_or(text.len());
            let (word, rest) = text.split_at(end);
            let word = word.trim();
            if word.is_empty() {
                return Err(self.unreadable());
            }
            self.rest = rest;
            let (number, unit) =
                parse_amount(word).ok_or_else(|| BranchError::UnknownName { text: word.into() })?;
            Amount { number, unit }
        };
        if used.unit != "%" {
            return Ok(used);
        }
        let share = used
            .number
            .checked_div(Decimal::from_int(100), PLACES + 2, Rounding::HalfEven);
        self.kept(share, String::new())
    }
}

/// Computes a formula of names, amounts, `+ - * /` and brackets.
pub(super) fn evaluate(
    formula: &str,
    text: &str,
    names: &Names,
    value: &mut dyn FnMut(&str) -> Result<Amount, BranchError>,
) -> Result<Amount, BranchError> {
    let mut parser = Parser {
        formula,
        rest: text,
        names,
        value,
        depth: 0,
    };
    let result = parser.sum()?;
    if !parser.rest.trim().is_empty() {
        return Err(parser.unreadable());
    }
    let rounded = result.number.round(PLACES, Rounding::HalfEven);
    parser.kept(rounded, result.unit)
}

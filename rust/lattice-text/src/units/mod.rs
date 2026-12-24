//! Deterministic checking of units, dimensions and arithmetic in text.
//!
//! [`audit`] finds calculations that a text states, recomputes them and reports each one. It never
//! asks a model and never guesses: a claim is `Verified` only when the units agree and the stated
//! number matches, and anything that cannot be settled is `Undecided`.

mod audit;
mod catalog;
mod compare;
mod dimension;
mod eval;
mod guard;
mod lexer;
mod ratio;
mod totals;

#[cfg(test)]
mod tests;

use serde::{Deserialize, Serialize};

use crate::numeric::{Decimal, Rounding, MAX_SCALE};
use catalog::Unit;
use eval::Quantity;
use ratio::Ratio;

pub use guard::{check_answer, AnswerChecker, CheckSummary};

/// Result of checking one claim.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Verdict {
    Verified,
    Wrong,
    /// The two sides measure different things, such as `5 km + 3 kg`.
    UnitMismatch,
    /// The claim cannot be settled. It has not been checked successfully.
    Undecided,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ClaimKind {
    Equation,
    Conversion,
    Ratio,
    Change,
    Total,
}

/// Why a claim was not verified, or why an expression has no value.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Reason {
    DimensionMismatch {
        left: String,
        right: String,
    },
    /// The unit has more than one size, such as `KB`, or a month counted in days.
    AmbiguousUnit,
    /// A percentage was added to a plain amount.
    AmbiguousPercent,
    /// A temperature scale with its own zero point was multiplied or added.
    AbsoluteTemperature,
    /// The claim sets an exchange rate, price or pack size, which arithmetic cannot check.
    DeclaredRate,
    /// The units fit only if a price or rate is read as "per" something the text leaves out.
    ImpliedRate,
    /// The difference may come from rounding, but it is too large to accept.
    Rounding,
    UnknownUnit(String),
    DivisionByZero,
    Overflow,
    Unsupported,
}

/// One calculation found in the text. `start` and `end` are byte offsets.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Finding {
    pub kind: ClaimKind,
    pub verdict: Verdict,
    pub reason: Option<Reason>,
    pub start: usize,
    pub end: usize,
    pub claim: String,
    /// The recomputed value in `unit`, rounded to at most six fraction digits.
    pub expected: Option<Decimal>,
    pub stated: Option<Decimal>,
    pub unit: Option<String>,
}

/// Checks every calculation in `text`, in reading order.
///
/// Covers equations, unit conversions, shares and changes in percent, and total rows of Markdown
/// tables. Text without such a claim gives an empty list.
pub fn audit(text: &str) -> Vec<Finding> {
    let mut findings = Vec::new();
    let mut offset = 0;
    for line in text.split_inclusive('\n') {
        audit::check_line(line, offset, &mut findings);
        offset += line.len();
    }
    totals::check_tables(text, &mut findings);
    findings.sort_by_key(|finding| (finding.start, finding.end));
    findings
}

fn unit_named(symbol: &str) -> Result<Unit, Reason> {
    let symbol = symbol.trim();
    match catalog::parse_unit(symbol) {
        Some((unit, length)) if length == symbol.len() => Ok(unit),
        _ => Err(Reason::UnknownUnit(symbol.to_string())),
    }
}

/// Converts `value` between two units and rounds the result to `places` fraction digits.
pub fn convert(
    value: Decimal,
    from: &str,
    to: &str,
    places: u32,
    rounding: Rounding,
) -> Result<Decimal, Reason> {
    let (from, to) = (unit_named(from)?, unit_named(to)?);
    if from.dimension != to.dimension {
        return Err(Reason::DimensionMismatch {
            left: from.dimension.to_string(),
            right: to.dimension.to_string(),
        });
    }
    let value = Ratio::try_from(value).map_err(|()| Reason::Overflow)?;
    Quantity::measure(value, Some(&from))?
        .in_unit(Some(&to))
        .and_then(|converted| converted.to_decimal(places.min(MAX_SCALE), rounding))
        .ok_or(Reason::Overflow)
}

/// Evaluates an arithmetic expression with units and returns its value in `unit`.
///
/// An empty `unit` asks for a plain number.
pub fn evaluate(
    expression: &str,
    unit: &str,
    places: u32,
    rounding: Rounding,
) -> Result<Decimal, Reason> {
    let unit = match unit.trim() {
        "" => None,
        symbol => Some(unit_named(symbol)?),
    };
    let result = eval::evaluate(&lexer::tokenize(expression))?;
    let target = unit
        .as_ref()
        .map(|unit| unit.dimension.clone())
        .unwrap_or_default();
    if result.dimension != target {
        return Err(Reason::DimensionMismatch {
            left: result.dimension.to_string(),
            right: target.to_string(),
        });
    }
    result
        .in_unit(unit.as_ref())
        .and_then(|value| value.to_decimal(places.min(MAX_SCALE), rounding))
        .ok_or(Reason::Overflow)
}

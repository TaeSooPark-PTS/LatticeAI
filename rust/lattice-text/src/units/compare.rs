use super::eval::Quantity;
use super::lexer::Literal;
use super::ratio::Ratio;
use super::{ClaimKind, Finding, Reason, Verdict};
use crate::numeric::{Decimal, Rounding};

const REPORTED_PLACES: u32 = 6;

pub struct Outcome {
    pub verdict: Verdict,
    pub reason: Option<Reason>,
    pub expected: Option<Decimal>,
}

impl Outcome {
    fn new(verdict: Verdict, reason: Option<Reason>, expected: Option<Decimal>) -> Self {
        Self {
            verdict,
            reason,
            expected,
        }
    }

    pub fn failed(reason: Reason) -> Self {
        let verdict = match reason {
            Reason::DimensionMismatch { .. } => Verdict::UnitMismatch,
            _ => Verdict::Undecided,
        };
        Self::new(verdict, Some(reason), None)
    }

    pub fn finding(
        self,
        kind: ClaimKind,
        text: &str,
        range: (usize, usize),
        offset: usize,
        stated: Option<&Literal>,
    ) -> Finding {
        Finding {
            kind,
            verdict: self.verdict,
            reason: self.reason,
            start: offset + range.0,
            end: offset + range.1,
            claim: text[range.0..range.1].to_string(),
            expected: self.expected,
            stated: stated.and_then(|literal| report(literal.value)),
            unit: stated.and_then(|literal| Some(literal.unit.as_ref()?.symbol.clone())),
        }
    }
}

pub fn report(value: Ratio) -> Option<Decimal> {
    (0..=REPORTED_PLACES)
        .rev()
        .find_map(|places| value.to_decimal(places, Rounding::HalfUp))
}

pub fn mismatch(left: &Quantity, right: &Quantity) -> Option<Outcome> {
    if left.dimension.comparable(&right.dimension) {
        return None;
    }
    let calendar = left.dimension.has_calendar_month() != right.dimension.has_calendar_month();
    Some(Outcome::failed(if calendar {
        Reason::AmbiguousUnit
    } else if left.implies_rate(right) || right.implies_rate(left) {
        Reason::ImpliedRate
    } else {
        Reason::DimensionMismatch {
            left: left.dimension.to_string(),
            right: right.dimension.to_string(),
        }
    }))
}

/// The size of the last non-zero digit, used for amounts stated as approximate.
fn rounded_step(literal: &Literal) -> Option<Ratio> {
    let ten = Ratio::integer(10);
    let mut step = literal.step;
    while !literal.value.is_zero() {
        let wider = step.mul(ten)?;
        if !literal.value.div(wider)?.is_integer() {
            break;
        }
        step = wider;
    }
    Some(step)
}

fn at_most(left: Ratio, right: Ratio) -> Option<bool> {
    left.compare(right).map(std::cmp::Ordering::is_le)
}

pub fn is_percent(literal: &Literal) -> bool {
    literal
        .unit
        .as_ref()
        .is_some_and(|unit| matches!(unit.symbol.as_str(), "%" | "퍼센트" | "프로" | "percent"))
}

fn judge(actual: Ratio, stated: &Literal, approximate: bool) -> Option<(Verdict, Option<Reason>)> {
    let difference = actual.sub(stated.value)?.abs()?;
    if difference.is_zero() {
        return Some((Verdict::Verified, None));
    }
    let step = if approximate {
        rounded_step(stated)?
    } else {
        stated.step
    };
    if at_most(difference, step.div(Ratio::integer(2))?)? {
        let limit = Ratio::new(if approximate { 5 } else { 1 }, 100)?;
        let close = at_most(difference, actual.abs()?.mul(limit)?)?;
        return Some(if close || is_percent(stated) {
            (Verdict::Verified, None)
        } else {
            (Verdict::Undecided, Some(Reason::Rounding))
        });
    }
    let truncated = at_most(stated.value.abs()?, actual.abs()?)?
        && difference != step
        && at_most(difference, step)?;
    Some(if truncated {
        (Verdict::Undecided, Some(Reason::Rounding))
    } else {
        (Verdict::Wrong, None)
    })
}

/// Compares a computed value with the number the text states.
pub fn against_literal(computed: &Quantity, stated: &Literal, approximate: bool) -> Outcome {
    let quantity = match Quantity::of(stated) {
        Ok(quantity) => quantity,
        Err(reason) => return Outcome::failed(reason),
    };
    if let Some(outcome) = mismatch(computed, &quantity) {
        return outcome;
    }
    let Some(actual) = computed.in_unit(stated.unit.as_ref()) else {
        return Outcome::failed(Reason::Overflow);
    };
    let Some((verdict, reason)) = judge(actual, stated, approximate) else {
        return Outcome::failed(Reason::Overflow);
    };
    if verdict == Verdict::Wrong && (computed.ambiguous || quantity.ambiguous) {
        return Outcome::new(
            Verdict::Undecided,
            Some(Reason::AmbiguousUnit),
            report(actual),
        );
    }
    Outcome::new(verdict, reason, report(actual))
}

/// Compares two expressions that must be exactly equal.
pub fn exactly(left: &Quantity, right: &Quantity) -> Outcome {
    if let Some(outcome) = mismatch(left, right) {
        return outcome;
    }
    let verdict = if left.value == right.value {
        Verdict::Verified
    } else if left.ambiguous || right.ambiguous {
        return Outcome::failed(Reason::AmbiguousUnit);
    } else {
        Verdict::Wrong
    };
    Outcome::new(verdict, None, None)
}

//! What a recorded decision holds, and how its expected result is compared with the real one.
//!
//! Nothing here reads a store or a clock, so the same record always gives the same comparison.

use serde::{Deserialize, Serialize};

use lattice_text::numeric::{parse_numbers, Decimal, Rounding};

pub const MAX_OPTIONS: usize = 12;
pub const MAX_ASSUMPTIONS: usize = 24;
pub const MAX_TEXT: usize = 2_000;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum DecisionError {
    MissingTitle,
    TooFewOptions,
    TooManyOptions,
    UnknownChoice,
    TooManyAssumptions,
    TextTooLong { field: String },
    MissingExpectation,
    ProbabilityOutOfRange,
    UnreadableDay { text: String },
    UnreadableAmount { text: String },
    UnitMismatch { expected: String, actual: String },
    MissingOutcome,
    UnknownAssumption,
}

impl std::fmt::Display for DecisionError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::MissingTitle => f.write_str("a decision needs a title"),
            Self::TooFewOptions => f.write_str("a decision needs at least two different options"),
            Self::TooManyOptions => write!(f, "a decision has at most {MAX_OPTIONS} options"),
            Self::UnknownChoice => f.write_str("the chosen option is not in the list"),
            Self::TooManyAssumptions => {
                write!(f, "a decision has at most {MAX_ASSUMPTIONS} assumptions")
            }
            Self::TextTooLong { field } => {
                write!(f, "`{field}` is longer than {MAX_TEXT} characters")
            }
            Self::MissingExpectation => f.write_str("a decision needs an expected result"),
            Self::ProbabilityOutOfRange => {
                f.write_str("the probability is a whole number from 0 to 100")
            }
            Self::UnreadableDay { text } => write!(f, "`{text}` is not a calendar day"),
            Self::UnreadableAmount { text } => write!(f, "`{text}` is not a single amount"),
            Self::UnitMismatch { expected, actual } => {
                write!(f, "the units differ: expected {expected}, got {actual}")
            }
            Self::MissingOutcome => f.write_str("the actual result is missing"),
            Self::UnknownAssumption => f.write_str("an assumption number is not in the decision"),
        }
    }
}

impl std::error::Error for DecisionError {}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Comparator {
    AtMost,
    AtLeast,
    Equal,
}

impl Comparator {
    fn holds(self, order: std::cmp::Ordering) -> bool {
        match self {
            Self::AtMost => order.is_le(),
            Self::AtLeast => order.is_ge(),
            Self::Equal => order.is_eq(),
        }
    }
}

/// A goal that can be measured. `text` is what the person wrote.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Target {
    Amount {
        comparator: Comparator,
        text: String,
        value: Decimal,
        unit: String,
    },
    Day {
        comparator: Comparator,
        text: String,
        day: String,
    },
}

impl Target {
    /// Reads a day first and an amount second, so `2026년 12월 24일` is never taken for a number.
    pub fn read(comparator: Comparator, text: &str, today: &str) -> Result<Self, DecisionError> {
        let text = text.trim();
        if let Some(day) = parse_day(text, today) {
            return Ok(Self::Day {
                comparator,
                text: text.into(),
                day,
            });
        }
        let (value, unit) = parse_amount(text)
            .ok_or_else(|| DecisionError::UnreadableAmount { text: text.into() })?;
        Ok(Self::Amount {
            comparator,
            text: text.into(),
            value,
            unit,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Expectation {
    pub statement: String,
    /// How sure the person was that the expected result comes true, in percent.
    pub probability: u8,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<Target>,
}

/// The part of a decision that the person writes. It never changes once it is recorded.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DecisionBody {
    pub title: String,
    pub options: Vec<String>,
    pub chosen: usize,
    #[serde(default)]
    pub reason: String,
    #[serde(default)]
    pub assumptions: Vec<String>,
    pub expected: Expectation,
    pub review_on: String,
}

fn tidy(field: &str, text: &str) -> Result<String, DecisionError> {
    let text = text.trim();
    if text.chars().count() > MAX_TEXT {
        return Err(DecisionError::TextTooLong {
            field: field.into(),
        });
    }
    Ok(text.to_string())
}

impl DecisionBody {
    pub fn checked(self, today: &str) -> Result<Self, DecisionError> {
        let title = tidy("title", &self.title)?;
        if title.is_empty() {
            return Err(DecisionError::MissingTitle);
        }
        if self.options.len() > MAX_OPTIONS {
            return Err(DecisionError::TooManyOptions);
        }
        if self.assumptions.len() > MAX_ASSUMPTIONS {
            return Err(DecisionError::TooManyAssumptions);
        }
        let options = self
            .options
            .iter()
            .map(|option| tidy("options", option))
            .collect::<Result<Vec<_>, _>>()?;
        let distinct: std::collections::BTreeSet<&str> = options
            .iter()
            .map(String::as_str)
            .filter(|option| !option.is_empty())
            .collect();
        if options.len() < 2 || distinct.len() != options.len() {
            return Err(DecisionError::TooFewOptions);
        }
        if self.chosen >= options.len() {
            return Err(DecisionError::UnknownChoice);
        }
        let assumptions = self
            .assumptions
            .iter()
            .map(|text| tidy("assumptions", text))
            .collect::<Result<Vec<_>, _>>()?
            .into_iter()
            .filter(|text| !text.is_empty())
            .collect();
        let statement = tidy("expected", &self.expected.statement)?;
        if statement.is_empty() {
            return Err(DecisionError::MissingExpectation);
        }
        if self.expected.probability > 100 {
            return Err(DecisionError::ProbabilityOutOfRange);
        }
        let review_on = parse_day(&self.review_on, today).ok_or(DecisionError::UnreadableDay {
            text: self.review_on.trim().into(),
        })?;
        Ok(Self {
            title,
            options,
            chosen: self.chosen,
            reason: tidy("reason", &self.reason)?,
            assumptions,
            expected: Expectation {
                statement,
                ..self.expected
            },
            review_on,
        })
    }

    pub fn choice(&self) -> &str {
        self.options.get(self.chosen).map_or("", String::as_str)
    }
}

/// What really happened, as the person reports it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReportedOutcome {
    /// The measured result, for a decision with a target.
    #[serde(default)]
    pub actual: String,
    /// Whether the expected result came true, for a decision without a target.
    #[serde(default)]
    pub happened: Option<bool>,
    #[serde(default)]
    pub note: String,
    /// Positions of the assumptions that turned out to be wrong.
    #[serde(default)]
    pub wrong_assumptions: Vec<usize>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Basis {
    Measured,
    Reported,
}

/// The expected result next to the real one.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Comparison {
    pub came_true: bool,
    pub basis: Basis,
    /// Real minus expected: an amount in the unit of the target, or a number of days.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub difference: Option<Decimal>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub difference_percent: Option<Decimal>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub actual_value: Option<String>,
    pub wrong_assumptions: Vec<usize>,
}

pub fn compare(
    body: &DecisionBody,
    outcome: &ReportedOutcome,
    today: &str,
) -> Result<Comparison, DecisionError> {
    tidy("actual", &outcome.actual)?;
    tidy("note", &outcome.note)?;
    let mut wrong = outcome.wrong_assumptions.clone();
    wrong.sort_unstable();
    wrong.dedup();
    if wrong.iter().any(|index| *index >= body.assumptions.len()) {
        return Err(DecisionError::UnknownAssumption);
    }
    let actual = outcome.actual.trim();
    let Some(target) = &body.expected.target else {
        return Ok(Comparison {
            came_true: outcome.happened.ok_or(DecisionError::MissingOutcome)?,
            basis: Basis::Reported,
            difference: None,
            difference_percent: None,
            actual_value: (!actual.is_empty()).then(|| actual.to_string()),
            wrong_assumptions: wrong,
        });
    };
    if actual.is_empty() {
        return Err(DecisionError::MissingOutcome);
    }
    match target {
        Target::Amount {
            comparator,
            value,
            unit,
            ..
        } => {
            let unreadable = || DecisionError::UnreadableAmount {
                text: actual.into(),
            };
            let (real, real_unit) = parse_amount(actual).ok_or_else(unreadable)?;
            if !real_unit.is_empty() && !unit.is_empty() && &real_unit != unit {
                return Err(DecisionError::UnitMismatch {
                    expected: unit.clone(),
                    actual: real_unit,
                });
            }
            let difference = real.checked_sub(*value).ok_or_else(unreadable)?;
            Ok(Comparison {
                came_true: comparator.holds(real.cmp(value)),
                basis: Basis::Measured,
                difference: Some(difference),
                difference_percent: crate::scenario::percent_change(
                    value.abs(),
                    value.abs().checked_add(difference).ok_or_else(unreadable)?,
                    1,
                )
                .ok()
                .flatten(),
                actual_value: Some(real.to_string()),
                wrong_assumptions: wrong,
            })
        }
        Target::Day {
            comparator, day, ..
        } => {
            let unreadable = || DecisionError::UnreadableDay {
                text: actual.into(),
            };
            let real = parse_day(actual, today).ok_or_else(unreadable)?;
            let days = day_number(&real)
                .zip(day_number(day))
                .map(|(real, expected)| real - expected)
                .ok_or_else(unreadable)?;
            Ok(Comparison {
                came_true: comparator.holds(real.cmp(day)),
                basis: Basis::Measured,
                difference: Some(Decimal::from_int(days)),
                difference_percent: None,
                actual_value: Some(real),
                wrong_assumptions: wrong,
            })
        }
    }
}

/// One amount with its unit, such as `1,250만 원`, `₩12,500,000`, `35%` or `-3.5 kg`.
pub fn parse_amount(text: &str) -> Option<(Decimal, String)> {
    let trimmed = text.trim();
    let (prefix, rest) = ["₩", "$", "€", "¥"]
        .iter()
        .find_map(|sign| trimmed.strip_prefix(sign).map(|rest| (*sign, rest)))
        .unwrap_or(("", trimmed));
    let rest = rest.trim();
    let mentions = parse_numbers(rest);
    let [amount] = mentions.as_slice() else {
        return None;
    };
    if amount.start != 0 {
        return None;
    }
    let suffix = rest.get(amount.end..)?.trim();
    if suffix.chars().count() > 12 || (!prefix.is_empty() && !suffix.is_empty()) {
        return None;
    }
    let unit = if prefix.is_empty() { suffix } else { prefix };
    let unit = match unit.to_lowercase().as_str() {
        "원" | "krw" | "₩" => "KRW".to_string(),
        "달러" | "usd" | "$" => "USD".to_string(),
        "유로" | "eur" | "€" => "EUR".to_string(),
        "퍼센트" | "프로" | "%" => "%".to_string(),
        other => other.to_string(),
    };
    Some((amount.value.round(6, Rounding::HalfEven)?, unit))
}

/// Days since 1970-01-01 of a `YYYY-MM-DD` day.
pub(crate) fn day_number(iso: &str) -> Option<i64> {
    let mut parts = iso.split('-');
    let year = parts.next()?.parse().ok()?;
    let month = parts.next()?.parse().ok()?;
    let day = parts.next()?.parse().ok()?;
    Some(lattice_base::pytext::days_from_civil(year, month, day))
}

fn number_before<'a>(text: &'a str, marks: &[char]) -> Option<(u32, &'a str)> {
    let end = text.find(|c: char| !c.is_ascii_digit())?;
    let rest = text.get(end..)?.trim_start();
    let rest = rest.strip_prefix(marks)?.trim_start();
    Some((text.get(..end)?.parse().ok()?, rest))
}

/// The day a person wrote, as `YYYY-MM-DD`. A day without a year is the next one from `today`.
///
/// Reads `2026년 12월 24일`, `12월 24일`, `2026-12-24`, `2026. 12. 24.` and `2026/12/24`.
pub fn parse_day(text: &str, today: &str) -> Option<String> {
    let text = text.trim();
    let calendar = |year: i64, month: u32, day: u32| {
        if !(1900..=9999).contains(&year) || !(1..=12).contains(&month) || !(1..=31).contains(&day)
        {
            return None;
        }
        let number = lattice_base::pytext::days_from_civil(year, month, day);
        (lattice_base::pytime::civil_from_days(number) == (year, month, day))
            .then(|| format!("{year:04}-{month:02}-{day:02}"))
    };
    if let Some((first, rest)) = number_before(text, &['월']) {
        let day = rest.strip_suffix('일')?.trim().parse().ok()?;
        let year: i64 = today.get(..4)?.parse().ok()?;
        return calendar(year, first, day)
            .filter(|found| found.as_str() >= today.get(..10).unwrap_or(today))
            .or_else(|| calendar(year + 1, first, day));
    }
    let (year, rest) = number_before(text, &['년', '-', '.', '/'])?;
    let (month, rest) = number_before(rest, &['월', '-', '.', '/'])?;
    let day = rest
        .strip_suffix(['일', '.'])
        .unwrap_or(rest)
        .trim()
        .parse()
        .ok()?;
    calendar(i64::from(year), month, day)
}

#[cfg(test)]
#[path = "decision_tests.rs"]
mod tests;

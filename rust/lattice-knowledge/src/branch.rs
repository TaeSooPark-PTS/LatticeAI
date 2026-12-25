//! A what-if branch: values that could be different, and what follows from them.
//!
//! A branch is a calculation of its own. It gets text and a start day, returns both worlds side
//! by side, and has no way to reach the graph.

use std::collections::{BTreeSet, HashMap};

use serde::{Deserialize, Serialize};

use crate::decision::{day_number, parse_amount, parse_day};
use crate::scenario::percent_change;
use formula::{Amount, Names};
use lattice_base::pytime::civil_from_days;
use lattice_text::numeric::{Decimal, Rounding};

mod formula;

pub const MAX_ENTRIES: usize = 64;
const MAX_NAME: usize = 80;
const MAX_FORMULA: usize = 500;
const MAX_DAYS: i64 = 36_500;
const PLACES: u32 = 6;
/// Names that stand for the days from the first start to the last end of the schedule.
const SPAN: [&str; 2] = ["총 기간", "total days"];

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum BranchError {
    Empty,
    TooMany,
    MissingName,
    NameTaken { name: String },
    UnreadableAmount { text: String },
    UnreadableDay { text: String },
    UnreadableFormula { name: String },
    UnknownName { text: String },
    Circular { name: String },
    UnitMismatch { left: String, right: String },
    DivisionByZero { name: String },
    Overflow { name: String },
    NotADuration { name: String },
}

impl std::fmt::Display for BranchError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Empty => f.write_str("the branch changes nothing"),
            Self::TooMany => write!(f, "a branch has at most {MAX_ENTRIES} entries of a kind"),
            Self::MissingName => f.write_str("a name is missing"),
            Self::NameTaken { name } => write!(f, "the name `{name}` is used twice"),
            Self::UnreadableAmount { text } => write!(f, "`{text}` is not a single amount"),
            Self::UnreadableDay { text } => write!(f, "`{text}` is not a calendar day"),
            Self::UnreadableFormula { name } => write!(f, "the formula of `{name}` is unclear"),
            Self::UnknownName { text } => write!(f, "`{text}` is not a known name"),
            Self::Circular { name } => write!(f, "`{name}` depends on itself"),
            Self::UnitMismatch { left, right } => write!(f, "units differ: {left} and {right}"),
            Self::DivisionByZero { name } => write!(f, "`{name}` divides by zero"),
            Self::Overflow { name } => write!(f, "`{name}` is too large"),
            Self::NotADuration { name } => write!(f, "`{name}` needs a number of days"),
        }
    }
}

impl std::error::Error for BranchError {}

/// A value today and, if the branch changes it, the value it would have.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Variable {
    pub name: String,
    pub base: String,
    #[serde(default)]
    pub changed: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Formula {
    pub name: String,
    pub expression: String,
}

/// Work of a number of calendar days. It starts after every task it waits for.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Task {
    pub name: String,
    /// A number, a name or a formula, such as `10일` or `분량 / 하루 분량`.
    pub days: String,
    #[serde(default)]
    pub after: Vec<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Branch {
    #[serde(default)]
    pub variables: Vec<Variable>,
    #[serde(default)]
    pub formulas: Vec<Formula>,
    #[serde(default)]
    pub tasks: Vec<Task>,
    /// First day of the schedule. Needed only when there are tasks.
    #[serde(default)]
    pub start: String,
    /// Graph nodes that the branch takes to be wrong.
    #[serde(default)]
    pub assumed_false: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Effect {
    pub name: String,
    pub unit: String,
    pub base: Decimal,
    pub changed: Decimal,
    pub difference: Decimal,
    pub percent: Option<Decimal>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Shift {
    pub name: String,
    pub base_start: String,
    pub base_end: String,
    pub changed_start: String,
    pub changed_end: String,
    /// How many days later it ends in the branch.
    pub days: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Outcome {
    pub effects: Vec<Effect>,
    pub schedule: Vec<Shift>,
}

struct World<'a> {
    branch: &'a Branch,
    names: &'a Names,
    changed: bool,
    first_day: i64,
    known: HashMap<String, Amount>,
    spans: HashMap<String, (i64, i64)>,
    open: Vec<String>,
}

impl World<'_> {
    /// Runs `work` for a name and refuses to come back to the same name on the way.
    fn guarded<T>(
        &mut self,
        name: &str,
        work: impl FnOnce(&mut Self) -> Result<T, BranchError>,
    ) -> Result<T, BranchError> {
        if self.open.iter().any(|open| open == name) {
            return Err(BranchError::Circular { name: name.into() });
        }
        self.open.push(name.into());
        let result = work(self);
        self.open.pop();
        result
    }

    fn value(&mut self, name: &str) -> Result<Amount, BranchError> {
        if let Some(known) = self.known.get(name) {
            return Ok(known.clone());
        }
        let branch = self.branch;
        let found = self.guarded(name, |world| {
            if let Some(variable) = branch.variables.iter().find(|v| v.name.trim() == name) {
                let use_changed = world.changed && !variable.changed.trim().is_empty();
                let text = if use_changed {
                    &variable.changed
                } else {
                    &variable.base
                };
                let (number, unit) = parse_amount(text)
                    .or_else(|| Some((Decimal::parse(text)?, String::new())))
                    .ok_or_else(|| BranchError::UnreadableAmount { text: text.clone() })?;
                return Ok(Amount { number, unit });
            }
            if let Some(formula) = branch.formulas.iter().find(|f| f.name.trim() == name) {
                return formula::evaluate(name, &formula.expression, world.names, &mut |used| {
                    world.value(used)
                });
            }
            let (first, last) = world.whole_span()?;
            Ok(Amount {
                number: Decimal::from_int(last - first + 1),
                unit: "일".into(),
            })
        })?;
        self.known.insert(name.into(), found.clone());
        Ok(found)
    }

    fn whole_span(&mut self) -> Result<(i64, i64), BranchError> {
        let branch = self.branch;
        let mut whole: Option<(i64, i64)> = None;
        for task in &branch.tasks {
            let (start, end) = self.span(task.name.trim())?;
            whole = Some(whole.map_or((start, end), |(a, b)| (a.min(start), b.max(end))));
        }
        whole.ok_or_else(|| BranchError::UnknownName {
            text: SPAN[0].into(),
        })
    }

    /// First and last day of a task.
    fn span(&mut self, name: &str) -> Result<(i64, i64), BranchError> {
        if let Some(known) = self.spans.get(name) {
            return Ok(*known);
        }
        let branch = self.branch;
        let task = branch
            .tasks
            .iter()
            .find(|task| task.name.trim() == name)
            .ok_or_else(|| BranchError::UnknownName { text: name.into() })?;
        let span = self.guarded(name, |world| {
            let mut start = world.first_day;
            for before in &task.after {
                start = start.max(world.span(before.trim())?.1 + 1);
            }
            let length =
                formula::evaluate(name, &task.days, world.names, &mut |used| world.value(used))?;
            let days = whole_days(&length)
                .ok_or_else(|| BranchError::NotADuration { name: name.into() })?;
            Ok((start, start + days - 1))
        })?;
        self.spans.insert(name.into(), span);
        Ok(span)
    }
}

/// Calendar days of an amount, a started day counted whole.
fn whole_days(length: &Amount) -> Option<i64> {
    let per = match length.unit.as_str() {
        "" | "일" | "day" | "days" => 1,
        "주" | "주일" | "week" | "weeks" => 7,
        _ => return None,
    };
    let days = length.number.checked_mul(Decimal::from_int(per))?;
    let down = days.round(0, Rounding::Down)?;
    let up = i64::from(days > down);
    let days = i64::try_from(down.mantissa()).ok()?.checked_add(up)?;
    (1..=MAX_DAYS).contains(&days).then_some(days)
}

fn iso(day: i64) -> String {
    let (year, month, date) = civil_from_days(day);
    format!("{year:04}-{month:02}-{date:02}")
}

fn names_of(branch: &Branch) -> Result<Names, BranchError> {
    if [
        branch.variables.len(),
        branch.formulas.len(),
        branch.tasks.len(),
        branch.assumed_false.len(),
    ]
    .iter()
    .any(|count| *count > MAX_ENTRIES)
    {
        return Err(BranchError::TooMany);
    }
    let values = branch
        .variables
        .iter()
        .map(|variable| variable.name.trim())
        .chain(branch.formulas.iter().map(|formula| formula.name.trim()));
    let tasks = branch.tasks.iter().map(|task| task.name.trim());
    let mut seen: BTreeSet<&str> = SPAN.into_iter().collect();
    for name in values.clone().chain(tasks) {
        if name.is_empty() || name.chars().count() > MAX_NAME {
            return Err(BranchError::MissingName);
        }
        if !seen.insert(name) {
            return Err(BranchError::NameTaken { name: name.into() });
        }
    }
    let formulas = branch.formulas.iter().map(|f| (&f.name, &f.expression));
    for (name, text) in formulas.chain(branch.tasks.iter().map(|t| (&t.name, &t.days))) {
        if text.chars().count() > MAX_FORMULA {
            return Err(BranchError::UnreadableFormula { name: name.clone() });
        }
    }
    Ok(Names::new(values.chain(SPAN)))
}

fn effect(name: &str, base: &Amount, changed: &Amount) -> Result<Effect, BranchError> {
    if base.unit != changed.unit {
        return Err(BranchError::UnitMismatch {
            left: base.unit.clone(),
            right: changed.unit.clone(),
        });
    }
    let too_large = || BranchError::Overflow { name: name.into() };
    Ok(Effect {
        name: name.into(),
        unit: base.unit.clone(),
        base: base.number,
        changed: changed.number,
        difference: changed
            .number
            .checked_sub(base.number)
            .ok_or_else(too_large)?,
        percent: percent_change(base.number, changed.number, 2).unwrap_or(None),
    })
}

/// Computes the world as it is and the world of the branch, and compares them.
pub fn simulate(branch: &Branch, today: &str) -> Result<Outcome, BranchError> {
    if branch.variables.is_empty() && branch.tasks.is_empty() && branch.assumed_false.is_empty() {
        return Err(BranchError::Empty);
    }
    let names = names_of(branch)?;
    let first_day = if branch.tasks.is_empty() {
        0
    } else {
        parse_day(&branch.start, today)
            .and_then(|day| day_number(&day))
            .ok_or_else(|| BranchError::UnreadableDay {
                text: branch.start.clone(),
            })?
    };
    let world = |changed| World {
        branch,
        names: &names,
        changed,
        first_day,
        known: HashMap::new(),
        spans: HashMap::new(),
        open: Vec::new(),
    };
    let (mut base, mut other) = (world(false), world(true));
    let values = branch.variables.iter().map(|v| v.name.trim());
    let effects = values
        .chain(branch.formulas.iter().map(|f| f.name.trim()))
        .map(|name| effect(name, &base.value(name)?, &other.value(name)?))
        .collect::<Result<Vec<_>, _>>()?;
    let schedule = branch
        .tasks
        .iter()
        .map(|task| {
            let name = task.name.trim();
            let (base, changed) = (base.span(name)?, other.span(name)?);
            Ok(Shift {
                name: name.into(),
                base_start: iso(base.0),
                base_end: iso(base.1),
                changed_start: iso(changed.0),
                changed_end: iso(changed.1),
                days: changed.1 - base.1,
            })
        })
        .collect::<Result<Vec<_>, _>>()?;
    Ok(Outcome { effects, schedule })
}

#[cfg(test)]
mod tests;

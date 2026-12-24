//! Appointments: is there a time for all of them, and if not, what is in the way?

use std::collections::HashMap;

use lattice_pack_sdk::{ErrorCode, Host, PackError, PackResult};
use num_traits::ToPrimitive;
use serde::{Deserialize, Serialize};

use crate::check::Result;
use crate::number::Number;
use crate::problem::{Problem, Rule, Sort, Term, Value, Variable};
use crate::solve::{Answer, Reason, Session};
use crate::time::{minutes, text};

/// Most rules that one question may become.
const MAX_RULES: usize = 20_000;

#[derive(Debug, Deserialize)]
struct ItemInput {
    name: String,
    minutes: i64,
    /// People, rooms and things that can only be at one item at a time.
    #[serde(default)]
    needs: Vec<String>,
    #[serde(default)]
    after: Vec<String>,
    #[serde(default)]
    earliest: Option<String>,
    #[serde(default)]
    latest_end: Option<String>,
}

#[derive(Debug, Deserialize)]
struct BusyInput {
    who: String,
    from: String,
    until: String,
}

#[derive(Debug, Deserialize)]
pub struct ScheduleInput {
    from: String,
    until: String,
    #[serde(default = "usual_step")]
    step_minutes: i64,
    items: Vec<ItemInput>,
    #[serde(default)]
    busy: Vec<BusyInput>,
}

fn usual_step() -> i64 {
    15
}

#[derive(Debug, Serialize)]
struct Placed {
    name: String,
    start: String,
    end: String,
}

/// A demand that is part of a conflict.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Demand {
    kind: &'static str,
    items: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    who: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    from: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    until: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct Scheduled {
    result: Result,
    #[serde(skip_serializing_if = "Option::is_none")]
    reason: Option<Reason>,
    #[serde(skip_serializing_if = "Option::is_none")]
    schedule: Option<Vec<Placed>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    conflict: Option<Vec<Demand>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    smallest: Option<bool>,
}

fn moment(value: &str, at: impl Into<String>) -> PackResult<i64> {
    minutes(value)
        .ok_or_else(|| PackError::invalid("needs a date and time such as 2026-03-02T09:00").at(at))
}

fn number(value: i64) -> Term {
    Term::Number(Number::from_integer(value.into()))
}

struct Builder {
    begin: i64,
    step: i64,
    rules: Vec<Rule>,
    demands: Vec<Demand>,
}

impl Builder {
    /// Start of an item in minutes after the beginning.
    fn start(&self, item: usize) -> Term {
        Term::times(number(self.step), Term::Variable(item))
    }

    fn end(&self, item: usize, length: i64) -> Term {
        Term::Sum(vec![self.start(item), number(length)])
    }

    fn since(&self, moment: i64) -> Term {
        number(moment - self.begin)
    }

    fn add(&mut self, term: Term, demand: Demand) -> PackResult<()> {
        if self.rules.len() >= MAX_RULES {
            return Err(PackError::new(
                ErrorCode::LimitExceeded,
                "too many items share the same people",
            )
            .at("/items"));
        }
        self.rules.push(Rule {
            name: self.rules.len().to_string(),
            term,
        });
        self.demands.push(demand);
        Ok(())
    }
}

fn build(input: &ScheduleInput) -> PackResult<(Problem, Vec<Demand>, i64)> {
    let begin = moment(&input.from, "/from")?;
    let finish = moment(&input.until, "/until")?;
    if finish <= begin {
        return Err(PackError::invalid("has to be after `from`").at("/until"));
    }
    let mut places = HashMap::new();
    for (place, item) in input.items.iter().enumerate() {
        if places.insert(item.name.as_str(), place).is_some() {
            return Err(
                PackError::invalid("this name is used twice").at(format!("/items/{place}/name"))
            );
        }
    }
    let mut builder = Builder {
        begin,
        step: input.step_minutes,
        rules: Vec::new(),
        demands: Vec::new(),
    };
    let named = |kind, items: &[&ItemInput]| Demand {
        kind,
        items: items.iter().map(|item| item.name.clone()).collect(),
        ..Demand::default()
    };
    for (place, item) in input.items.iter().enumerate() {
        let here = |field: &str| format!("/items/{place}/{field}");
        let earliest = match &item.earliest {
            Some(earliest) => moment(earliest, here("earliest"))?.max(begin),
            None => begin,
        };
        let latest = match &item.latest_end {
            Some(latest) => moment(latest, here("latest_end"))?.min(finish),
            None => finish,
        };
        let inside = Term::And(vec![
            Term::less_equal(builder.since(earliest), builder.start(place)),
            Term::less_equal(builder.end(place, item.minutes), builder.since(latest)),
        ]);
        let demand = Demand {
            from: Some(text(earliest)),
            until: Some(text(latest)),
            ..named("window", &[item])
        };
        builder.add(inside, demand)?;
        for (number, before) in item.after.iter().enumerate() {
            let at = here(&format!("after/{number}"));
            let other = *places
                .get(before.as_str())
                .ok_or_else(|| PackError::invalid("there is no such item").at(at))?;
            let first = &input.items[other];
            let term = Term::less_equal(builder.end(other, first.minutes), builder.start(place));
            builder.add(term, named("order", &[first, item]))?;
        }
        for (other, first) in input.items[..place].iter().enumerate() {
            let Some(who) = item.needs.iter().find(|who| first.needs.contains(who)) else {
                continue;
            };
            let apart = Term::Or(vec![
                Term::less_equal(builder.end(other, first.minutes), builder.start(place)),
                Term::less_equal(builder.end(place, item.minutes), builder.start(other)),
            ]);
            let demand = Demand {
                who: Some(who.clone()),
                ..named("shared", &[first, item])
            };
            builder.add(apart, demand)?;
        }
    }
    for (number, busy) in input.busy.iter().enumerate() {
        let from = moment(&busy.from, format!("/busy/{number}/from"))?;
        let until = moment(&busy.until, format!("/busy/{number}/until"))?;
        if until <= from {
            let at = format!("/busy/{number}/until");
            return Err(PackError::invalid("has to be after `from`").at(at));
        }
        for (place, item) in input.items.iter().enumerate() {
            if !item.needs.contains(&busy.who) {
                continue;
            }
            let around = Term::Or(vec![
                Term::less_equal(builder.end(place, item.minutes), builder.since(from)),
                Term::less_equal(builder.since(until), builder.start(place)),
            ]);
            let demand = Demand {
                who: Some(busy.who.clone()),
                from: Some(text(from)),
                until: Some(text(until)),
                ..named("busy", &[item])
            };
            builder.add(around, demand)?;
        }
    }
    let variables = input
        .items
        .iter()
        .map(|item| Variable {
            name: item.name.clone(),
            sort: Sort::Whole,
            least: None,
            most: None,
        })
        .collect();
    let problem = Problem {
        variables,
        rules: builder.rules,
    };
    Ok((problem, builder.demands, begin))
}

/// Finds times for all items, or the demands that cannot all be met.
pub fn schedule(
    host: &dyn Host,
    session: &Session,
    input: &ScheduleInput,
) -> PackResult<Scheduled> {
    let (problem, demands, begin) = build(input)?;
    let mut scheduled = Scheduled {
        result: Result::Unknown,
        reason: None,
        schedule: None,
        conflict: None,
        smallest: None,
    };
    match session.ask(host, &problem)? {
        Answer::Unknown(reason) => scheduled.reason = Some(reason),
        Answer::Possible(values) => {
            let mut placed = Vec::with_capacity(values.len());
            for (item, value) in input.items.iter().zip(&values) {
                let steps = match value {
                    Value::Number(number) => number.to_integer().to_i64(),
                    Value::Bool(_) => None,
                }
                .ok_or_else(|| PackError::internal("a time is out of range"))?;
                let start = begin + steps * input.step_minutes;
                placed.push((start, item));
            }
            placed.sort_by_key(|(start, _)| *start);
            scheduled.result = Result::Possible;
            scheduled.schedule = Some(
                placed
                    .into_iter()
                    .map(|(start, item)| Placed {
                        name: item.name.clone(),
                        start: text(start),
                        end: text(start + item.minutes),
                    })
                    .collect(),
            );
        }
        Answer::Impossible { parts, smallest } => {
            scheduled.result = Result::Contradiction;
            scheduled.smallest = Some(smallest);
            scheduled.conflict = Some(
                parts
                    .iter()
                    .filter_map(|part| part.name.parse::<usize>().ok())
                    .filter_map(|place| demands.get(place).cloned())
                    .collect(),
            );
        }
    }
    Ok(scheduled)
}

//! How the results of rules are put into words.

use arrow::datatypes::DataType;
use data_parquet::schema::position;
use lattice_pack_sdk::PackResult;
use serde_json::Value;

use crate::issues::share;
use crate::message::{count, percent, rows, say, Message};
use crate::number::shown;
use crate::rules::{Checked, Count, Demand, Order, Rule, HOUR};
use crate::table::Table;

impl Order {
    fn sign(self) -> &'static str {
        match self {
            Self::Eq => "=",
            Self::Ne => "≠",
            Self::Lt => "<",
            Self::Le => "≤",
            Self::Gt => ">",
            Self::Ge => "≥",
        }
    }
}

/// The result of a rule from its counts.
pub fn result(
    rule: &Rule,
    index: usize,
    (table, length): (&Table<'_>, u64),
    mut count: Count,
    now_ms: u64,
) -> PackResult<Checked> {
    let mut newest = None;
    if let Demand::Fresh {
        column,
        max_age_hours,
    } = &rule.demand
    {
        let data_type = table
            .schema()
            .field(position(table.schema(), column)?)
            .data_type()
            .clone();
        // WHY: a date stands for the whole day, so its age counts from the end of that day.
        let day = if matches!(data_type, DataType::Date32 | DataType::Date64) {
            24.0
        } else {
            0.0
        };
        let age = count
            .newest
            .map(|newest| (now_ms as f64 - newest) / HOUR - day);
        count.failed = u64::from(age.is_none_or(|age| age > *max_age_hours));
        newest = count
            .newest
            .map(|newest| shown(newest, &data_type))
            .transpose()?;
    }
    let whole_table = matches!(rule.demand, Demand::RowCount { .. } | Demand::Fresh { .. });
    let part = if whole_table {
        count.failed as f64
    } else {
        share(count.failed, count.checked)
    };
    let exact = count.failed as f64 / count.checked.max(1) as f64;
    let passed = count.failed == 0 || !whole_table && exact <= rule.max_share;
    let message = message(rule, &count, length, newest.as_ref());
    Ok(Checked {
        rule: index,
        kind: kind(&rule.demand),
        name: rule.name.clone(),
        table: table.name.clone(),
        severity: rule.severity,
        passed,
        checked: count.checked,
        failed: count.failed,
        share: part,
        examples: count.examples,
        message,
    })
}

fn kind(demand: &Demand) -> &'static str {
    match demand {
        Demand::NotNull { .. } => "not_null",
        Demand::Range { .. } => "range",
        Demand::OneOf { .. } => "one_of",
        Demand::Pattern { .. } => "pattern",
        Demand::Length { .. } => "length",
        Demand::Condition { .. } => "condition",
        Demand::Compare { .. } => "compare",
        Demand::Unique { .. } => "unique",
        Demand::References { .. } => "references",
        Demand::RowCount { .. } => "row_count",
        Demand::Fresh { .. } => "fresh",
    }
}

fn message(rule: &Rule, found: &Count, length: u64, newest: Option<&Value>) -> Message {
    match &rule.demand {
        Demand::RowCount { .. } => {
            return say(
                format!("The table has {}.", rows(length)),
                format!("표에 {}개 행이 있습니다.", count(length)),
            );
        }
        Demand::Fresh { column, .. } => {
            return match newest {
                Some(Value::String(newest)) => say(
                    format!("The newest `{column}` is {newest}."),
                    format!("가장 최근 `{column}` 값은 {newest}입니다."),
                ),
                _ => say(
                    format!("`{column}` has no date up to now."),
                    format!("`{column}`에 지금까지의 날짜가 없습니다."),
                ),
            };
        }
        _ => {}
    }
    if found.failed == 0 {
        return say(
            format!("Every row meets the rule: {}.", rows(found.checked)),
            format!("{}개 행이 모두 규칙에 맞습니다.", count(found.checked)),
        );
    }
    let part = percent(found.failed as f64 / found.checked.max(1) as f64);
    let (en, ko) = match &rule.demand {
        Demand::NotNull { column } => (
            format!("No value in `{column}`"),
            format!("`{column}` 값이 빈 행"),
        ),
        Demand::Unique { columns } => {
            let names = columns.join(", ");
            (
                format!("`{names}` of an earlier row again"),
                format!("앞선 행과 `{names}` 값이 겹치는 행"),
            )
        }
        Demand::References {
            columns, to_table, ..
        } => {
            let names = columns.join(", ");
            (
                format!("`{names}` that `{to_table}` does not have"),
                format!("`{names}` 값이 `{to_table}`에 없는 행"),
            )
        }
        Demand::Compare { left, op, right } => (
            format!("Not `{left}` {} `{right}`", op.sign()),
            format!("`{left}` {} `{right}` 조건에 맞지 않는 행", op.sign()),
        ),
        Demand::Range { column, .. } => (
            format!("`{column}` outside the range"),
            format!("`{column}` 값이 범위를 벗어난 행"),
        ),
        Demand::OneOf { column, .. } => (
            format!("`{column}` that is not in the list"),
            format!("`{column}` 값이 목록에 없는 행"),
        ),
        Demand::Pattern { column, .. } => (
            format!("`{column}` of another form"),
            format!("`{column}` 형식이 다른 행"),
        ),
        Demand::Length { column, .. } => (
            format!("`{column}` that is too short or too long"),
            format!("`{column}` 길이가 맞지 않는 행"),
        ),
        _ => (
            "Condition not met".to_string(),
            "조건에 맞지 않는 행".to_string(),
        ),
    };
    say(
        format!("{en}: {} ({part}).", rows(found.failed)),
        format!("{ko}: {}개({part}).", count(found.failed)),
    )
}

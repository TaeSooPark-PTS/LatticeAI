//! The action `pivot`: a table of aggregates with labels on both sides.
//!
//! Totals are computed from the rows and not from the cells, so averages, medians and distinct
//! counts are right on every level.

use std::collections::HashMap;

use data_parquet::value::Rows;
use lattice_pack_sdk::{ErrorCode, Host, Outcome, PackError, PackResult};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::engine::{quoted, Session};
use crate::plan::{self, Axis, Filter, Fragment, Measure, Show};
use crate::query::{collect, Limits, Origin};
use crate::run::run;

/// Most cells in one answer.
const MOST_CELLS: usize = 100_000;

fn yes() -> bool {
    true
}

fn default_columns() -> usize {
    50
}

fn default_rows() -> usize {
    200
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PivotInput {
    #[serde(default)]
    pub names: Vec<String>,
    pub table: String,
    #[serde(default)]
    pub rows: Vec<Axis>,
    #[serde(default)]
    pub columns: Vec<Axis>,
    pub values: Vec<Measure>,
    #[serde(default)]
    pub filters: Vec<Filter>,
    #[serde(default)]
    pub sort: Sort,
    #[serde(default = "yes")]
    pub totals: bool,
    #[serde(default = "default_columns")]
    pub max_columns: usize,
    #[serde(default = "default_rows")]
    pub max_rows: usize,
    #[serde(default)]
    pub offset: usize,
}

/// Orders the rows by their labels, or by the total of one measure.
#[derive(Debug, Clone, Copy, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Sort {
    #[serde(default)]
    pub value: Option<usize>,
    #[serde(default)]
    pub descending: bool,
}

#[derive(Serialize)]
struct PivotOutput<'a> {
    row_fields: Vec<&'a str>,
    column_fields: Vec<&'a str>,
    values: Vec<String>,
    column_keys: Vec<Value>,
    rows: Vec<Line>,
    #[serde(skip_serializing_if = "Option::is_none")]
    column_totals: Option<Vec<Vec<Value>>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    grand_total: Option<Vec<Value>>,
    total_rows: u64,
    truncated: bool,
    sql: String,
    params: Vec<Value>,
    sources: Vec<Origin<'a>>,
}

#[derive(Debug, Serialize)]
struct Line {
    key: Value,
    /// One list of measures for every column key.
    cells: Vec<Vec<Value>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    total: Option<Vec<Value>>,
}

/// The pieces that every statement of one pivot table shares.
struct Parts {
    /// Selects the labels as `r0`, `c0` and the measured columns as `v0`, with the filters.
    source: Fragment,
    rows: Vec<String>,
    columns: Vec<String>,
    aggregates: Vec<String>,
    readable: String,
}

pub fn pivot(host: &dyn Host, session: &mut Session, input: &PivotInput) -> PackResult<Outcome> {
    let parts = parts(session, input)?;
    let across = across(host, session, input, &parts)?;
    let most_rows = input
        .max_rows
        .min(MOST_CELLS / (across.keys.len().max(1) * input.values.len().max(1)));
    let (total_rows, keys) = down(host, session, input, &parts, most_rows)?;
    let lines = cells(host, session, input, &parts, &across, keys, most_rows)?;
    let shown = input.offset as u64 + lines.len() as u64;
    let shown_total = |total: &[Value]| {
        input
            .values
            .iter()
            .enumerate()
            .map(|(index, measure)| match measure.show {
                Show::Value => total[index].clone(),
                Show::RowPercent => percent(&total[index], &total[index]),
                Show::ColumnPercent | Show::TotalPercent => {
                    percent(&total[index], &across.grand[index])
                }
            })
            .collect::<Vec<_>>()
    };
    let column_totals = across
        .totals
        .iter()
        .map(|total| {
            input
                .values
                .iter()
                .enumerate()
                .map(|(index, measure)| match measure.show {
                    Show::Value => total[index].clone(),
                    Show::ColumnPercent => percent(&total[index], &total[index]),
                    Show::RowPercent | Show::TotalPercent => {
                        percent(&total[index], &across.grand[index])
                    }
                })
                .collect()
        })
        .collect();
    Outcome::of(&PivotOutput {
        row_fields: input.rows.iter().map(Axis::label).collect(),
        column_fields: input.columns.iter().map(Axis::label).collect(),
        values: input.values.iter().map(Measure::label).collect(),
        column_totals: input.totals.then_some(column_totals),
        grand_total: input.totals.then(|| shown_total(&across.grand)),
        rows: lines,
        total_rows,
        truncated: shown < total_rows,
        sql: parts.readable,
        params: parts.source.params,
        sources: vec![Origin::from(session.table(&input.table)?)],
        column_keys: across.keys,
    })
}

fn parts(session: &Session, input: &PivotInput) -> PackResult<Parts> {
    if let Some(value) = input.sort.value {
        if value >= input.values.len() {
            return Err(PackError::invalid("there is no such value to sort by").at("/sort/value"));
        }
    }
    let table = session.table(&input.table)?;
    let filter = plan::filters(table, &input.filters)?;
    let labels = |axes: &[Axis], field: &str| {
        axes.iter()
            .enumerate()
            .map(|(index, axis)| {
                axis.sql(table)
                    .map_err(|error| error.at(format!("/{field}/{index}")))
            })
            .collect::<PackResult<Vec<String>>>()
    };
    let (rows, columns) = (
        labels(&input.rows, "rows")?,
        labels(&input.columns, "columns")?,
    );
    let values = input
        .values
        .iter()
        .enumerate()
        .map(|(index, measure)| {
            measure
                .source(table)
                .map_err(|error| error.at(format!("/values/{index}")))
        })
        .collect::<PackResult<Vec<String>>>()?;
    let named = |expressions: &[String], letter: char| {
        expressions
            .iter()
            .enumerate()
            .map(|(index, sql)| format!("{sql} AS {letter}{index}"))
            .collect::<Vec<_>>()
    };
    let selected = [named(&rows, 'r'), named(&columns, 'c'), named(&values, 'v')].concat();
    let from = format!("FROM {}{}", quoted(&table.name), filter.sql);
    let mut readable: Vec<String> = rows.iter().chain(&columns).cloned().collect();
    readable.extend(input.values.iter().zip(&values).map(|(measure, column)| {
        format!(
            "{} AS {}",
            measure.aggregate(column),
            quoted(&measure.label())
        )
    }));
    let grouped = if rows.is_empty() && columns.is_empty() {
        ""
    } else {
        " GROUP BY ALL ORDER BY ALL"
    };
    Ok(Parts {
        source: Fragment {
            sql: format!("SELECT {} {from}", selected.join(", ")),
            params: filter.params,
        },
        rows: (0..rows.len()).map(|index| format!("r{index}")).collect(),
        columns: (0..columns.len())
            .map(|index| format!("c{index}"))
            .collect(),
        aggregates: input
            .values
            .iter()
            .enumerate()
            .map(|(index, measure)| measure.aggregate(&format!("v{index}")))
            .collect(),
        readable: format!("SELECT {} {from}{grouped}", readable.join(", ")),
    })
}

/// Labels of the columns, with their totals and the total of everything.
struct Across {
    keys: Vec<Value>,
    totals: Vec<Vec<Value>>,
    grand: Vec<Value>,
}

fn across(
    host: &dyn Host,
    session: &mut Session,
    input: &PivotInput,
    parts: &Parts,
) -> PackResult<Across> {
    let aggregates = parts.aggregates.join(", ");
    let sql = if parts.columns.is_empty() {
        format!(
            "WITH s AS ({}) SELECT 1, {aggregates} FROM s",
            parts.source.sql
        )
    } else {
        let names = parts.columns.join(", ");
        format!(
            "WITH s AS ({}) SELECT GROUPING({names}), {names}, {aggregates} FROM s \
             GROUP BY GROUPING SETS (({names}), ()) ORDER BY 1 DESC, {}",
            parts.source.sql,
            ordered(&parts.columns, false)
        )
    };
    let width = parts.columns.len();
    let found = fetch(host, session, parts, sql, input.max_columns + 1)?;
    if found.is_cut() {
        return Err(PackError::new(
            ErrorCode::LimitExceeded,
            format!(
                "the columns have more than {} different labels; filter them, choose longer \
                 periods, or swap rows and columns",
                input.max_columns
            ),
        )
        .at("/columns"));
    }
    let mut across = Across {
        keys: Vec::new(),
        totals: Vec::new(),
        grand: vec![Value::Null; input.values.len()],
    };
    for row in found.into_values() {
        let mut row = items(row)?;
        let level = row.remove(0);
        let totals = row.split_off(width);
        if level == 0 {
            across.keys.push(Value::Array(row));
            across.totals.push(totals);
        } else {
            across.grand = totals;
        }
    }
    if parts.columns.is_empty() {
        across.keys.push(Value::Array(Vec::new()));
        across.totals.push(across.grand.clone());
    }
    Ok(across)
}

/// Which rows are on this page: a common table expression with their place.
fn picked(input: &PivotInput, parts: &Parts, most: usize) -> String {
    let names = parts.rows.join(", ");
    let order = match input.sort.value {
        Some(value) => format!(
            "{} {} NULLS LAST, {}",
            parts.aggregates[value],
            if input.sort.descending { "DESC" } else { "ASC" },
            ordered(&parts.rows, false)
        ),
        None => ordered(&parts.rows, input.sort.descending),
    };
    format!(
        "WITH s AS ({}), p AS (SELECT {names}, row_number() OVER (ORDER BY {order}) AS place, \
         count(*) OVER () AS many FROM s GROUP BY {names} ORDER BY place LIMIT {most} OFFSET {})",
        parts.source.sql, input.offset
    )
}

fn ordered(names: &[String], descending: bool) -> String {
    let direction = if descending { "DESC" } else { "ASC" };
    names
        .iter()
        .map(|name| format!("{name} {direction} NULLS LAST"))
        .collect::<Vec<_>>()
        .join(", ")
}

/// Labels of the rows on this page, and how many rows there are without the limit.
fn down(
    host: &dyn Host,
    session: &mut Session,
    input: &PivotInput,
    parts: &Parts,
    most: usize,
) -> PackResult<(u64, Vec<Value>)> {
    if parts.rows.is_empty() {
        return Ok((1, vec![Value::Array(Vec::new())]));
    }
    let sql = format!(
        "{} SELECT many, {} FROM p ORDER BY place",
        picked(input, parts, most),
        parts.rows.join(", ")
    );
    let mut many = 0;
    let keys = fetch(host, session, parts, sql, most)?
        .into_values()
        .into_iter()
        .map(|row| {
            let mut row = items(row)?;
            many = row.remove(0).as_u64().unwrap_or_default();
            Ok(Value::Array(row))
        })
        .collect::<PackResult<Vec<Value>>>()?;
    if keys.is_empty() && input.offset > 0 {
        let names = parts.rows.join(", ");
        let sql = format!(
            "WITH s AS ({}) SELECT count(*) FROM (SELECT DISTINCT {names} FROM s)",
            parts.source.sql
        );
        let found = fetch(host, session, parts, sql, 1)?.into_values();
        many = found
            .first()
            .and_then(|row| row[0].as_u64())
            .unwrap_or_default();
    }
    Ok((many, keys))
}

fn cells(
    host: &dyn Host,
    session: &mut Session,
    input: &PivotInput,
    parts: &Parts,
    across: &Across,
    keys: Vec<Value>,
    most: usize,
) -> PackResult<Vec<Line>> {
    let measures = input.values.len();
    let width = parts.columns.len();
    let mut lines: Vec<Line> = keys
        .into_iter()
        .map(|key| Line {
            key,
            cells: vec![vec![Value::Null; measures]; across.keys.len()],
            total: input.totals.then(|| vec![Value::Null; measures]),
        })
        .collect();
    let mut totals = vec![vec![Value::Null; measures]; lines.len()];
    let aggregates = parts.aggregates.join(", ");
    let (with, from, place) = if parts.rows.is_empty() {
        let with = format!("WITH s AS ({})", parts.source.sql);
        (with, "s".to_string(), "1")
    } else {
        let joined: Vec<String> = parts
            .rows
            .iter()
            .map(|name| format!("s.{name} IS NOT DISTINCT FROM p.{name}"))
            .collect();
        let from = format!("s JOIN p ON {}", joined.join(" AND "));
        (picked(input, parts, most), from, "place")
    };
    let sql = if parts.columns.is_empty() {
        format!("{with} SELECT {place}, 1, {aggregates} FROM {from} GROUP BY 1")
    } else {
        let names: Vec<String> = parts
            .columns
            .iter()
            .map(|name| format!("s.{name}"))
            .collect();
        let names = names.join(", ");
        let sets = if place == "1" {
            format!("({names}), ()")
        } else {
            format!("(place, {names}), (place)")
        };
        format!(
            "{with} SELECT {place}, GROUPING({names}), {names}, {aggregates} FROM {from} \
             GROUP BY GROUPING SETS ({sets})"
        )
    };
    let positions: HashMap<String, usize> = across
        .keys
        .iter()
        .enumerate()
        .map(|(index, key)| (key.to_string(), index))
        .collect();
    let most_cells = lines.len().saturating_mul(across.keys.len() + 1);
    for row in fetch(host, session, parts, sql, most_cells)?.into_values() {
        let mut row = items(row)?;
        let place = row.remove(0).as_u64().unwrap_or_default() as usize;
        let level = row.remove(0);
        let line = place
            .checked_sub(
                input
                    .offset
                    .min(if parts.rows.is_empty() { 0 } else { usize::MAX })
                    + 1,
            )
            .filter(|line| *line < lines.len())
            .ok_or_else(|| PackError::internal("a cell has no row"))?;
        let values = row.split_off(width.min(row.len() - measures));
        if level == 0 {
            let key = Value::Array(row).to_string();
            let column = positions
                .get(&key)
                .ok_or_else(|| PackError::internal("a cell has no column"))?;
            lines[line].cells[*column] = values;
        } else {
            if parts.columns.is_empty() {
                lines[line].cells[0] = values.clone();
            }
            totals[line] = values;
        }
    }
    for (line, total) in lines.iter_mut().zip(totals) {
        finish(line, &total, input, across);
    }
    Ok(lines)
}

/// Puts the total into a row and turns measures into the percentages that were asked for.
fn finish(line: &mut Line, total: &[Value], input: &PivotInput, across: &Across) {
    for (index, measure) in input.values.iter().enumerate() {
        for (cell, column_total) in line.cells.iter_mut().zip(&across.totals) {
            let whole = match measure.show {
                Show::Value => continue,
                Show::RowPercent => &total[index],
                Show::ColumnPercent => &column_total[index],
                Show::TotalPercent => &across.grand[index],
            };
            cell[index] = percent(&cell[index], whole);
        }
        if let Some(shown) = &mut line.total {
            shown[index] = match measure.show {
                Show::Value => total[index].clone(),
                Show::RowPercent => percent(&total[index], &total[index]),
                Show::ColumnPercent | Show::TotalPercent => {
                    percent(&total[index], &across.grand[index])
                }
            };
        }
    }
}

fn percent(part: &Value, whole: &Value) -> Value {
    let float = |value: &Value| match value {
        Value::Number(number) => number.as_f64(),
        Value::String(text) => text.parse().ok(),
        _ => None,
    };
    match (float(part), float(whole)) {
        (Some(part), Some(whole)) if whole != 0.0 => {
            data_parquet::value::number(part / whole * 100.0)
        }
        _ => Value::Null,
    }
}

fn items(row: Value) -> PackResult<Vec<Value>> {
    match row {
        Value::Array(items) => Ok(items),
        _ => Err(PackError::internal("a row is not a list")),
    }
}

fn fetch(
    host: &dyn Host,
    session: &mut Session,
    parts: &Parts,
    sql: String,
    most_rows: usize,
) -> PackResult<Rows> {
    let params = parts.source.duck_params()?;
    let limits = Limits::rows(most_rows);
    let found = run(host, session.connection(), move |connection| {
        collect(connection, &sql, params, &limits, None)
    })?;
    if found.truncated && found.rows.len() < most_rows {
        return Err(PackError::new(
            ErrorCode::LimitExceeded,
            "the labels are too long for one answer; ask for fewer rows",
        )
        .at("/max_rows"));
    }
    let mut rows = Rows::new(most_rows, usize::MAX);
    for row in found.rows {
        rows.push(row);
    }
    if found.truncated {
        rows.push(Value::Null);
    }
    Ok(rows)
}

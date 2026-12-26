//! The action `profile`.

use lattice_pack_sdk::{Host, Outcome, PackError, PackResult, Request};
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};

use crate::column::example;
use crate::issues::{find, share, Issue};
use crate::measure::{measure, positions, Column, Measured};
use crate::number::{rounded, shown, Kind};
use crate::snapshot::{keep, unique, Kept, Snapshot};
use crate::table::{Origin, Stage, Table};
use crate::text::{Example, Form};

/// Bytes of a list of examples and texts that an answer may have at most.
const MOST_BYTES: usize = 6 * 1024 * 1024;

fn default_bars() -> usize {
    20
}

fn default_top() -> usize {
    10
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProfileInput {
    #[serde(default)]
    pub columns: Vec<String>,
    #[serde(default = "default_bars")]
    pub bars: usize,
    #[serde(default = "default_top")]
    pub top: usize,
    pub save_as: Option<String>,
}

#[derive(Debug, Serialize)]
struct ProfileOutput {
    source: Origin,
    rows: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    repeated_rows: Option<u64>,
    columns: Vec<ColumnReport>,
    issues: Vec<Issue>,
    suggested_rules: Vec<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    saved: Option<Kept>,
}

#[derive(Debug, Serialize)]
struct ColumnReport {
    name: String,
    #[serde(rename = "type")]
    data_type: String,
    nullable: bool,
    kind: Kind,
    missing: u64,
    missing_share: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    distinct: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    distinct_exact: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    unique: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    numbers: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    texts: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    histogram: Option<Value>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    top: Vec<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    outliers: Option<Value>,
}

pub fn profile(host: &dyn Host, request: &Request, input: &ProfileInput) -> PackResult<Outcome> {
    let table = Table::one(host, request, "table")?
        .ok_or_else(|| PackError::invalid("a table is needed"))?;
    let columns = positions(&table, &input.columns)?;
    let stage = Stage { from: 0, to: 1_000 };
    let measured = measure(&table, &columns, input.bars, stage, &mut |_, _| Vec::new())?;
    let saved = match &input.save_as {
        Some(name) => Some(keep(
            host,
            name,
            &Snapshot::of(&table, &measured, request.now_ms)?,
        )?),
        None => None,
    };
    let mut output = ProfileOutput {
        source: table.origin(),
        rows: measured.rows,
        repeated_rows: measured.repeated_rows.as_ref().map(|repeats| repeats.again),
        columns: measured
            .columns
            .iter()
            .map(|column| report(column, measured.rows, input.top))
            .collect::<PackResult<Vec<ColumnReport>>>()?,
        issues: find(&measured, request.now_ms)?,
        suggested_rules: suggest(&measured)?,
        saved,
    };
    // WHY: an answer has to fit one message, and the long lists are what is missed least.
    if serde_json::to_vec(&output)?.len() > MOST_BYTES {
        for column in &mut output.columns {
            column.top.clear();
            column.histogram = None;
        }
    }
    Outcome::of(&output)
}

fn report(column: &Column, rows: u64, top: usize) -> PackResult<ColumnReport> {
    let (first, second) = (&column.first, &column.second);
    let distinct = column.distinct(rows);
    let present = first.present(rows);
    let show = |value: f64| shown(value, &first.data_type);
    let common = second
        .top()
        .into_iter()
        .take(top)
        // WHY: of a column of keys the first ones are as good as any others.
        .filter(|(_, common)| common.count > 1 || second.whole)
        .map(|(_, common)| {
            json!({
                "value": common.value,
                "count": common.count,
                "share": share(common.count, present),
            })
        })
        .collect();
    let histogram = if second.edges.is_empty() {
        None
    } else {
        let edges = second
            .edges
            .iter()
            .map(|edge| show(*edge))
            .collect::<PackResult<Vec<_>>>()?;
        Some(json!({
            "edges": edges,
            "counts": second.counts,
            "below": second.below,
            "above": second.above,
        }))
    };
    let outliers = match second.fences {
        Some((low, high)) => {
            let examples = second
                .outliers
                .examples()
                .map(|(row, value)| example(row, value, &first.data_type))
                .collect::<PackResult<Vec<Example>>>()?;
            Some(json!({
                "below": show(low)?,
                "above": show(high)?,
                "rows": second.outliers.rows,
                "examples": examples,
            }))
        }
        None => None,
    };
    Ok(ColumnReport {
        name: first.name.clone(),
        data_type: data_parquet::value::type_name(&first.data_type),
        nullable: first.nullable,
        kind: first.kind,
        missing: first.missing,
        missing_share: share(first.missing, rows),
        distinct: distinct.map(|(count, _)| count),
        distinct_exact: distinct.map(|(_, exact)| exact),
        unique: unique(column, rows),
        numbers: numbers(column)?,
        texts: texts(column),
        histogram,
        top: common,
        outliers,
    })
}

fn numbers(column: &Column) -> PackResult<Option<Value>> {
    let first = &column.first;
    let Some(numbers) = &first.numbers else {
        return Ok(None);
    };
    let mut report = Map::new();
    let is_time = first.kind == Kind::Time;
    let show = |value: f64| {
        if is_time {
            shown(value, &first.data_type)
        } else {
            Ok(rounded(value))
        }
    };
    if let (Some(smallest), Some(largest)) = (numbers.smallest, numbers.largest) {
        report.insert("smallest".into(), shown(smallest, &first.data_type)?);
        report.insert("largest".into(), shown(largest, &first.data_type)?);
        report.insert("mean".into(), show(numbers.moments.mean)?);
        let shares = [0.01, 0.05, 0.25, 0.5, 0.75, 0.95, 0.99];
        let names = ["p01", "p05", "p25", "median", "p75", "p95", "p99"];
        let mut quantiles = Map::new();
        for (name, value) in names.into_iter().zip(numbers.quantiles.at(&shares)) {
            let list = if name == "median" {
                &mut report
            } else {
                &mut quantiles
            };
            list.insert(name.into(), show(value)?);
        }
        report.insert("quantiles".into(), quantiles.into());
    }
    if !is_time {
        if let Some(deviation) = numbers.moments.deviation() {
            report.insert("deviation".into(), rounded(deviation));
        }
        if let Some(skew) = numbers.moments.skew() {
            report.insert("skew".into(), rounded(skew));
        }
        report.insert("zeros".into(), numbers.zeros.into());
        report.insert("negatives".into(), numbers.negatives.into());
        report.insert("not_a_number".into(), numbers.not_a_number.into());
        report.insert("infinite".into(), numbers.infinite.into());
    }
    Ok(Some(report.into()))
}

fn texts(column: &Column) -> Option<Value> {
    let texts = column
        .first
        .texts
        .as_ref()
        .filter(|texts| texts.count > 0)?;
    let mut report = json!({
        "shortest": texts.shortest,
        "longest": texts.longest,
        "average_length": rounded(texts.characters as f64 / texts.count as f64),
        "blank": texts.blank.rows,
        "placeholders": texts.placeholder.rows,
    });
    if let Some((form, same, _)) = texts.form() {
        let share = share(same, texts.formed());
        let name = match form {
            Form::Number => "number",
            Form::Date => "date",
            Form::Email => "email",
            Form::Link | Form::Other => "link",
        };
        if share >= 0.5 {
            report["form"] = name.into();
            report["form_share"] = share.into();
        }
    }
    Some(report)
}

/// Rules that the table meets now and that a later one should meet too.
fn suggest(measured: &Measured) -> PackResult<Vec<Value>> {
    let mut rules = Vec::new();
    if measured.rows < 20 {
        return Ok(rules);
    }
    for column in &measured.columns {
        let first = &column.first;
        let name = &first.name;
        let present = first.present(measured.rows);
        if first.missing == 0 {
            rules.push(json!({"kind": "not_null", "column": name}));
        }
        let unique = unique(column, measured.rows) == Some(true);
        if unique && !matches!(first.kind, Kind::Real | Kind::Time) {
            rules.push(json!({"kind": "unique", "columns": [name]}));
        }
        let top = column.second.top();
        let few = column.second.whole && top.len() <= 12 && present >= 10 * top.len() as u64;
        if few && first.kind == Kind::Text {
            let values: Vec<&Value> = top.iter().map(|(_, common)| &common.value).collect();
            // WHY: a text that was cut for display is not the value itself.
            if values
                .iter()
                .all(|value| value.as_str().is_some_and(|text| !text.ends_with('…')))
            {
                rules.push(json!({"kind": "one_of", "column": name, "values": values}));
            }
        }
        if let Some(numbers) = &first.numbers {
            let clean = numbers.negatives == 0 && numbers.not_a_number + numbers.infinite == 0;
            if clean && first.kind != Kind::Time && numbers.moments.count > 0 {
                rules.push(json!({"kind": "range", "column": name, "min": 0}));
            }
        }
    }
    Ok(rules)
}

//! The action `check`: rules that tables have to meet.

use std::sync::Arc;

use arrow::array::{
    new_null_array, Array, ArrayRef, BooleanArray, RecordBatch, RecordBatchOptions,
};
use arrow::compute::kernels::{boolean, cmp};
use arrow::datatypes::{DataType, Field, Schema};
use arrow::error::ArrowError;
use data_parquet::fail;
use data_parquet::filter::Filter;
use data_parquet::schema::position;
use lattice_pack_sdk::{Host, Outcome, PackError, PackResult, Request};
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};

use crate::column::each_text;
use crate::keys::{repeats, strays};
use crate::message::Message;
use crate::number::{floats, Kind};
use crate::table::{Origin, Stage, Table};
use crate::text::{short, EXAMPLES};
use crate::verdict::result;

pub const HOUR: f64 = 3_600_000.0;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Severity {
    #[default]
    Error,
    Warning,
}

#[derive(Debug, Deserialize)]
pub struct Rule {
    pub name: Option<String>,
    pub table: Option<String>,
    #[serde(default)]
    pub severity: Severity,
    #[serde(rename = "where")]
    pub only: Option<Value>,
    #[serde(default)]
    pub max_share: f64,
    #[serde(flatten)]
    pub demand: Demand,
}

#[derive(Debug, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Demand {
    NotNull {
        column: String,
    },
    Range {
        column: String,
        min: Option<Value>,
        max: Option<Value>,
    },
    OneOf {
        column: String,
        values: Vec<Value>,
    },
    Pattern {
        column: String,
        pattern: String,
    },
    Length {
        column: String,
        min: Option<u64>,
        max: Option<u64>,
    },
    Condition {
        condition: Value,
    },
    Compare {
        left: String,
        op: Order,
        right: String,
    },
    Unique {
        columns: Vec<String>,
    },
    References {
        columns: Vec<String>,
        to_table: String,
        to_columns: Vec<String>,
    },
    RowCount {
        min: Option<u64>,
        max: Option<u64>,
    },
    Fresh {
        column: String,
        max_age_hours: f64,
    },
}

#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Order {
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CheckInput {
    #[serde(default)]
    names: Vec<String>,
    rules: Vec<Rule>,
}

#[derive(Debug, Serialize)]
pub struct Failure {
    pub row: u64,
    pub values: Value,
}

#[derive(Debug, Serialize)]
pub struct Checked {
    pub rule: usize,
    pub kind: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    pub table: String,
    pub severity: Severity,
    pub passed: bool,
    pub checked: u64,
    pub failed: u64,
    pub share: f64,
    pub examples: Vec<Failure>,
    pub message: Message,
}

#[derive(Debug, Serialize)]
struct Read {
    table: String,
    #[serde(flatten)]
    origin: Origin,
}

#[derive(Debug, Serialize)]
struct CheckOutput {
    passed: bool,
    results: Vec<Checked>,
    sources: Vec<Read>,
}

/// How the rows of a batch are judged.
enum Test {
    Present(usize),
    Meets {
        column: Option<usize>,
        filter: Filter,
    },
    Matches {
        column: usize,
        pattern: Regex,
    },
    Long {
        column: usize,
        min: u64,
        max: u64,
    },
    Ordered {
        left: usize,
        op: Order,
        right: usize,
        common: DataType,
    },
    Newest {
        column: usize,
        latest: f64,
    },
}

/// A rule that is judged row by row.
struct Watch {
    rule: usize,
    only: Option<Filter>,
    test: Option<Test>,
    /// Columns that examples show.
    shows: Vec<usize>,
    checked: u64,
    failed: u64,
    newest: Option<f64>,
    examples: Vec<Failure>,
}

/// What came out for a rule, in numbers.
#[derive(Default)]
pub struct Count {
    pub checked: u64,
    pub failed: u64,
    pub examples: Vec<Failure>,
    /// Rows whose values are still to be read.
    pub open: Vec<u64>,
    pub newest: Option<f64>,
}

pub fn check(host: &dyn Host, request: &Request, input: &CheckInput) -> PackResult<Outcome> {
    let tables = Table::all(host, request, "tables", &input.names)?;
    let homes: Vec<usize> = input
        .rules
        .iter()
        .enumerate()
        .map(|(index, rule)| home(&tables, rule, index))
        .collect::<PackResult<Vec<usize>>>()?;
    let schemas: Vec<Schema> = tables
        .iter()
        .map(|table| plain_schema(table.schema()))
        .collect();
    let mut watches: Vec<Vec<Watch>> = tables.iter().map(|_| Vec::new()).collect();
    for (index, (rule, home)) in input.rules.iter().zip(&homes).enumerate() {
        let watch = watch(rule, index, &schemas[*home], request.now_ms)
            .map_err(|error| below(error, index))?;
        watches[*home].push(watch);
    }

    let half = Stage { from: 0, to: 400 };
    let mut lengths = Vec::new();
    let mut counts: Vec<Count> = input.rules.iter().map(|_| Count::default()).collect();
    for (index, (table, mut watches)) in tables.iter().zip(watches).enumerate() {
        let part = half.part(index, tables.len());
        lengths.push(judge(table, &schemas[index], &mut watches, part)?);
        for watch in watches {
            counts[watch.rule] = Count {
                checked: watch.checked,
                failed: watch.failed,
                examples: watch.examples,
                open: Vec::new(),
                newest: watch.newest,
            };
        }
    }

    let keys = Stage { from: 400, to: 900 };
    for (index, (rule, home)) in input.rules.iter().zip(&homes).enumerate() {
        let stage = keys.part(index, input.rules.len());
        judge_keys(&tables, *home, rule, &lengths, stage, &mut counts[index])
            .map_err(|error| below(error, index))?;
    }
    let late = Stage {
        from: 900,
        to: 1_000,
    };
    for (at, table) in tables.iter().enumerate() {
        let mut open: Vec<(&Rule, &mut Count)> = input
            .rules
            .iter()
            .zip(&homes)
            .zip(&mut counts)
            .filter(|((_, home), count)| **home == at && !count.open.is_empty())
            .map(|((rule, _), count)| (rule, count))
            .collect();
        if !open.is_empty() {
            show_open(table, &mut open, late.part(at, tables.len()))?;
        }
    }

    let results: Vec<Checked> = input
        .rules
        .iter()
        .zip(&homes)
        .zip(counts)
        .enumerate()
        .map(|(index, ((rule, home), count))| {
            result(
                rule,
                index,
                (&tables[*home], lengths[*home]),
                count,
                request.now_ms,
            )
        })
        .collect::<PackResult<Vec<Checked>>>()?;
    Outcome::of(&CheckOutput {
        passed: results
            .iter()
            .all(|result| result.passed || result.severity != Severity::Error),
        results,
        sources: tables
            .iter()
            .map(|table| Read {
                table: table.name.clone(),
                origin: table.origin(),
            })
            .collect(),
    })
}

/// Puts the place of a rule in front of the field that an error names.
fn below(error: PackError, index: usize) -> PackError {
    let field = error.field.clone().unwrap_or_default();
    if field.starts_with("/rules/") {
        return error;
    }
    error.at(format!("/rules/{index}{field}"))
}

fn home(tables: &[Table<'_>], rule: &Rule, index: usize) -> PackResult<usize> {
    match &rule.table {
        Some(name) => {
            named(tables, name).map_err(|error| error.at(format!("/rules/{index}/table")))
        }
        None if tables.len() == 1 => Ok(0),
        None => Err(PackError::invalid("say which table the rule is for")
            .at(format!("/rules/{index}/table"))),
    }
}

fn named(tables: &[Table<'_>], name: &str) -> PackResult<usize> {
    tables
        .iter()
        .position(|table| table.name == name)
        .ok_or_else(|| {
            let names: Vec<&str> = tables.iter().map(|table| table.name.as_str()).collect();
            PackError::invalid(format!(
                "there is no table `{name}`, only {}",
                names.join(", ")
            ))
        })
}

/// The schema of what [`Table::read`] gives: without dictionaries and runs.
fn plain_schema(schema: &Schema) -> Schema {
    let fields: Vec<Field> = schema
        .fields()
        .iter()
        .map(|field| {
            let data_type = match field.data_type() {
                DataType::Dictionary(_, value) => value.as_ref().clone(),
                DataType::RunEndEncoded(_, value) => value.data_type().clone(),
                other => other.clone(),
            };
            Field::new(field.name(), data_type, true)
        })
        .collect();
    Schema::new(fields)
}

fn watch(rule: &Rule, index: usize, schema: &Schema, now_ms: u64) -> PackResult<Watch> {
    let find = |name: &str, field: &str| {
        position(schema, name).map_err(|error| error.at(field.to_string()))
    };
    let within = |error: PackError, field: &str| {
        let inner = error.field.clone().unwrap_or_default();
        error.at(format!("{field}{inner}"))
    };
    let only = rule
        .only
        .as_ref()
        .map(|only| Filter::parse(only, schema).map_err(|error| within(error, "/where")))
        .transpose()?;
    let text = |column: usize| match Kind::of(schema.field(column).data_type()) {
        Kind::Text => Ok(column),
        _ => Err(
            PackError::invalid(format!("`{}` holds no text", schema.field(column).name()))
                .at("/column"),
        ),
    };
    let mut shows = Vec::new();
    let test = match &rule.demand {
        Demand::NotNull { column } => Some(Test::Present(find(column, "/column")?)),
        Demand::Range { column, min, max } => {
            let position = find(column, "/column")?;
            let ends: Vec<Value> = [("ge", min), ("le", max)]
                .into_iter()
                .filter_map(|(op, end)| {
                    end.as_ref()
                        .map(|end| json!({"column": column, "op": op, "value": end}))
                })
                .collect();
            if ends.is_empty() {
                return Err(PackError::invalid("a range needs `min` or `max`"));
            }
            Some(Test::Meets {
                column: Some(position),
                filter: Filter::parse(&json!({"and": ends}), schema)
                    .map_err(|error| error.at("/min"))?,
            })
        }
        Demand::OneOf { column, values } => {
            let input = json!({"column": column, "op": "in", "value": values});
            Some(Test::Meets {
                column: Some(find(column, "/column")?),
                filter: Filter::parse(&input, schema).map_err(|error| error.at("/values"))?,
            })
        }
        Demand::Pattern { column, pattern } => {
            let whole = regex::RegexBuilder::new(&format!("^(?:{pattern})$"))
                .size_limit(4 << 20)
                .build()
                .map_err(|error| {
                    PackError::invalid(format!("the pattern cannot be read: {error}"))
                        .at("/pattern")
                })?;
            Some(Test::Matches {
                column: text(find(column, "/column")?)?,
                pattern: whole,
            })
        }
        Demand::Length { column, min, max } => {
            if min.is_none() && max.is_none() {
                return Err(PackError::invalid("a length needs `min` or `max`"));
            }
            Some(Test::Long {
                column: text(find(column, "/column")?)?,
                min: min.unwrap_or(0),
                max: max.unwrap_or(u64::MAX),
            })
        }
        Demand::Condition { condition } => {
            let filter =
                Filter::parse(condition, schema).map_err(|error| within(error, "/condition"))?;
            shows = filter.tests().into_iter().map(|test| test.column).collect();
            Some(Test::Meets {
                column: None,
                filter,
            })
        }
        Demand::Compare { left, op, right } => {
            let (a, b) = (find(left, "/left")?, find(right, "/right")?);
            let common = common(schema.field(a).data_type(), schema.field(b).data_type())
                .ok_or_else(|| {
                    PackError::invalid(format!("`{left}` and `{right}` cannot be compared"))
                        .at("/right")
                })?;
            Some(Test::Ordered {
                left: a,
                op: *op,
                right: b,
                common,
            })
        }
        Demand::Fresh { column, .. } => {
            let position = find(column, "/column")?;
            let data_type = schema.field(position).data_type();
            if !matches!(
                data_type,
                DataType::Date32 | DataType::Date64 | DataType::Timestamp(..)
            ) {
                return Err(PackError::invalid(format!("`{column}` holds no dates")).at("/column"));
            }
            Some(Test::Newest {
                column: position,
                // WHY: a stand-in such as 9999-12-31 would make every table look new.
                latest: now_ms as f64 + 24.0 * HOUR,
            })
        }
        Demand::Unique { columns } => {
            shows = names(schema, columns, "/columns")?;
            None
        }
        Demand::References { columns, .. } => {
            shows = names(schema, columns, "/columns")?;
            None
        }
        Demand::RowCount { min, max } => {
            if min.is_none() && max.is_none() {
                return Err(PackError::invalid("a number of rows needs `min` or `max`"));
            }
            None
        }
    };
    match &test {
        Some(Test::Present(column)) => shows.push(*column),
        Some(Test::Meets {
            column: Some(column),
            ..
        }) => shows.push(*column),
        Some(Test::Matches { column, .. } | Test::Long { column, .. }) => shows.push(*column),
        Some(Test::Ordered { left, right, .. }) => shows.extend([*left, *right]),
        _ => {}
    }
    let mut seen = Vec::new();
    shows.retain(|column| {
        let new = !seen.contains(column);
        seen.push(*column);
        new
    });
    Ok(Watch {
        rule: index,
        only,
        test,
        shows,
        checked: 0,
        failed: 0,
        newest: None,
        examples: Vec::new(),
    })
}

fn names(schema: &Schema, columns: &[String], field: &str) -> PackResult<Vec<usize>> {
    columns
        .iter()
        .enumerate()
        .map(|(index, name)| {
            position(schema, name).map_err(|error| error.at(format!("{field}/{index}")))
        })
        .collect()
}

/// The type in which two columns are compared.
fn common(left: &DataType, right: &DataType) -> Option<DataType> {
    let (a, b) = (Kind::of(left), Kind::of(right));
    if left == right && a != Kind::Other {
        return Some(left.clone());
    }
    match (a, b) {
        (Kind::Whole, Kind::Whole) if left.is_integer() && right.is_integer() => {
            // WHY: this holds every 64-bit number, signed or not.
            Some(DataType::Decimal128(20, 0))
        }
        (Kind::Whole | Kind::Real, Kind::Whole | Kind::Real) => Some(DataType::Float64),
        (Kind::Text, Kind::Text) => Some(DataType::LargeUtf8),
        (Kind::Time, Kind::Time) => {
            let clock = |of: &DataType| matches!(of, DataType::Time32(_) | DataType::Time64(_));
            (clock(left) == clock(right)).then_some(DataType::Float64)
        }
        _ => None,
    }
}

/// Reads a table once for all rules that look at single rows, and counts its rows.
fn judge(
    table: &Table<'_>,
    schema: &Schema,
    watches: &mut [Watch],
    stage: Stage,
) -> PackResult<u64> {
    let mut used: Vec<usize> = Vec::new();
    for watch in watches.iter() {
        let filters = watch.only.iter().chain(match &watch.test {
            Some(Test::Meets { filter, .. }) => Some(filter),
            _ => None,
        });
        used.extend(
            filters
                .flat_map(|filter| filter.tests())
                .map(|test| test.column),
        );
        if let Some(Test::Newest { column, .. }) = &watch.test {
            used.push(*column);
        }
        if watch.test.is_some() {
            used.extend(&watch.shows);
        }
    }
    used.sort_unstable();
    used.dedup();
    if used.is_empty() {
        return table.count(stage);
    }
    let fields: Vec<Field> = used
        .iter()
        .map(|column| schema.field(*column).clone())
        .collect();
    let part = Arc::new(Schema::new(fields));
    let find = |column: usize| used.partition_point(|other| *other < column);
    table.read(&used, stage, &mut |before, arrays| {
        let rows = arrays.first().map_or(0, |array| array.len());
        let options = RecordBatchOptions::new().with_row_count(Some(rows));
        let batch = RecordBatch::try_new_with_options(part.clone(), arrays.to_vec(), &options)
            .map_err(|error| fail(&table.name, &error))?;
        for watch in watches.iter_mut() {
            watch.see(&batch, before, &find)?;
        }
        Ok(())
    })
}

impl Watch {
    fn see(
        &mut self,
        batch: &RecordBatch,
        before: u64,
        find: &dyn Fn(usize) -> usize,
    ) -> PackResult<()> {
        let Some(test) = &self.test else {
            return Ok(());
        };
        let wrong = |error: ArrowError| fail("rules", &error);
        let applies = match &self.only {
            Some(only) => only.select(batch, find).map_err(wrong)?,
            None => BooleanArray::from(vec![true; batch.num_rows()]),
        };
        if let Test::Newest { column, latest } = test {
            let times = floats(batch.column(find(*column))).map_err(wrong)?;
            for (row, time) in times.iter().flatten().enumerate() {
                let Some(time) = time.filter(|_| applies.value(row)) else {
                    continue;
                };
                self.checked += 1;
                if time <= *latest {
                    self.newest = Some(self.newest.map_or(time, |newest| newest.max(time)));
                }
            }
            return Ok(());
        }
        let good = test.judge(batch, find).map_err(wrong)?;
        for row in 0..batch.num_rows() {
            // WHY: a missing value is what `not_null` is for; no other rule says anything on it.
            if !applies.value(row) || good.is_null(row) {
                continue;
            }
            self.checked += 1;
            if good.value(row) {
                continue;
            }
            self.failed += 1;
            if self.examples.len() < EXAMPLES {
                let columns: Vec<&ArrayRef> = self
                    .shows
                    .iter()
                    .map(|column| batch.column(find(*column)))
                    .collect();
                let names = self
                    .shows
                    .iter()
                    .map(|column| batch.schema().field(find(*column)).name().clone());
                self.examples.push(Failure {
                    row: before + row as u64 + 1,
                    values: values(names, &columns, row)?,
                });
            }
        }
        Ok(())
    }
}

fn values(
    names: impl Iterator<Item = String>,
    columns: &[&ArrayRef],
    row: usize,
) -> PackResult<Value> {
    let mut shown = Map::new();
    for (name, column) in names.zip(columns) {
        let value = match data_parquet::value::cell(column.as_ref(), row)? {
            Value::String(text) => short(&text).into(),
            other => other,
        };
        shown.insert(name, value);
    }
    Ok(shown.into())
}

impl Test {
    /// Whether each row meets the rule; nothing where the rule does not apply.
    fn judge(
        &self,
        batch: &RecordBatch,
        find: &dyn Fn(usize) -> usize,
    ) -> Result<BooleanArray, ArrowError> {
        let array = |column: usize| batch.column(find(column));
        match self {
            Self::Present(column) => arrow::compute::is_not_null(array(*column)),
            Self::Meets { column, filter } => {
                let good = filter.select(batch, find)?;
                Ok(match column {
                    Some(column) => {
                        BooleanArray::new(good.values().clone(), array(*column).logical_nulls())
                    }
                    None => good,
                })
            }
            Self::Matches { column, pattern } => {
                per_text(array(*column), |text| pattern.is_match(text))
            }
            Self::Long { column, min, max } => per_text(array(*column), |text| {
                let length = text.chars().count() as u64;
                (*min..=*max).contains(&length)
            }),
            Self::Ordered {
                left,
                op,
                right,
                common,
            } => {
                let (a, b) = (
                    in_common(array(*left), common)?,
                    in_common(array(*right), common)?,
                );
                match op {
                    Order::Eq => cmp::eq(&a, &b),
                    Order::Ne => cmp::neq(&a, &b),
                    Order::Lt => cmp::lt(&a, &b),
                    Order::Le => cmp::lt_eq(&a, &b),
                    Order::Gt => cmp::gt(&a, &b),
                    Order::Ge => cmp::gt_eq(&a, &b),
                }
            }
            Self::Newest { .. } => boolean::is_not_null(&new_null_array(&DataType::Null, 0)),
        }
    }
}

fn in_common(array: &ArrayRef, common: &DataType) -> Result<ArrayRef, ArrowError> {
    if array.data_type() == common {
        return Ok(array.clone());
    }
    if Kind::of(array.data_type()) == Kind::Time {
        return crate::number::milliseconds(array);
    }
    arrow::compute::cast(array, common)
}

fn per_text(array: &ArrayRef, good: impl Fn(&str) -> bool) -> Result<BooleanArray, ArrowError> {
    let mut answers: Vec<Option<bool>> = vec![None; array.len()];
    each_text(array, &mut |row, text| answers[row] = Some(good(text)))?;
    Ok(answers.into())
}

/// Rules about keys, which need all rows of a table at once, and rules about the whole table.
fn judge_keys(
    tables: &[Table<'_>],
    home: usize,
    rule: &Rule,
    lengths: &[u64],
    stage: Stage,
    count: &mut Count,
) -> PackResult<()> {
    let table = &tables[home];
    match &rule.demand {
        Demand::Unique { columns } => {
            let key = names(table.schema(), columns, "/columns")?;
            can_be_key(table, &key, "/columns")?;
            let found = repeats(table, lengths[home], &[&key], stage)?;
            if let Some(found) = found.into_iter().next() {
                count.checked = lengths[home];
                count.failed = found.again;
                count.open = found.examples;
            }
        }
        Demand::References {
            columns,
            to_table,
            to_columns,
        } => {
            let there = named(tables, to_table).map_err(|error| error.at("/to_table"))?;
            let other = &tables[there];
            if columns.len() != to_columns.len() {
                return Err(
                    PackError::invalid("both sides of a reference need as many columns")
                        .at("/to_columns"),
                );
            }
            let key = names(table.schema(), columns, "/columns")?;
            let partner = names(other.schema(), to_columns, "/to_columns")?;
            can_be_key(table, &key, "/columns")?;
            can_be_key(other, &partner, "/to_columns")?;
            for (index, (a, b)) in key.iter().zip(&partner).enumerate() {
                let of = |table: &Table<'_>, column: usize| match Kind::of(
                    table.schema().field(column).data_type(),
                ) {
                    Kind::Real => Kind::Whole,
                    kind => kind,
                };
                if of(table, *a) != of(other, *b) {
                    return Err(PackError::invalid(format!(
                        "`{}` and `{}` have different types, so no key can be found",
                        columns[index], to_columns[index]
                    ))
                    .at(format!("/to_columns/{index}")));
                }
            }
            let found = strays((table, &key), (other, &partner, lengths[there]), stage)?;
            count.checked = lengths[home];
            count.failed = found.rows;
            count.open = found.examples;
        }
        Demand::RowCount { min, max } => {
            let rows = lengths[home];
            count.checked = rows;
            let good = min.is_none_or(|min| rows >= min) && max.is_none_or(|max| rows <= max);
            count.failed = u64::from(!good);
        }
        _ => {}
    }
    Ok(())
}

fn can_be_key(table: &Table<'_>, columns: &[usize], field: &str) -> PackResult<()> {
    let schema = plain_schema(table.schema());
    match columns
        .iter()
        .position(|at| !crate::hash::can_hash(schema.field(*at).data_type()))
    {
        Some(index) => Err(PackError::unsupported(format!(
            "`{}` holds lists or structs, which cannot be a key",
            schema.field(columns[index]).name()
        ))
        .at(format!("{field}/{index}"))),
        None => Ok(()),
    }
}

/// Reads the values of rows that are known only by number.
fn show_open(table: &Table<'_>, open: &mut [(&Rule, &mut Count)], stage: Stage) -> PackResult<()> {
    let schema = table.schema().clone();
    let keys: Vec<Vec<usize>> = open
        .iter()
        .map(|(rule, _)| match &rule.demand {
            Demand::Unique { columns } | Demand::References { columns, .. } => {
                names(&schema, columns, "/columns")
            }
            _ => Ok(Vec::new()),
        })
        .collect::<PackResult<Vec<Vec<usize>>>>()?;
    let mut used: Vec<usize> = keys.iter().flatten().copied().collect();
    used.sort_unstable();
    used.dedup();
    table.read(&used, stage, &mut |before, arrays| {
        let length = arrays.first().map_or(0, |array| array.len()) as u64;
        for ((_, count), key) in open.iter_mut().zip(&keys) {
            let here: Vec<u64> = count
                .open
                .iter()
                .copied()
                .filter(|row| *row > before && *row <= before + length)
                .collect();
            for row in here {
                let columns: Vec<&ArrayRef> = key
                    .iter()
                    .map(|column| &arrays[used.partition_point(|other| other < column)])
                    .collect();
                let names = key
                    .iter()
                    .map(|column| schema.field(*column).name().clone());
                count.examples.push(Failure {
                    row,
                    values: values(names, &columns, (row - before - 1) as usize)?,
                });
            }
        }
        Ok(())
    })?;
    Ok(())
}

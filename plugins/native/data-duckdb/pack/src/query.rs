//! The actions `tables`, `query` and `explain`.

use std::collections::BTreeMap;

use arrow::array::RecordBatch;
use data_parquet::schema::{columns, Column};
use data_parquet::value::{self, Rows};
use data_parquet::write::{Format, TableWriter, WriteOptions};
use data_parquet::Sink;
use duckdb::types::Value as Duck;
use duckdb::{params_from_iter, Connection};
use lattice_pack_sdk::{ErrorCode, Host, Outcome, OutputFile, PackError, PackResult};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::engine::{quoted, Session};
use crate::failure::Failure;
use crate::guard;
use crate::load::Table;
use crate::run::run;

/// Largest answer in JSON. The message that carries it may have 8 MiB.
const MOST_BYTES: usize = 4 * 1024 * 1024;

/// Largest exported file; `output_mib` of the manifest is a little more.
const MOST_EXPORTED: u64 = 1_000 * 1024 * 1024;

fn default_rows() -> usize {
    200
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TablesInput {
    #[serde(default)]
    pub names: Vec<String>,
    #[serde(default)]
    pub sample_rows: usize,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct QueryInput {
    #[serde(default)]
    pub names: Vec<String>,
    pub sql: String,
    #[serde(default)]
    pub params: Params,
    #[serde(default = "default_rows")]
    pub max_rows: usize,
    #[serde(default)]
    pub offset: usize,
    #[serde(default)]
    pub count_rows: bool,
    #[serde(default)]
    pub export: Option<Export>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExplainInput {
    #[serde(default)]
    pub names: Vec<String>,
    pub sql: String,
    #[serde(default)]
    pub params: Params,
    #[serde(default)]
    pub analyze: bool,
}

/// Writes the whole result to a file, besides the rows in the answer.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Export {
    pub format: Format,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub byte_order_mark: bool,
}

/// Values for `?` in order, or for `$name` by name.
#[derive(Debug, Deserialize)]
#[serde(untagged)]
pub enum Params {
    Ordered(Vec<Value>),
    Named(BTreeMap<String, Value>),
}

impl Default for Params {
    fn default() -> Self {
        Self::Ordered(Vec::new())
    }
}

/// An input table that an answer rests on.
#[derive(Debug, Serialize)]
pub struct Origin<'a> {
    pub table: &'a str,
    pub file: &'a str,
    pub sha256: &'a str,
    pub rows: u64,
}

impl<'a> From<&'a Table> for Origin<'a> {
    fn from(table: &'a Table) -> Self {
        Self {
            table: &table.name,
            file: &table.file,
            sha256: &table.sha256,
            rows: table.rows,
        }
    }
}

pub fn origins(tables: &[Table]) -> Vec<Origin<'_>> {
    tables.iter().map(Origin::from).collect()
}

#[derive(Serialize)]
struct TablesOutput<'a> {
    tables: Vec<Described<'a>>,
}

#[derive(Serialize)]
struct Described<'a> {
    #[serde(flatten)]
    origin: Origin<'a>,
    columns: Vec<Column>,
    #[serde(skip_serializing_if = "Option::is_none")]
    sample: Option<Vec<Value>>,
}

pub fn tables(host: &dyn Host, session: &mut Session, input: &TablesInput) -> PackResult<Outcome> {
    let names: Vec<String> = session
        .tables()
        .iter()
        .map(|table| table.name.clone())
        .collect();
    let mut samples = Vec::new();
    for name in &names {
        samples.push(if input.sample_rows == 0 {
            None
        } else {
            let sql = format!("SELECT * FROM {} LIMIT {}", quoted(name), input.sample_rows);
            let limits = Limits::rows(input.sample_rows);
            let share = Limits {
                bytes: MOST_BYTES / names.len(),
                ..limits
            };
            let found = run(host, session.connection(), move |connection| {
                collect(connection, &sql, Vec::new(), &share, None)
            })?;
            Some(found.rows)
        });
    }
    let tables = session
        .tables()
        .iter()
        .zip(samples)
        .map(|(table, sample)| Described {
            origin: Origin::from(table),
            columns: columns(&table.schema),
            sample,
        })
        .collect();
    Outcome::of(&TablesOutput { tables })
}

#[derive(Serialize)]
struct QueryOutput<'a> {
    columns: Vec<Column>,
    rows: Vec<Value>,
    /// True when there are more rows than the answer holds.
    truncated: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    total_rows: Option<u64>,
    sources: Vec<Origin<'a>>,
}

pub fn query(host: &dyn Host, session: &mut Session, input: QueryInput) -> PackResult<Outcome> {
    let limits = Limits {
        offset: input.offset,
        rows: input.max_rows,
        bytes: MOST_BYTES,
        to_the_end: input.count_rows,
    };
    let (sql, params, export) = (input.sql, input.params, input.export);
    let found = run(host, session.connection(), move |connection| {
        guard::check(connection, &sql)?;
        let params = bind(connection, &sql, params)?;
        collect(connection, &sql, params, &limits, export.as_ref())
    })?;
    let mut outcome = Outcome::of(&QueryOutput {
        columns: found.columns,
        rows: found.rows,
        truncated: found.truncated,
        total_rows: found.total,
        sources: origins(session.tables()),
    })?;
    outcome.files.extend(found.file);
    Ok(outcome)
}

#[derive(Serialize)]
struct ExplainOutput {
    plan: Value,
}

pub fn explain(host: &dyn Host, session: &mut Session, input: ExplainInput) -> PackResult<Outcome> {
    let plan = run(host, session.connection(), move |connection| {
        guard::check(connection, &input.sql)?;
        let params = bind(connection, &input.sql, input.params)?;
        let analyze = if input.analyze { "ANALYZE, " } else { "" };
        let sql = format!("EXPLAIN ({analyze}FORMAT JSON) {}", input.sql);
        let text: String = connection
            .prepare(&sql)?
            .query_row(params_from_iter(params), |row| row.get(1))?;
        serde_json::from_str(&text)
            .map_err(|error| PackError::internal(format!("unreadable plan: {error}")).into())
    })?;
    Outcome::of(&ExplainOutput { plan })
}

/// How much of a result goes into the answer.
#[derive(Debug, Clone, Copy)]
pub struct Limits {
    pub offset: usize,
    pub rows: usize,
    pub bytes: usize,
    /// Reads the result to its end to count it.
    pub to_the_end: bool,
}

impl Limits {
    pub fn rows(rows: usize) -> Self {
        Self {
            offset: 0,
            rows,
            bytes: MOST_BYTES,
            to_the_end: false,
        }
    }
}

pub struct Found {
    pub columns: Vec<Column>,
    pub rows: Vec<Value>,
    pub truncated: bool,
    pub total: Option<u64>,
    pub file: Option<OutputFile>,
}

/// Streams a result: a page of it into JSON and, when asked, all of it into a file.
pub fn collect(
    connection: &Connection,
    sql: &str,
    params: Vec<Duck>,
    limits: &Limits,
    export: Option<&Export>,
) -> Result<Found, Failure> {
    let mut statement = connection.prepare(sql)?;
    let mut stream = statement.stream_arrow(params_from_iter(params))?;
    let schema = stream.get_schema();
    let mut writer = export
        .map(|export| {
            let options = WriteOptions {
                byte_order_mark: export.byte_order_mark,
                ..WriteOptions::default()
            };
            TableWriter::new(Sink::default(), schema.clone(), export.format, &options)
        })
        .transpose()?;
    let to_the_end = limits.to_the_end || writer.is_some();
    let mut rows = Rows::new(limits.rows, limits.bytes);
    let mut seen = 0_usize;
    for batch in &mut stream {
        let batch = batch?;
        page(&batch, seen, limits.offset, &mut rows)?;
        seen += batch.num_rows();
        if let Some(writer) = &mut writer {
            writer.write(&batch)?;
            if writer.written() > MOST_EXPORTED {
                return Err(PackError::new(
                    ErrorCode::LimitExceeded,
                    "the result is too large for one file; filter or group it",
                )
                .at("/export")
                .into());
            }
        }
        if rows.is_cut() && !to_the_end {
            break;
        }
    }
    let file = match (writer, export) {
        (Some(writer), Some(export)) => {
            Some(writer.finish(export.name.as_deref().unwrap_or("result"))?)
        }
        _ => None,
    };
    let truncated = rows.is_cut();
    Ok(Found {
        columns: columns(&schema),
        total: (to_the_end || !truncated).then_some(seen as u64),
        truncated,
        rows: rows.into_values(),
        file,
    })
}

fn page(batch: &RecordBatch, before: usize, offset: usize, rows: &mut Rows) -> PackResult<()> {
    for index in offset.saturating_sub(before)..batch.num_rows() {
        if rows.is_cut() || !rows.push(value::row(batch, index)?) {
            break;
        }
    }
    Ok(())
}

/// Puts the values in the order in which the statement numbers its parameters.
fn bind(connection: &Connection, sql: &str, params: Params) -> Result<Vec<Duck>, Failure> {
    let statement = connection.prepare(sql)?;
    let count = statement.parameter_count();
    match params {
        Params::Ordered(values) => {
            if values.len() != count {
                return Err(PackError::invalid(format!(
                    "the statement takes {count} values and got {}",
                    values.len()
                ))
                .at("/params")
                .into());
            }
            values
                .into_iter()
                .enumerate()
                .map(|(index, value)| {
                    parameter(value).map_err(|error| error.at(format!("/params/{index}")).into())
                })
                .collect()
        }
        Params::Named(mut values) => {
            let mut ordered = Vec::with_capacity(count);
            for index in 1..=count {
                let name = statement.parameter_name(index)?;
                let value = values.remove(&name).ok_or_else(|| {
                    PackError::invalid(format!("there is no value for `${name}`")).at("/params")
                })?;
                ordered.push(parameter(value).map_err(|e| e.at(format!("/params/{name}")))?);
            }
            match values.keys().next() {
                Some(name) => Err(PackError::invalid(format!(
                    "the statement has no parameter `${name}`"
                ))
                .at("/params")
                .into()),
                None => Ok(ordered),
            }
        }
    }
}

/// A JSON value as DuckDB takes it.
pub fn parameter(value: Value) -> PackResult<Duck> {
    Ok(match value {
        Value::Null => Duck::Null,
        Value::Bool(value) => Duck::Boolean(value),
        Value::String(text) => Duck::Text(text),
        Value::Number(number) => match (number.as_i64(), number.as_u64(), number.as_f64()) {
            (Some(value), _, _) => Duck::BigInt(value),
            (None, Some(value), _) => Duck::UBigInt(value),
            (None, None, Some(value)) => Duck::Double(value),
            _ => return Err(PackError::invalid("the number is out of range")),
        },
        Value::Array(_) | Value::Object(_) => {
            return Err(PackError::invalid(
                "a parameter is one text, number or truth value",
            ));
        }
    })
}

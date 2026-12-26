//! Groups rows by some columns and computes counts, sums, averages and extremes.

use std::collections::HashMap;
use std::sync::Arc;

use arrow::array::{
    Array, ArrayRef, AsArray, Decimal128Array, Float64Array, Int64Array, RecordBatch, UInt32Array,
};
use arrow::compute::{cast, concat_batches, take_record_batch};
use arrow::datatypes::{DataType, Decimal128Type, Field, Float64Type, Schema, SchemaRef};
use arrow::row::{OwnedRow, RowConverter, Rows, SortField};
use lattice_pack_sdk::{ErrorCode, PackError, PackResult};
use serde::Deserialize;

use crate::schema::position;
use crate::value::type_name;

/// Most groups of one answer.
const MOST_GROUPS: usize = 1_000_000;
/// Digits of the largest decimal that Arrow computes with here.
const DIGITS: u8 = 38;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Function {
    Count,
    Sum,
    Avg,
    Min,
    Max,
}

/// One value to compute, such as the sum of a column.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Measure {
    pub function: Function,
    /// Without a column, `count` counts rows.
    #[serde(default)]
    pub column: Option<String>,
    #[serde(default)]
    pub name: Option<String>,
}

fn broken(error: impl std::fmt::Display) -> PackError {
    PackError::invalid(format!("cannot group: {error}"))
}

/// Computes measures for every group.
pub struct Grouping {
    keys: Vec<usize>,
    converter: RowConverter,
    groups: HashMap<OwnedRow, u32>,
    /// The first row of every group, which holds the values of its keys.
    firsts: Vec<RecordBatch>,
    key_schema: SchemaRef,
    measures: Vec<(Measure, Column)>,
}

/// The state of one measure in every group.
struct Column {
    input: Option<usize>,
    field: Field,
    state: State,
}

enum State {
    Count(Vec<i64>),
    /// Integers and decimals, without rounding.
    Exact {
        sums: Vec<Option<i128>>,
        scale: i8,
    },
    Float {
        sums: Vec<Neumaier>,
        average: bool,
    },
    Extreme {
        converter: RowConverter,
        found: Vec<Option<OwnedRow>>,
        largest: bool,
    },
}

/// A sum of floats that keeps what each addition rounds away.
#[derive(Debug, Clone, Copy, Default)]
struct Neumaier {
    sum: f64,
    lost: f64,
    count: u64,
}

impl Neumaier {
    fn add(&mut self, value: f64) {
        let sum = self.sum + value;
        self.lost += if self.sum.abs() >= value.abs() {
            (self.sum - sum) + value
        } else {
            (value - sum) + self.sum
        };
        self.sum = sum;
        self.count += 1;
    }

    fn total(self) -> Option<f64> {
        let total = if self.sum.is_finite() {
            self.sum + self.lost
        } else {
            self.sum
        };
        (self.count > 0).then_some(total)
    }
}

impl Column {
    fn new(schema: &Schema, measure: &Measure, place: &str) -> PackResult<Self> {
        let input = measure
            .column
            .as_deref()
            .map(|name| position(schema, name).map_err(|error| error.at(format!("{place}/column"))))
            .transpose()?;
        let function = match measure.function {
            Function::Count => "count",
            Function::Sum => "sum",
            Function::Avg => "avg",
            Function::Min => "min",
            Function::Max => "max",
        };
        let name = match (&measure.name, &measure.column) {
            (Some(name), _) => name.clone(),
            (None, Some(column)) => format!("{function}({column})"),
            (None, None) => function.to_string(),
        };
        if measure.function == Function::Count {
            return Ok(Self {
                input,
                field: Field::new(name, DataType::Int64, false),
                state: State::Count(Vec::new()),
            });
        }
        let Some(column) = input else {
            return Err(PackError::invalid(format!("`{function}` needs a column")).at(place));
        };
        let data_type = match schema.field(column).data_type() {
            DataType::Dictionary(_, value) => value.as_ref().clone(),
            other => other.clone(),
        };
        let (state, made) = match (measure.function, &data_type) {
            (Function::Min | Function::Max, _) => {
                let converter = RowConverter::new(vec![SortField::new(data_type.clone())])
                    .map_err(|error| broken(error).at(place))?;
                let largest = measure.function == Function::Max;
                (
                    State::Extreme {
                        converter,
                        found: Vec::new(),
                        largest,
                    },
                    data_type,
                )
            }
            (Function::Avg, kind) if kind.is_numeric() => (
                State::Float {
                    sums: Vec::new(),
                    average: true,
                },
                DataType::Float64,
            ),
            (Function::Sum, kind) if kind.is_floating() => (
                State::Float {
                    sums: Vec::new(),
                    average: false,
                },
                DataType::Float64,
            ),
            (Function::Sum, kind) if kind.is_integer() => (
                State::Exact {
                    sums: Vec::new(),
                    scale: 0,
                },
                DataType::Int64,
            ),
            (Function::Sum, DataType::Decimal128(_, scale) | DataType::Decimal256(_, scale)) => (
                State::Exact {
                    sums: Vec::new(),
                    scale: *scale,
                },
                DataType::Decimal128(DIGITS, *scale),
            ),
            (_, kind) => {
                return Err(PackError::invalid(format!(
                    "`{}` is {} and has no `{function}`",
                    schema.field(column).name(),
                    type_name(kind)
                ))
                .at(place));
            }
        };
        Ok(Self {
            input,
            field: Field::new(name, made, true),
            state,
        })
    }

    fn add(&mut self, batch: &RecordBatch, groups: &[u32], count: usize) -> PackResult<()> {
        let column = self.input.map(|input| batch.column(input));
        match (&mut self.state, column) {
            (State::Count(counts), column) => {
                counts.resize(count, 0);
                let nulls = column.and_then(|column| column.logical_nulls());
                for (row, group) in groups.iter().enumerate() {
                    if nulls.as_ref().is_none_or(|nulls| nulls.is_valid(row)) {
                        counts[*group as usize] += 1;
                    }
                }
            }
            (State::Exact { sums, scale }, Some(column)) => {
                sums.resize(count, None);
                let values = cast(column, &DataType::Decimal128(DIGITS, *scale)).map_err(broken)?;
                let values = values.as_primitive::<Decimal128Type>();
                for (value, group) in values.iter().zip(groups) {
                    if let Some(value) = value {
                        let sum = &mut sums[*group as usize];
                        *sum = Some(sum.unwrap_or(0).checked_add(value).ok_or_else(too_large)?);
                    }
                }
            }
            (State::Float { sums, .. }, Some(column)) => {
                sums.resize(count, Neumaier::default());
                let values = cast(column, &DataType::Float64).map_err(broken)?;
                let values = values.as_primitive::<Float64Type>();
                for (value, group) in values.iter().zip(groups) {
                    if let Some(value) = value {
                        sums[*group as usize].add(value);
                    }
                }
            }
            (
                State::Extreme {
                    converter,
                    found,
                    largest,
                },
                Some(column),
            ) => {
                found.resize(count, None);
                let plain = match column.data_type() {
                    DataType::Dictionary(_, value) => cast(column, value).map_err(broken)?,
                    _ => column.clone(),
                };
                let rows = converter
                    .convert_columns(std::slice::from_ref(&plain))
                    .map_err(broken)?;
                extremes(&rows, plain.as_ref(), groups, found, *largest);
            }
            (_, None) => return Err(PackError::internal("a measure lost its column")),
        }
        Ok(())
    }

    fn finish(self, count: usize) -> PackResult<(Field, ArrayRef)> {
        let array: ArrayRef = match self.state {
            State::Count(mut counts) => {
                counts.resize(count, 0);
                Arc::new(Int64Array::from(counts))
            }
            State::Exact { mut sums, scale } => {
                sums.resize(count, None);
                let whole: Option<Vec<Option<i64>>> = (scale == 0)
                    .then(|| {
                        sums.iter()
                            .map(|sum| sum.map(i64::try_from).transpose())
                            .collect::<Result<_, _>>()
                            .ok()
                    })
                    .flatten();
                match whole {
                    Some(whole) => Arc::new(Int64Array::from(whole)),
                    None => Arc::new(
                        Decimal128Array::from(sums)
                            .with_precision_and_scale(DIGITS, scale)
                            .map_err(broken)?,
                    ),
                }
            }
            State::Float { mut sums, average } => {
                sums.resize(count, Neumaier::default());
                let value = |sum: &Neumaier| {
                    let total = sum.total()?;
                    Some(if average {
                        total / sum.count as f64
                    } else {
                        total
                    })
                };
                Arc::new(sums.iter().map(value).collect::<Float64Array>())
            }
            State::Extreme {
                converter,
                mut found,
                ..
            } => {
                found.resize(count, None);
                let none = converter
                    .convert_columns(&[arrow::array::new_null_array(self.field.data_type(), 1)])
                    .map_err(broken)?;
                let rows = found
                    .iter()
                    .map(|row| row.as_ref().map_or(none.row(0), OwnedRow::row));
                converter.convert_rows(rows).map_err(broken)?.remove(0)
            }
        };
        let field = self.field.with_data_type(array.data_type().clone());
        Ok((field, array))
    }
}

fn too_large() -> PackError {
    PackError::new(ErrorCode::LimitExceeded, "a sum has more than 38 digits")
}

fn extremes(
    rows: &Rows,
    values: &dyn Array,
    groups: &[u32],
    found: &mut [Option<OwnedRow>],
    largest: bool,
) {
    for (index, group) in groups.iter().enumerate() {
        if values.is_null(index) {
            continue;
        }
        let row = rows.row(index);
        let best = &mut found[*group as usize];
        let better = best.as_ref().is_none_or(|best| {
            if largest {
                row > best.row()
            } else {
                row < best.row()
            }
        });
        if better {
            *best = Some(row.owned());
        }
    }
}

impl Grouping {
    pub fn new(schema: &Schema, keys: &[String], measures: &[Measure]) -> PackResult<Self> {
        let keys = keys
            .iter()
            .enumerate()
            .map(|(index, name)| {
                position(schema, name).map_err(|error| error.at(format!("/group_by/{index}")))
            })
            .collect::<PackResult<Vec<usize>>>()?;
        let key_schema = Arc::new(schema.project(&keys).map_err(broken)?);
        let fields = key_schema
            .fields()
            .iter()
            .map(|field| SortField::new(field.data_type().clone()))
            .collect();
        let measures = measures
            .iter()
            .enumerate()
            .map(|(index, measure)| {
                Column::new(schema, measure, &format!("/aggregates/{index}"))
                    .map(|column| (measure.clone(), column))
            })
            .collect::<PackResult<Vec<_>>>()?;
        Ok(Self {
            keys,
            converter: RowConverter::new(fields).map_err(broken)?,
            groups: HashMap::new(),
            firsts: Vec::new(),
            key_schema,
            measures,
        })
    }

    pub fn add(&mut self, batch: &RecordBatch) -> PackResult<()> {
        let rows = batch.num_rows();
        let mut groups = vec![0_u32; rows];
        if !self.keys.is_empty() {
            let keys = batch.project(&self.keys).map_err(broken)?;
            let converted = self
                .converter
                .convert_columns(keys.columns())
                .map_err(broken)?;
            let mut new = Vec::new();
            let mut last: Option<(usize, u32)> = None;
            for (row, group) in groups.iter_mut().enumerate() {
                let key = converted.row(row);
                *group = match last {
                    Some((before, group)) if converted.row(before) == key => group,
                    _ => {
                        let next = self.groups.len() as u32;
                        *self.groups.entry(key.owned()).or_insert_with(|| {
                            new.push(row as u32);
                            next
                        })
                    }
                };
                last = Some((row, *group));
            }
            if self.groups.len() > MOST_GROUPS {
                return Err(PackError::new(
                    ErrorCode::LimitExceeded,
                    format!("more than {MOST_GROUPS} groups; group by fewer columns or filter"),
                )
                .at("/group_by"));
            }
            if !new.is_empty() {
                let firsts = take_record_batch(&keys, &UInt32Array::from(new)).map_err(broken)?;
                self.firsts.push(firsts);
            }
        }
        let count = self.count();
        for (_, column) in &mut self.measures {
            column.add(batch, &groups, count)?;
        }
        Ok(())
    }

    fn count(&self) -> usize {
        if self.keys.is_empty() {
            1
        } else {
            self.groups.len()
        }
    }

    /// One row per group: its keys, then its measures.
    pub fn finish(self) -> PackResult<RecordBatch> {
        let count = self.count();
        let keys = concat_batches(&self.key_schema, &self.firsts);
        let (mut fields, mut columns) = if self.keys.is_empty() {
            (Vec::new(), Vec::new())
        } else {
            let fields: Vec<Field> = self
                .key_schema
                .fields()
                .iter()
                .map(|field| field.as_ref().clone())
                .collect();
            (fields, keys.map_err(broken)?.columns().to_vec())
        };
        for (_, column) in self.measures {
            let (field, array) = column.finish(count)?;
            fields.push(field);
            columns.push(array);
        }
        let schema = crate::schema::distinct_names(&Schema::new(fields));
        RecordBatch::try_new(Arc::new(schema), columns).map_err(broken)
    }
}

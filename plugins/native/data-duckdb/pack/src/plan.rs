//! Turns the fields of a pivot table into SQL. Values are always parameters, never text of the
//! statement, and names are looked up in the table before they are quoted.

use arrow::datatypes::DataType;
use data_parquet::value::type_name;
use duckdb::types::Value as Duck;
use lattice_pack_sdk::{PackError, PackResult};
use serde::Deserialize;
use serde_json::Value;

use crate::engine::quoted;
use crate::load::Table;
use crate::query::parameter;

/// A field whose values label rows or columns.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Axis {
    pub column: String,
    /// Puts times into calendar periods.
    #[serde(default)]
    pub period: Option<Period>,
    /// Puts numbers into steps of this width.
    #[serde(default)]
    pub step: Option<f64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Period {
    Year,
    Quarter,
    Month,
    Week,
    Day,
    Hour,
    /// 1 for Monday to 7 for Sunday.
    Weekday,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Measure {
    pub function: Function,
    #[serde(default)]
    pub column: Option<String>,
    #[serde(default)]
    pub label: Option<String>,
    #[serde(default)]
    pub show: Show,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Function {
    Sum,
    Avg,
    Min,
    Max,
    Median,
    Stddev,
    Count,
    CountDistinct,
}

/// What a cell shows of its measure.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Show {
    #[default]
    Value,
    RowPercent,
    ColumnPercent,
    TotalPercent,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Filter {
    pub column: String,
    pub op: Op,
    #[serde(default)]
    pub value: Value,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Op {
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
    In,
    NotIn,
    Contains,
    StartsWith,
    IsNull,
    IsNotNull,
}

/// SQL and the values of its parameters, in order.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Fragment {
    pub sql: String,
    pub params: Vec<Value>,
}

impl Fragment {
    pub fn duck_params(&self) -> PackResult<Vec<Duck>> {
        self.params.iter().cloned().map(parameter).collect()
    }
}

impl Axis {
    pub fn label(&self) -> &str {
        &self.column
    }

    pub fn sql(&self, table: &Table) -> PackResult<String> {
        let field = table.column(&self.column)?;
        let column = quoted(&self.column);
        let wrong = |needs: &str| {
            PackError::invalid(format!(
                "`{}` is {}, and only {needs} can be grouped like this",
                self.column,
                type_name(field.data_type())
            ))
        };
        match (self.period, self.step) {
            (None, None) => Ok(column),
            (Some(_), Some(_)) => Err(PackError::invalid("choose `period` or `step`, not both")),
            (Some(period), None) => {
                if !matches!(
                    field.data_type(),
                    DataType::Date32 | DataType::Timestamp(..)
                ) {
                    return Err(wrong("dates and times"));
                }
                Ok(match period {
                    Period::Weekday => format!("isodow({column})"),
                    Period::Hour => format!("date_trunc('hour', {column})"),
                    Period::Year => format!("date_trunc('year', {column})::DATE"),
                    Period::Quarter => format!("date_trunc('quarter', {column})::DATE"),
                    Period::Month => format!("date_trunc('month', {column})::DATE"),
                    Period::Week => format!("date_trunc('week', {column})::DATE"),
                    Period::Day => format!("date_trunc('day', {column})::DATE"),
                })
            }
            (None, Some(step)) => {
                if !field.data_type().is_numeric() {
                    return Err(wrong("numbers"));
                }
                if !(step.is_finite() && step > 0.0) {
                    return Err(PackError::invalid("the step must be above zero"));
                }
                // WHY: a finite `f64` prints as digits and nothing else, so this is no injection.
                Ok(format!(
                    "floor({column} / {step:?}::DOUBLE) * {step:?}::DOUBLE"
                ))
            }
        }
    }
}

impl Measure {
    pub fn label(&self) -> String {
        if let Some(label) = &self.label {
            return label.clone();
        }
        let name = match self.function {
            Function::Sum => "sum",
            Function::Avg => "avg",
            Function::Min => "min",
            Function::Max => "max",
            Function::Median => "median",
            Function::Stddev => "stddev",
            Function::Count => "count",
            Function::CountDistinct => "count_distinct",
        };
        match &self.column {
            Some(column) => format!("{name}({column})"),
            None => name.into(),
        }
    }

    /// The aggregate over the column that the source query calls `value`.
    pub fn aggregate(&self, value: &str) -> String {
        match self.function {
            Function::Sum => format!("sum({value})"),
            Function::Avg => format!("avg({value})"),
            Function::Min => format!("min({value})"),
            Function::Max => format!("max({value})"),
            Function::Median => format!("median({value})"),
            Function::Stddev => format!("stddev_samp({value})"),
            Function::Count if self.column.is_none() => "count(*)".into(),
            Function::Count => format!("count({value})"),
            Function::CountDistinct => format!("count(DISTINCT {value})"),
        }
    }

    /// Checks the column and returns it as SQL.
    pub fn source(&self, table: &Table) -> PackResult<String> {
        let Some(name) = &self.column else {
            return if self.function == Function::Count {
                Ok("NULL::BOOLEAN".into())
            } else {
                Err(PackError::invalid("only `count` works without a column"))
            };
        };
        let field = table.column(name)?;
        let numbers_only = matches!(
            self.function,
            Function::Sum | Function::Avg | Function::Median | Function::Stddev
        );
        if numbers_only && !field.data_type().is_numeric() {
            return Err(PackError::invalid(format!(
                "`{name}` is {}, and `{}` needs numbers",
                type_name(field.data_type()),
                self.label()
            )));
        }
        let additive = matches!(self.function, Function::Sum | Function::Count);
        if self.show != Show::Value && !additive {
            return Err(PackError::invalid(
                "a percentage of the total needs `sum` or `count`",
            ));
        }
        Ok(quoted(name))
    }
}

/// `WHERE` with every filter, or nothing.
pub fn filters(table: &Table, filters: &[Filter]) -> PackResult<Fragment> {
    let mut all = Vec::with_capacity(filters.len());
    let mut params = Vec::new();
    for (index, filter) in filters.iter().enumerate() {
        let place = format!("/filters/{index}");
        table
            .column(&filter.column)
            .map_err(|e| e.at(place.clone()))?;
        all.push(condition(filter, &mut params).map_err(|e| e.at(format!("{place}/value")))?);
    }
    Ok(Fragment {
        sql: if all.is_empty() {
            String::new()
        } else {
            format!(" WHERE {}", all.join(" AND "))
        },
        params,
    })
}

fn condition(filter: &Filter, params: &mut Vec<Value>) -> PackResult<String> {
    let column = quoted(&filter.column);
    let value = &filter.value;
    let compare = |sign: &str, params: &mut Vec<Value>| {
        if value.is_array() || value.is_object() || value.is_null() {
            return Err(PackError::invalid(
                "compare with one text, number or truth value",
            ));
        }
        params.push(value.clone());
        Ok(format!("{column} {sign} ?"))
    };
    let text = |call: &str, params: &mut Vec<Value>| {
        if !value.is_string() {
            return Err(PackError::invalid("search for a text"));
        }
        params.push(value.clone());
        Ok(format!("{call}(lower({column}::VARCHAR), lower(?))"))
    };
    let among = |not: &str, params: &mut Vec<Value>| match value.as_array() {
        Some(items) if !items.is_empty() => {
            let has_null = items.iter().any(Value::is_null);
            let kept: Vec<Value> = items
                .iter()
                .filter(|item| !item.is_null())
                .cloned()
                .collect();
            let marks = vec!["?"; kept.len()].join(", ");
            params.extend(kept);
            let listed = if marks.is_empty() {
                "false".to_string()
            } else {
                format!("coalesce({column} IN ({marks}), false)")
            };
            let null = if has_null {
                format!(" OR {column} IS NULL")
            } else {
                String::new()
            };
            Ok(format!("{not}({listed}{null})"))
        }
        _ => Err(PackError::invalid("give a list with at least one value")),
    };
    match filter.op {
        Op::Eq => compare("=", params),
        Op::Ne => compare("IS DISTINCT FROM", params),
        Op::Lt => compare("<", params),
        Op::Le => compare("<=", params),
        Op::Gt => compare(">", params),
        Op::Ge => compare(">=", params),
        Op::In => among("", params),
        Op::NotIn => among("NOT ", params),
        Op::Contains => text("contains", params),
        Op::StartsWith => text("starts_with", params),
        Op::IsNull => Ok(format!("{column} IS NULL")),
        Op::IsNotNull => Ok(format!("{column} IS NOT NULL")),
    }
}

/// Conditions that hold for the rows behind one label, given as the pivot table showed it.
pub fn matches(
    table: &Table,
    axes: &[Axis],
    key: &[Value],
    field: &str,
    params: &mut Vec<Value>,
) -> PackResult<Vec<String>> {
    if key.len() != axes.len() {
        return Err(PackError::invalid(format!(
            "the key has {} values for {} fields",
            key.len(),
            axes.len()
        ))
        .at(format!("/{field}")));
    }
    axes.iter()
        .zip(key)
        .map(|(axis, value)| {
            let sql = axis.sql(table)?;
            Ok(if value.is_null() {
                format!("({sql}) IS NULL")
            } else {
                params.push(value.clone());
                format!("({sql}) IS NOT DISTINCT FROM ?")
            })
        })
        .collect()
}

//! Schemas as JSON, and the types that a person may ask for by name.

use std::sync::Arc;

use arrow::datatypes::{
    DataType, Field, Schema, TimeUnit, DECIMAL128_MAX_PRECISION, DECIMAL256_MAX_PRECISION,
};
use lattice_pack_sdk::{PackError, PackResult};
use serde::Serialize;

use crate::value::type_name;

/// One column of a table.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Column {
    pub name: String,
    #[serde(rename = "type")]
    pub data_type: String,
    pub nullable: bool,
}

pub fn columns(schema: &Schema) -> Vec<Column> {
    schema
        .fields()
        .iter()
        .map(|field| Column {
            name: field.name().clone(),
            data_type: type_name(field.data_type()),
            nullable: field.is_nullable(),
        })
        .collect()
}

/// Position of a column. The error lists what there is, so that a caller can correct itself.
pub fn position(schema: &Schema, name: &str) -> PackResult<usize> {
    schema.index_of(name).map_err(|_| {
        const SHOWN: usize = 30;
        let names: Vec<&str> = schema
            .fields()
            .iter()
            .take(SHOWN)
            .map(|field| field.name().as_str())
            .collect();
        let more = if schema.fields().len() > SHOWN {
            ", …"
        } else {
            ""
        };
        PackError::invalid(format!(
            "no column `{name}`; there are: {}{more}",
            names.join(", ")
        ))
    })
}

/// The type that a name such as `int64` or `timestamp(ms,Asia/Seoul)` stands for.
pub fn parse_type(name: &str) -> PackResult<DataType> {
    let unknown = || PackError::invalid(format!("`{name}` is not a type to convert to"));
    let compact: String = name.chars().filter(|c| !c.is_whitespace()).collect();
    let (base, arguments) = match compact.split_once('(') {
        Some((base, rest)) => {
            let inner = rest.strip_suffix(')').ok_or_else(unknown)?;
            (base.to_lowercase(), inner.split(',').collect())
        }
        None => (compact.to_lowercase(), Vec::new()),
    };
    if !arguments.is_empty() && !matches!(base.as_str(), "decimal" | "timestamp") {
        return Err(unknown());
    }
    Ok(match base.as_str() {
        "bool" => DataType::Boolean,
        "int8" => DataType::Int8,
        "int16" => DataType::Int16,
        "int32" => DataType::Int32,
        "int64" => DataType::Int64,
        "uint8" => DataType::UInt8,
        "uint16" => DataType::UInt16,
        "uint32" => DataType::UInt32,
        "uint64" => DataType::UInt64,
        "float32" => DataType::Float32,
        "float64" => DataType::Float64,
        "string" => DataType::Utf8,
        "binary" => DataType::Binary,
        "date" => DataType::Date32,
        "time" => DataType::Time64(TimeUnit::Microsecond),
        "timestamp" => timestamp(&arguments).ok_or_else(unknown)?,
        "decimal" => decimal(&arguments).ok_or_else(unknown)?,
        _ => return Err(unknown()),
    })
}

fn timestamp(arguments: &[&str]) -> Option<DataType> {
    let unit = match arguments.first().copied().unwrap_or("us") {
        "s" => TimeUnit::Second,
        "ms" => TimeUnit::Millisecond,
        "us" => TimeUnit::Microsecond,
        "ns" => TimeUnit::Nanosecond,
        _ => return None,
    };
    match arguments {
        [] | [_] => Some(DataType::Timestamp(unit, None)),
        [_, zone] => {
            zone.parse::<arrow::array::timezone::Tz>().ok()?;
            Some(DataType::Timestamp(unit, Some(Arc::from(*zone))))
        }
        _ => None,
    }
}

fn decimal(arguments: &[&str]) -> Option<DataType> {
    let [precision, scale] = arguments else {
        return None;
    };
    let (precision, scale) = (precision.parse::<u8>().ok()?, scale.parse::<i8>().ok()?);
    if precision == 0 || scale < 0 || scale.unsigned_abs() > precision {
        None
    } else if precision <= DECIMAL128_MAX_PRECISION {
        Some(DataType::Decimal128(precision, scale))
    } else if precision <= DECIMAL256_MAX_PRECISION {
        Some(DataType::Decimal256(precision, scale))
    } else {
        None
    }
}

/// The same schema with every column name used once: `id`, `id_2`, `id_3`.
///
/// Files may repeat a name, but an engine that addresses columns by name cannot.
pub fn distinct_names(schema: &Schema) -> Schema {
    let mut seen = std::collections::HashSet::new();
    let fields: Vec<Field> = schema
        .fields()
        .iter()
        .enumerate()
        .map(|(index, field)| {
            let base = if field.name().is_empty() {
                format!("column_{}", index + 1)
            } else {
                field.name().clone()
            };
            let mut name = base.clone();
            let mut count = 1;
            while !seen.insert(name.to_lowercase()) {
                count += 1;
                name = format!("{base}_{count}");
            }
            field.as_ref().clone().with_name(name)
        })
        .collect();
    Schema::new_with_metadata(fields, schema.metadata().clone())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn type_names_can_be_read_back() -> PackResult<()> {
        for name in [
            "bool",
            "int8",
            "uint64",
            "float32",
            "string",
            "binary",
            "date",
            "time",
            "timestamp(us)",
            "timestamp(ms,Asia/Seoul)",
            "decimal(38,4)",
            "decimal(60,4)",
        ] {
            assert_eq!(type_name(&parse_type(name)?), name);
        }
        for name in [
            "int",
            "int64(3)",
            "decimal(3)",
            "decimal(2,5)",
            "timestamp(ms,Nowhere)",
            "x(",
        ] {
            assert!(parse_type(name).is_err(), "`{name}` was accepted");
        }
        Ok(())
    }

    #[test]
    fn repeated_names_get_numbers() {
        let field = |name: &str| Field::new(name, DataType::Int8, true);
        let schema = Schema::new(vec![field("id"), field("ID"), field("id_2"), field("")]);
        let names: Vec<String> = distinct_names(&schema)
            .fields()
            .iter()
            .map(|field| field.name().clone())
            .collect();
        assert_eq!(names, ["id", "ID_2", "id_2_2", "column_4"]);
    }

    #[test]
    fn a_missing_column_is_answered_with_the_ones_there_are() {
        let schema = Schema::new(vec![Field::new("금액", DataType::Int8, true)]);
        let error = position(&schema, "amount").err().map(|error| error.message);
        assert!(error.is_some_and(|message| message.contains("금액")));
    }
}

//! Values of Arrow arrays as JSON.
//!
//! Nothing is rounded: integers that a JavaScript number cannot hold and all decimals become
//! strings, and so do `NaN` and the infinities. Dates and times are ISO 8601, bytes are base64.

use arrow::array::types::{
    Int16Type, Int32Type, Int64Type, Int8Type, UInt16Type, UInt32Type, UInt64Type, UInt8Type,
};
use arrow::array::{Array, AsArray, RecordBatch};
use arrow::datatypes::{DataType, Float16Type, Float32Type, Float64Type, IntervalUnit, TimeUnit};
use arrow::util::display::{ArrayFormatter, DurationFormat, FormatOptions};
use lattice_pack_sdk::{Bytes, PackError, PackResult};
use serde_json::{Map, Value};

/// Largest integer that every JSON reader keeps exactly.
const EXACT: u64 = 1 << 53;

const FORMAT: FormatOptions<'static> =
    FormatOptions::new().with_duration_format(DurationFormat::ISO8601);

/// The value of one cell.
pub fn cell(array: &dyn Array, row: usize) -> PackResult<Value> {
    if array.is_null(row) {
        return Ok(Value::Null);
    }
    Ok(match array.data_type() {
        DataType::Null => Value::Null,
        DataType::Boolean => array.as_boolean().value(row).into(),
        DataType::Int8 => array.as_primitive::<Int8Type>().value(row).into(),
        DataType::Int16 => array.as_primitive::<Int16Type>().value(row).into(),
        DataType::Int32 => array.as_primitive::<Int32Type>().value(row).into(),
        DataType::Int64 => {
            let value = array.as_primitive::<Int64Type>().value(row);
            if value.unsigned_abs() <= EXACT {
                value.into()
            } else {
                value.to_string().into()
            }
        }
        DataType::UInt8 => array.as_primitive::<UInt8Type>().value(row).into(),
        DataType::UInt16 => array.as_primitive::<UInt16Type>().value(row).into(),
        DataType::UInt32 => array.as_primitive::<UInt32Type>().value(row).into(),
        DataType::UInt64 => {
            let value = array.as_primitive::<UInt64Type>().value(row);
            if value <= EXACT {
                value.into()
            } else {
                value.to_string().into()
            }
        }
        DataType::Float16 => {
            let value = array.as_primitive::<Float16Type>().value(row);
            shortest(&value.to_string(), value.to_f64())
        }
        DataType::Float32 => {
            let value = array.as_primitive::<Float32Type>().value(row);
            shortest(&value.to_string(), value.into())
        }
        DataType::Float64 => number(array.as_primitive::<Float64Type>().value(row)),
        DataType::Utf8 => array.as_string::<i32>().value(row).into(),
        DataType::LargeUtf8 => array.as_string::<i64>().value(row).into(),
        DataType::Utf8View => array.as_string_view().value(row).into(),
        DataType::Binary => base64(array.as_binary::<i32>().value(row))?,
        DataType::LargeBinary => base64(array.as_binary::<i64>().value(row))?,
        DataType::BinaryView => base64(array.as_binary_view().value(row))?,
        DataType::FixedSizeBinary(_) => base64(array.as_fixed_size_binary().value(row))?,
        DataType::List(_) => list(&array.as_list::<i32>().value(row))?,
        DataType::LargeList(_) => list(&array.as_list::<i64>().value(row))?,
        DataType::FixedSizeList(..) => list(&array.as_fixed_size_list().value(row))?,
        DataType::Struct(fields) => {
            let columns = array.as_struct().columns();
            let mut object = Map::with_capacity(fields.len());
            for (field, column) in fields.iter().zip(columns) {
                object.insert(field.name().clone(), cell(column.as_ref(), row)?);
            }
            object.into()
        }
        DataType::Map(..) => list(&array.as_map().value(row))?,
        DataType::Dictionary(..) => {
            let dictionary = array.as_any_dictionary();
            let key = dictionary.normalized_keys()[row];
            cell(dictionary.values().as_ref(), key)?
        }
        _ => ArrayFormatter::try_new(array, &FORMAT)
            .and_then(|format| format.value(row).try_to_string())
            .map_err(|error| PackError::internal(error.to_string()))?
            .into(),
    })
}

/// A float, or its name when JSON has no number for it.
pub fn number(value: f64) -> Value {
    if value.is_finite() {
        value.into()
    } else if value.is_nan() {
        "NaN".into()
    } else if value > 0.0 {
        "Infinity".into()
    } else {
        "-Infinity".into()
    }
}

/// Keeps `0.1` of a narrow float from turning into `0.10000000149011612`.
fn shortest(text: &str, exact: f64) -> Value {
    number(text.parse().unwrap_or(exact))
}

fn base64(bytes: &[u8]) -> PackResult<Value> {
    serde_json::to_value(Bytes(bytes.to_vec())).map_err(PackError::from)
}

fn list(items: &dyn Array) -> PackResult<Value> {
    (0..items.len())
        .map(|row| cell(items, row))
        .collect::<PackResult<Vec<_>>>()
        .map(Value::Array)
}

/// One row as an array, in column order.
pub fn row(batch: &RecordBatch, row: usize) -> PackResult<Value> {
    batch
        .columns()
        .iter()
        .map(|column| cell(column.as_ref(), row))
        .collect::<PackResult<Vec<_>>>()
        .map(Value::Array)
}

/// Rows kept for a JSON answer, within a number of rows and a number of bytes.
///
/// An answer travels in one message of limited size, so a few very wide rows have to stop it just
/// like many narrow ones.
#[derive(Debug)]
pub struct Rows {
    rows: Vec<Value>,
    most_rows: usize,
    bytes_left: usize,
    cut: bool,
}

impl Rows {
    pub fn new(most_rows: usize, most_bytes: usize) -> Self {
        Self {
            rows: Vec::new(),
            most_rows,
            bytes_left: most_bytes,
            cut: false,
        }
    }

    pub fn len(&self) -> usize {
        self.rows.len()
    }

    pub fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }

    /// True once a row was left out.
    pub fn is_cut(&self) -> bool {
        self.cut
    }

    /// Adds a row and says whether there was room for it.
    pub fn push(&mut self, row: Value) -> bool {
        let size = weight(&row);
        if self.cut || self.rows.len() >= self.most_rows || size > self.bytes_left {
            self.cut = true;
            return false;
        }
        self.bytes_left -= size;
        self.rows.push(row);
        true
    }

    pub fn into_values(self) -> Vec<Value> {
        self.rows
    }
}

/// About how many bytes a value takes as JSON.
fn weight(value: &Value) -> usize {
    match value {
        Value::Null | Value::Bool(_) => 6,
        Value::Number(_) => 20,
        Value::String(text) => text.len() + 3,
        Value::Array(items) => 2 + items.iter().map(weight).sum::<usize>(),
        Value::Object(fields) => {
            2 + fields
                .iter()
                .map(|(name, value)| name.len() + 4 + weight(value))
                .sum::<usize>()
        }
    }
}

/// Name of a data type in the answers of the data packs, for example `decimal(10,2)`.
pub fn type_name(data_type: &DataType) -> String {
    let unit = |unit: &TimeUnit| match unit {
        TimeUnit::Second => "s",
        TimeUnit::Millisecond => "ms",
        TimeUnit::Microsecond => "us",
        TimeUnit::Nanosecond => "ns",
    };
    match data_type {
        DataType::Null => "null".into(),
        DataType::Boolean => "bool".into(),
        DataType::Utf8 | DataType::LargeUtf8 | DataType::Utf8View => "string".into(),
        DataType::Binary
        | DataType::LargeBinary
        | DataType::BinaryView
        | DataType::FixedSizeBinary(_) => "binary".into(),
        DataType::Date32 | DataType::Date64 => "date".into(),
        DataType::Time32(_) | DataType::Time64(_) => "time".into(),
        DataType::Timestamp(of, None) => format!("timestamp({})", unit(of)),
        DataType::Timestamp(of, Some(zone)) => format!("timestamp({},{zone})", unit(of)),
        DataType::Duration(of) => format!("duration({})", unit(of)),
        DataType::Interval(of) => match of {
            IntervalUnit::YearMonth => "interval(month)".into(),
            IntervalUnit::DayTime => "interval(day)".into(),
            IntervalUnit::MonthDayNano => "interval".into(),
        },
        DataType::Decimal32(precision, scale)
        | DataType::Decimal64(precision, scale)
        | DataType::Decimal128(precision, scale)
        | DataType::Decimal256(precision, scale) => format!("decimal({precision},{scale})"),
        DataType::List(item)
        | DataType::ListView(item)
        | DataType::LargeList(item)
        | DataType::LargeListView(item)
        | DataType::FixedSizeList(item, _) => format!("list<{}>", type_name(item.data_type())),
        DataType::Struct(fields) => {
            let fields: Vec<String> = fields
                .iter()
                .map(|field| format!("{}: {}", field.name(), type_name(field.data_type())))
                .collect();
            format!("struct<{}>", fields.join(", "))
        }
        DataType::Map(entries, _) => match entries.data_type() {
            DataType::Struct(fields) if fields.len() == 2 => format!(
                "map<{}, {}>",
                type_name(fields[0].data_type()),
                type_name(fields[1].data_type())
            ),
            _ => "map".into(),
        },
        DataType::Dictionary(_, value) => type_name(value),
        DataType::RunEndEncoded(_, value) => type_name(value.data_type()),
        other => other.to_string().to_lowercase(),
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use arrow::array::{
        ArrayRef, BinaryArray, Date32Array, Decimal128Array, DictionaryArray, Float32Array,
        Float64Array, Int64Array, ListArray, StructArray, TimestampMillisecondArray, UInt64Array,
    };
    use arrow::datatypes::Field;
    use serde_json::json;

    use super::*;

    fn column(array: &dyn Array) -> PackResult<Value> {
        list(array)
    }

    #[test]
    fn keeps_every_digit() -> Result<(), Box<dyn std::error::Error>> {
        assert_eq!(
            column(&Int64Array::from(vec![Some(1 << 53), Some(i64::MIN), None]))?,
            json!([9_007_199_254_740_992_i64, "-9223372036854775808", null])
        );
        assert_eq!(
            column(&UInt64Array::from(vec![u64::MAX]))?,
            json!(["18446744073709551615"])
        );
        assert_eq!(column(&Float32Array::from(vec![0.1]))?, json!([0.1]));
        assert_eq!(
            column(&Float64Array::from(vec![
                f64::NAN,
                f64::INFINITY,
                -f64::INFINITY,
                0.5
            ]))?,
            json!(["NaN", "Infinity", "-Infinity", 0.5])
        );
        let decimal = Decimal128Array::from(vec![123_450, -5]).with_precision_and_scale(20, 3)?;
        assert_eq!(column(&decimal)?, json!(["123.450", "-0.005"]));
        Ok(())
    }

    #[test]
    fn writes_times_bytes_and_nested_values() -> Result<(), Box<dyn std::error::Error>> {
        assert_eq!(
            column(&Date32Array::from(vec![20_000]))?,
            json!(["2024-10-04"])
        );
        let stamp = TimestampMillisecondArray::from(vec![1_798_761_600_000]);
        assert_eq!(column(&stamp)?, json!(["2027-01-01T00:00:00"]));
        assert_eq!(
            column(&stamp.with_timezone("Asia/Seoul"))?,
            json!(["2027-01-01T09:00:00+09:00"])
        );
        assert_eq!(
            column(&BinaryArray::from(vec![&b"\0\xff"[..]]))?,
            json!(["AP8="])
        );
        let words: DictionaryArray<Int32Type> = vec![Some("가"), None].into_iter().collect();
        assert_eq!(column(&words)?, json!(["가", null]));
        let items = ListArray::from_iter_primitive::<Int32Type, _, _>([Some([Some(1), None])]);
        let nested = StructArray::from(vec![(
            Arc::new(Field::new("items", items.data_type().clone(), true)),
            Arc::new(items) as ArrayRef,
        )]);
        assert_eq!(column(&nested)?, json!([{ "items": [1, null] }]));
        assert_eq!(type_name(nested.data_type()), "struct<items: list<int32>>");
        Ok(())
    }

    #[test]
    fn stops_at_the_first_limit() {
        let mut few = Rows::new(2, 1_000);
        assert!(few.push(json!([1])) && few.push(json!([2])) && !few.is_cut());
        assert!(!few.push(json!([3])) && few.is_cut());
        let mut wide = Rows::new(100, 50);
        assert!(wide.push(json!(["short"])));
        assert!(!wide.push(json!(["x".repeat(60)])));
        assert!(!wide.push(json!([1])), "no gap in the middle");
        assert_eq!(wide.into_values(), [json!(["short"])]);
    }
}

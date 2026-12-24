//! Values as floats, for statistics: numbers as they are, dates and times in milliseconds.

use std::sync::Arc;

use arrow::array::{Array, ArrayRef, AsArray, Float64Array, Int64Array};
use arrow::compute::cast;
use arrow::datatypes::{DataType, Float64Type, Int64Type, TimeUnit};
use arrow::error::ArrowError;
use data_parquet::value::cell;
use lattice_pack_sdk::PackResult;
use serde_json::Value;

/// What a column holds, as far as statistics are concerned.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Whole,
    Real,
    Time,
    Text,
    Flag,
    /// Bytes, lists and structs.
    Other,
}

impl Kind {
    pub fn of(data_type: &DataType) -> Self {
        use DataType as T;
        match data_type {
            T::Dictionary(_, value) => Self::of(value),
            T::RunEndEncoded(_, value) => Self::of(value.data_type()),
            T::Date32 | T::Date64 | T::Timestamp(..) | T::Time32(_) | T::Time64(_) => Self::Time,
            T::Utf8 | T::LargeUtf8 | T::Utf8View => Self::Text,
            T::Boolean => Self::Flag,
            T::Decimal32(_, 0) | T::Decimal64(_, 0) | T::Decimal128(_, 0) | T::Decimal256(_, 0) => {
                Self::Whole
            }
            kind if kind.is_integer() => Self::Whole,
            kind if kind.is_numeric() => Self::Real,
            _ => Self::Other,
        }
    }

    /// True when values have an order and distances.
    pub fn is_measured(self) -> bool {
        matches!(self, Self::Whole | Self::Real | Self::Time)
    }
}

const DAY: f64 = 86_400_000.0;

/// Factor from the unit to milliseconds.
fn per_unit(unit: TimeUnit) -> f64 {
    match unit {
        TimeUnit::Second => 1_000.0,
        TimeUnit::Millisecond => 1.0,
        TimeUnit::Microsecond => 1e-3,
        TimeUnit::Nanosecond => 1e-6,
    }
}

fn factor(data_type: &DataType) -> f64 {
    match data_type {
        DataType::Date32 => DAY,
        DataType::Timestamp(unit, _) | DataType::Time32(unit) | DataType::Time64(unit) => {
            per_unit(*unit)
        }
        _ => 1.0,
    }
}

/// Dates and times in milliseconds.
pub fn milliseconds(array: &ArrayRef) -> Result<ArrayRef, ArrowError> {
    let factor = factor(array.data_type());
    let units = match array.data_type() {
        DataType::Date32 | DataType::Time32(_) => {
            cast(&cast(array, &DataType::Int32)?, &DataType::Int64)?
        }
        _ => cast(array, &DataType::Int64)?,
    };
    let units = units.as_primitive::<Int64Type>();
    // WHY: dividing keeps whole milliseconds whole, where multiplying by a fraction does not.
    let (times, parts) = if factor < 1.0 {
        (1.0, (1.0 / factor).round())
    } else {
        (factor, 1.0)
    };
    let values: Float64Array = units.unary(|value| value as f64 * times / parts);
    Ok(Arc::new(values))
}

/// The values as floats, or nothing for a column without numbers.
pub fn floats(array: &ArrayRef) -> Result<Option<Float64Array>, ArrowError> {
    let array = match array.data_type() {
        DataType::Dictionary(_, value) => cast(array, value)?,
        DataType::RunEndEncoded(_, value) => cast(array, value.data_type())?,
        _ => array.clone(),
    };
    let values = match Kind::of(array.data_type()) {
        Kind::Time => milliseconds(&array)?,
        Kind::Whole | Kind::Real => cast(&array, &DataType::Float64)?,
        _ => return Ok(None),
    };
    Ok(Some(values.as_primitive::<Float64Type>().clone()))
}

/// Shows a float of [`floats`] the way that values of the column are shown.
pub fn shown(value: f64, data_type: &DataType) -> PackResult<Value> {
    match data_type {
        DataType::Dictionary(_, inner) => return shown(value, inner),
        DataType::RunEndEncoded(_, inner) => return shown(value, inner.data_type()),
        _ => {}
    }
    match Kind::of(data_type) {
        Kind::Time => {
            let units = Int64Array::from(vec![(value / factor(data_type)).floor() as i64]);
            let units: ArrayRef = Arc::new(units);
            let units = match data_type {
                DataType::Date32 | DataType::Time32(_) => cast(&units, &DataType::Int32),
                _ => Ok(units),
            };
            let shown = units
                .and_then(|units| cast(&units, data_type))
                .map_err(|error| data_parquet::fail("statistics", &error))?;
            cell(shown.as_ref(), 0)
        }
        Kind::Whole if value.fract() == 0.0 && value.abs() < 9e15 => Ok((value as i64).into()),
        _ => Ok(data_parquet::value::number(value)),
    }
}

/// A float for people: twelve digits are more than any statistic here knows.
pub fn rounded(value: f64) -> Value {
    let short = format!("{value:.11e}").parse().unwrap_or(value);
    data_parquet::value::number(short)
}

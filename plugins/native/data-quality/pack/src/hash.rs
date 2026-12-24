//! 128 bits for every value, so that values can be counted and compared without keeping them.
//!
//! Equal values have equal hashes whatever their type is: `7` as an `int32`, as a `float64` and as
//! the decimal `7.00` all agree, so that keys match across tables. With 128 bits, two different
//! values among a billion collide with a chance of about one in 10^21.

use arrow::array::{Array, ArrayRef, AsArray};
use arrow::compute::cast;
use arrow::datatypes::{
    DataType, Decimal128Type, Decimal256Type, Float64Type, Int64Type, UInt64Type,
};
use arrow::error::ArrowError;
use arrow::row::{RowConverter, SortField};
use twox_hash::XxHash3_128;

const NUMBER: u64 = 1;
const REAL: u64 = 2;
const TEXT: u64 = 3;
const BYTES: u64 = 4;
const TIME: u64 = 5;
const OTHER: u64 = 6;

/// Largest float whose neighbours are whole numbers too.
const WHOLE: f64 = 9_007_199_254_740_992.0;

fn whole(value: i128) -> u128 {
    XxHash3_128::oneshot_with_seed(NUMBER, &value.to_le_bytes())
}

fn real(value: f64) -> u128 {
    if value.fract() == 0.0 && value.abs() <= WHOLE {
        return whole(value as i128);
    }
    let bits = if value.is_nan() { f64::NAN } else { value }.to_bits();
    XxHash3_128::oneshot_with_seed(REAL, &bits.to_le_bytes())
}

fn decimal(value: i128, scale: i8) -> u128 {
    let (mut value, mut scale) = (value, scale);
    while scale > 0 && value % 10 == 0 {
        value /= 10;
        scale -= 1;
    }
    while scale < 0 {
        match value.checked_mul(10) {
            Some(larger) => value = larger,
            None => break,
        }
        scale += 1;
    }
    if scale == 0 {
        return whole(value);
    }
    // WHY: a decimal fraction equals the float that people write the same way.
    real(value as f64 / 10_f64.powi(scale.into()))
}

pub fn text(value: &str) -> u128 {
    XxHash3_128::oneshot_with_seed(TEXT, value.as_bytes())
}

/// Hashes of several columns become one.
pub fn join(parts: impl Iterator<Item = u128>) -> u128 {
    let bytes: Vec<u8> = parts.flat_map(u128::to_le_bytes).collect();
    XxHash3_128::oneshot_with_seed(OTHER, &bytes)
}

/// True for types whose values have a hash.
pub fn can_hash(data_type: &DataType) -> bool {
    RowConverter::supports_fields(&[SortField::new(data_type.clone())])
}

/// The hash of every value; nothing for missing ones.
pub fn hashes(array: &ArrayRef) -> Result<Vec<Option<u128>>, ArrowError> {
    use DataType as T;
    let count = array.len();
    let present = |hash: &dyn Fn(usize) -> u128| {
        (0..count)
            .map(|row| array.is_valid(row).then(|| hash(row)))
            .collect::<Vec<_>>()
    };
    Ok(match array.data_type() {
        T::Dictionary(_, value) => return hashes(&cast(array, value)?),
        T::Int64 => {
            let values = array.as_primitive::<Int64Type>().values();
            present(&|row| whole(values[row].into()))
        }
        T::UInt64 => {
            let values = array.as_primitive::<UInt64Type>().values();
            present(&|row| whole(values[row].into()))
        }
        T::Boolean => {
            let values = array.as_boolean();
            present(&|row| whole(values.value(row).into()))
        }
        T::Float64 => {
            let values = array.as_primitive::<Float64Type>().values();
            present(&|row| real(values[row]))
        }
        T::Decimal128(_, scale) => {
            let values = array.as_primitive::<Decimal128Type>().values();
            present(&|row| decimal(values[row], *scale))
        }
        T::Decimal256(_, scale) => {
            let values = array.as_primitive::<Decimal256Type>().values();
            present(&|row| match values[row].to_i128() {
                Some(value) => decimal(value, *scale),
                None => XxHash3_128::oneshot_with_seed(OTHER, &values[row].to_le_bytes()),
            })
        }
        // WHY: a small float is compared by the digits that people see and not by its tail.
        T::Float16 | T::Float32 => {
            let texts = cast(array, &T::Utf8)?;
            let texts = texts.as_string::<i32>();
            present(&|row| real(texts.value(row).parse().unwrap_or(f64::NAN)))
        }
        kind if kind.is_integer() => return hashes(&cast(array, &T::Int64)?),
        T::Decimal32(..) | T::Decimal64(..) => {
            let scale = match array.data_type() {
                T::Decimal32(_, scale) | T::Decimal64(_, scale) => *scale,
                _ => 0,
            };
            return hashes(&cast(array, &T::Decimal128(38, scale))?);
        }
        T::Utf8 => {
            let values = array.as_string::<i32>();
            present(&|row| text(values.value(row)))
        }
        T::LargeUtf8 => {
            let values = array.as_string::<i64>();
            present(&|row| text(values.value(row)))
        }
        T::Utf8View => {
            let values = array.as_string_view();
            present(&|row| text(values.value(row)))
        }
        T::Binary | T::LargeBinary | T::BinaryView | T::FixedSizeBinary(_) => {
            let values = cast(array, &T::LargeBinary)?;
            let values = values.as_binary::<i64>();
            present(&|row| XxHash3_128::oneshot_with_seed(BYTES, values.value(row)))
        }
        T::Date32 | T::Date64 | T::Timestamp(..) => {
            let times = crate::number::milliseconds(array)?;
            let values = times.as_primitive::<Float64Type>().values();
            present(&|row| {
                XxHash3_128::oneshot_with_seed(TIME, &values[row].to_bits().to_le_bytes())
            })
        }
        other => {
            let converter = RowConverter::new(vec![SortField::new(other.clone())])?;
            let rows = converter.convert_columns(std::slice::from_ref(array))?;
            present(&|row| XxHash3_128::oneshot_with_seed(OTHER, rows.row(row).as_ref()))
        }
    })
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use arrow::array::{
        Decimal128Array, Float32Array, Float64Array, Int32Array, StringArray, UInt8Array,
    };

    use super::*;

    fn all(array: impl Array + 'static) -> Result<Vec<Option<u128>>, ArrowError> {
        hashes(&(Arc::new(array) as ArrayRef))
    }

    #[test]
    fn equal_numbers_agree_across_types() -> Result<(), ArrowError> {
        let expected = all(Int32Array::from(vec![Some(7), Some(0), None]))?;
        assert_eq!(
            all(UInt8Array::from(vec![Some(7), Some(0), None]))?,
            expected
        );
        assert_eq!(
            all(Float64Array::from(vec![Some(7.0), Some(-0.0), None]))?,
            expected
        );
        let decimals = Decimal128Array::from(vec![Some(700), Some(0), None]);
        assert_eq!(all(decimals.with_precision_and_scale(9, 2)?)?, expected);
        let tenth = all(Float32Array::from(vec![0.1]))?;
        assert_eq!(all(Float64Array::from(vec![0.1]))?, tenth);
        assert_eq!(
            all(Decimal128Array::from(vec![10]).with_precision_and_scale(9, 2)?)?,
            tenth
        );
        assert_ne!(all(StringArray::from(vec!["7"]))?[0], expected[0]);
        Ok(())
    }
}

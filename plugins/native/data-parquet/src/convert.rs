//! Finds out which types the texts of a column stand for, and converts them.

use std::sync::Arc;

use arrow::array::{Array, ArrayRef, AsArray, BooleanArray, StringArray};
use arrow::compute::kernels::cast_utils::string_to_datetime;
use arrow::compute::{cast_with_options, CastOptions};
use arrow::datatypes::{DataType, TimeUnit};
use lattice_pack_sdk::{PackError, PackResult};

use crate::value::type_name;

/// Types that a text can stand for, as a set.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Kinds(u8);

impl Kinds {
    const TRUTH: u8 = 1;
    const WHOLE: u8 = 2;
    const NUMBER: u8 = 4;
    const DATE: u8 = 8;
    const TIME: u8 = 16;
    const ZONED: u8 = 32;
    const ANY: u8 = 63;

    fn of(text: &str) -> Self {
        let bytes = text.as_bytes();
        let Some(first) = bytes.first() else {
            return Self(0);
        };
        Self(match first {
            b't' | b'T' | b'f' | b'F' => {
                if text.eq_ignore_ascii_case("true") || text.eq_ignore_ascii_case("false") {
                    Self::TRUTH
                } else {
                    0
                }
            }
            b'0'..=b'9' | b'-' | b'+' | b'.' => match number(bytes) {
                Some(kinds) => kinds,
                None => date(bytes, text),
            },
            _ => 0,
        })
    }

    pub fn is_text(self) -> bool {
        self.0 == 0
    }
}

/// Numbers as people write them: `12`, `-0.5`, `1,234.5`, `1e9`. A number with a leading zero is
/// an identifier such as a phone number or a postal code and stays a text.
fn number(bytes: &[u8]) -> Option<u8> {
    let digits = bytes
        .strip_prefix(b"-")
        .or_else(|| bytes.strip_prefix(b"+"))
        .unwrap_or(bytes);
    let (whole, rest) = digits.split_at(
        digits
            .iter()
            .position(|b| !matches!(b, b'0'..=b'9' | b','))
            .unwrap_or(digits.len()),
    );
    let grouped = whole.contains(&b',');
    if grouped {
        let mut groups = whole.split(|b| *b == b',');
        let first = groups.next()?.len();
        if !(1..=3).contains(&first) || !groups.all(|group| group.len() == 3) {
            return None;
        }
    }
    if whole.len() > 1 && whole[0] == b'0' {
        return if rest.is_empty() { Some(0) } else { None };
    }
    if rest.is_empty() {
        if whole.is_empty() {
            return None;
        }
        let count = whole.iter().filter(|b| **b != b',').count();
        // WHY: more digits than a float keeps would come back changed, as for an account number.
        return Some(match count {
            0..=18 => Kinds::WHOLE | Kinds::NUMBER,
            _ => 0,
        });
    }
    let (fraction, exponent) = match rest.iter().position(|b| matches!(b, b'e' | b'E')) {
        Some(at) => (&rest[..at], Some(&rest[at + 1..])),
        None => (rest, None),
    };
    let fraction = match fraction {
        [] => fraction,
        [b'.', digits @ ..] => digits,
        _ => return None,
    };
    let all_digits = |part: &[u8]| part.iter().all(u8::is_ascii_digit);
    let exponent_fits = exponent.is_none_or(|part| {
        let part = part
            .strip_prefix(b"-")
            .or_else(|| part.strip_prefix(b"+"))
            .unwrap_or(part);
        (1..=3).contains(&part.len()) && all_digits(part)
    });
    (all_digits(fraction) && exponent_fits && whole.len() + fraction.len() > 0)
        .then_some(Kinds::NUMBER)
}

fn date(bytes: &[u8], text: &str) -> u8 {
    let Some(day) = bytes.get(..10) else {
        return 0;
    };
    let mark = day[4];
    let shaped = matches!(mark, b'-' | b'/' | b'.')
        && day[7] == mark
        && day
            .iter()
            .enumerate()
            .all(|(at, byte)| matches!(at, 4 | 7) || byte.is_ascii_digit());
    if !shaped {
        return 0;
    }
    if bytes.len() == 10 {
        let text = dashed(text);
        return if is_time(&text) {
            Kinds::DATE | Kinds::TIME
        } else {
            0
        };
    }
    if !matches!(bytes[10], b' ' | b'T') || !is_time(&dashed(text)) {
        return 0;
    }
    let time = &bytes[11..];
    if time.ends_with(b"Z") || time.iter().any(|b| matches!(b, b'+' | b'-')) {
        Kinds::ZONED
    } else {
        Kinds::TIME
    }
}

fn is_time(text: &str) -> bool {
    "+00:00"
        .parse::<arrow::array::timezone::Tz>()
        .is_ok_and(|utc| string_to_datetime(&utc, text).is_ok())
}

/// `2024/01/02` and `2024.01.02` with the dashes of ISO 8601.
fn dashed(text: &str) -> String {
    text.char_indices()
        .map(|(at, c)| {
            if matches!(at, 4 | 7) && matches!(c, '/' | '.') {
                '-'
            } else {
                c
            }
        })
        .collect()
}

/// Watches the texts of one column.
#[derive(Debug, Clone, Copy)]
pub struct Guess {
    kinds: Kinds,
    seen: bool,
}

impl Default for Guess {
    fn default() -> Self {
        Self {
            kinds: Kinds(Kinds::ANY),
            seen: false,
        }
    }
}

impl Guess {
    pub fn watch(&mut self, texts: &StringArray) {
        if self.kinds.is_text() || texts.null_count() == texts.len() {
            return;
        }
        for text in texts.iter().flatten() {
            self.kinds.0 &= Kinds::of(text.trim()).0;
            self.seen = true;
            if self.kinds.is_text() {
                return;
            }
        }
    }

    pub fn data_type(self) -> DataType {
        let has = |kind: u8| self.seen && self.kinds.0 & kind != 0;
        if has(Kinds::TRUTH) {
            DataType::Boolean
        } else if has(Kinds::WHOLE) {
            DataType::Int64
        } else if has(Kinds::NUMBER) {
            DataType::Float64
        } else if has(Kinds::DATE) {
            DataType::Date32
        } else if has(Kinds::TIME) {
            DataType::Timestamp(TimeUnit::Microsecond, None)
        } else if has(Kinds::ZONED) {
            DataType::Timestamp(TimeUnit::Microsecond, Some("UTC".into()))
        } else {
            DataType::Utf8
        }
    }
}

/// What happens with a value that is not of its type.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OnError {
    #[default]
    Fail,
    Null,
}

/// A column in another type, and how many values became missing on the way.
///
/// `first_row` is the number of the first value for the error, counted from 1.
pub fn convert(
    array: &ArrayRef,
    to: &DataType,
    name: &str,
    first_row: u64,
    on_error: OnError,
) -> PackResult<(ArrayRef, u64)> {
    if array.data_type() == to {
        return Ok((array.clone(), 0));
    }
    let cleaned = match array.data_type() {
        DataType::Utf8 => cleaned(array.as_string(), to),
        _ => None,
    };
    let source = cleaned.as_ref().unwrap_or(array);
    let made = cast_with_options(source, to, &CastOptions::default()).map_err(|error| {
        PackError::invalid(format!(
            "`{name}` is {} and cannot become {}: {error}",
            type_name(array.data_type()),
            type_name(to)
        ))
    })?;
    let lost = made.null_count().saturating_sub(array.null_count());
    if lost > 0 && on_error == OnError::Fail {
        let at = (0..array.len()).find(|row| made.is_null(*row) && array.is_valid(*row));
        let row = at.unwrap_or_default();
        let value = crate::value::cell(array.as_ref(), row)?;
        return Err(PackError::invalid(format!(
            "`{name}` in row {} is {value}, which is not {}",
            first_row + row as u64,
            type_name(to)
        )));
    }
    Ok((made, lost as u64))
}

/// Without the spaces, group separators and other date marks that Arrow does not read.
fn cleaned(texts: &StringArray, to: &DataType) -> Option<ArrayRef> {
    let numeric = to.is_numeric();
    let dates = matches!(
        to,
        DataType::Date32 | DataType::Date64 | DataType::Timestamp(..)
    );
    if !(numeric || dates || *to == DataType::Boolean) {
        return None;
    }
    let odd = |text: &str| {
        let bytes = text.as_bytes();
        text.len() != text.trim().len()
            || numeric && bytes.contains(&b',')
            || numeric && bytes.first() == Some(&b'+')
            || dates && matches!(bytes.get(4), Some(b'/' | b'.'))
    };
    if !texts.iter().flatten().any(odd) {
        return None;
    }
    let made: StringArray = texts
        .iter()
        .map(|text| {
            text.map(|text| {
                let text = text.trim();
                if dates {
                    dashed(text)
                } else if numeric && number(text.as_bytes()).is_some() {
                    text.trim_start_matches('+').replace(',', "")
                } else {
                    text.to_string()
                }
            })
        })
        .collect();
    Some(Arc::new(made))
}

/// Texts with some of them taken as missing.
pub fn without(texts: &StringArray, missing: &[String]) -> StringArray {
    let keep: BooleanArray = texts
        .iter()
        .map(|text| Some(text.is_some_and(|text| !missing.iter().any(|m| m == text.trim()))))
        .collect();
    let nulls = arrow::buffer::NullBuffer::new(keep.values().clone());
    let nulls = arrow::buffer::NullBuffer::union(Some(&nulls), texts.nulls());
    let (offsets, values, _) = texts.clone().into_parts();
    StringArray::new(offsets, values, nulls)
}

/// The type that holds the values of both, for tables that are joined end to end.
pub fn common(a: &DataType, b: &DataType) -> DataType {
    use DataType::{
        Boolean, Date32, Date64, Dictionary, Float32, Float64, Int64, Null, Timestamp, Utf8,
    };
    match (a, b) {
        _ if a == b => a.clone(),
        (Null, other) | (other, Null) => other.clone(),
        (Dictionary(_, value), other) | (other, Dictionary(_, value)) => common(value, other),
        (Boolean, _) | (_, Boolean) => Utf8,
        _ if a.is_integer() && b.is_integer() => {
            if a.is_unsigned_integer() && b.is_unsigned_integer() {
                if a.primitive_width() >= b.primitive_width() {
                    a.clone()
                } else {
                    b.clone()
                }
            } else {
                Int64
            }
        }
        (Float32, other) | (other, Float32)
            if matches!(other, DataType::Int8 | DataType::Int16) =>
        {
            Float32
        }
        _ if a.is_numeric() && b.is_numeric() => Float64,
        (Date32 | Date64, Timestamp(unit, zone)) | (Timestamp(unit, zone), Date32 | Date64) => {
            Timestamp(*unit, zone.clone())
        }
        (Date32, Date64) | (Date64, Date32) => Date32,
        (Timestamp(x, first), Timestamp(y, second)) if first.is_some() == second.is_some() => {
            Timestamp(*x.max(y), first.clone())
        }
        _ => Utf8,
    }
}

#[cfg(test)]
mod tests {
    use serde_json::{json, Value};

    use super::*;
    use crate::value::cell;

    fn guess(texts: &[&str]) -> String {
        let mut guess = Guess::default();
        guess.watch(&StringArray::from(texts.to_vec()));
        type_name(&guess.data_type())
    }

    #[test]
    fn guesses_what_people_mean() {
        for (texts, kind) in [
            (vec!["1", "-2", "+3"], "int64"),
            (vec!["1,234", "12", "1,234,567"], "int64"),
            (vec!["1", "2.5", "1,000.25", ".5", "1e9"], "float64"),
            (vec!["01012345678", "1"], "string"),
            (vec!["007"], "string"),
            (vec!["1234567890123456789012"], "string"),
            (vec!["1,23"], "string"),
            (vec!["true", "FALSE"], "bool"),
            (vec!["true", "1"], "string"),
            (vec!["2024-01-02", "2024/02/29", "2024.03.01"], "date"),
            (vec!["2024-02-30"], "string"),
            (vec!["2024-01-02", "2024-01-02 03:04:05"], "timestamp(us)"),
            (
                vec!["2024-01-02T03:04:05+09:00", "2024-01-02T03:04:05Z"],
                "timestamp(us,UTC)",
            ),
            (vec!["10.0.0.1"], "string"),
            (vec!["-", "1"], "string"),
            (vec!["2024"], "int64"),
            (vec![""], "string"),
            (vec!["서울"], "string"),
        ] {
            assert_eq!(guess(&texts), kind, "{texts:?}");
        }
    }

    fn converted(texts: &[&str], to: &str, on_error: OnError) -> PackResult<(Vec<Value>, u64)> {
        let array: ArrayRef = Arc::new(StringArray::from(texts.to_vec()));
        let to = crate::schema::parse_type(to)?;
        let (made, lost) = convert(&array, &to, "금액", 5, on_error)?;
        let values = (0..made.len())
            .map(|row| cell(made.as_ref(), row))
            .collect::<PackResult<_>>()?;
        Ok((values, lost))
    }

    #[test]
    fn converts_and_says_what_it_could_not() -> PackResult<()> {
        let all = OnError::Fail;
        assert_eq!(
            converted(&["1,234", " 5 ", "+6"], "int64", all)?.0,
            [json!(1234), json!(5), json!(6)]
        );
        assert_eq!(
            converted(&["1,234.50"], "decimal(10,2)", all)?.0,
            [json!("1234.50")]
        );
        assert_eq!(
            converted(&["2024.03.01"], "date", all)?.0,
            [json!("2024-03-01")]
        );
        assert_eq!(
            converted(&["2024/03/01 09:00", "2024-03-01"], "timestamp(ms)", all)?.0,
            [json!("2024-03-01T09:00:00"), json!("2024-03-01T00:00:00")]
        );
        assert_eq!(
            converted(&["1", "x", "2"], "int64", OnError::Null)?,
            (vec![json!(1), json!(null), json!(2)], 1)
        );
        let error = converted(&["1", "x"], "int64", all)
            .err()
            .map(|e| e.message);
        assert_eq!(
            error.as_deref(),
            Some("`금액` in row 6 is \"x\", which is not int64")
        );
        Ok(())
    }

    #[test]
    fn joins_types_without_losing_values() {
        use DataType::{Date32, Float64, Int32, Int64, UInt64, Utf8};
        let zoned = DataType::Timestamp(TimeUnit::Millisecond, None);
        assert_eq!(common(&Int32, &Int64), Int64);
        assert_eq!(common(&Int64, &Float64), Float64);
        assert_eq!(common(&Date32, &zoned), zoned);
        assert_eq!(common(&Int64, &Utf8), Utf8);
        assert_eq!(common(&UInt64, &UInt64), UInt64);
    }
}

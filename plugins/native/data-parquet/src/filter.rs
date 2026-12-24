//! Conditions on rows: what they mean for a batch, and what they rule out for a part of a file
//! of which only the smallest and the largest values are known.
//!
//! Every condition is true or false and never unknown. A missing value meets `ne`, `not_in` and
//! `is_null` and nothing else, as people expect from "everything except Seoul". `NaN` is a value
//! that is there, is unequal to every number and is in no order with any.

use std::sync::Arc;

use arrow::array::{
    Array, ArrayRef, AsArray, BooleanArray, RecordBatch, Scalar, StringArray, UInt64Array,
};
use arrow::buffer::BooleanBuffer;
use arrow::compute::kernels::{boolean, cmp};
use arrow::compute::{cast_with_options, CastOptions};
use arrow::datatypes::{DataType, Float32Type, Float64Type, Schema};
use arrow::error::ArrowError;
use lattice_pack_sdk::{PackError, PackResult};
use serde_json::Value;

use crate::error::fail;
use crate::schema::position;
use crate::value::type_name;

/// Most values in one list.
const MOST_VALUES: usize = 10_000;
/// Deepest nesting of `and`, `or` and `not`.
const DEEPEST: usize = 32;

/// A condition whose columns and values fit a schema.
#[derive(Debug, Clone)]
pub enum Filter {
    And(Vec<Filter>),
    Or(Vec<Filter>),
    Not(Box<Filter>),
    Test(Test),
}

/// One comparison with one column.
#[derive(Debug, Clone)]
pub struct Test {
    pub column: usize,
    pub name: String,
    check: Check,
    /// The type in which values are compared.
    data_type: DataType,
}

#[derive(Debug, Clone)]
enum Check {
    Compare(Order, ArrayRef),
    Among {
        values: Vec<ArrayRef>,
        null: bool,
        inside: bool,
    },
    Like(ArrayRef),
    Null(bool),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Order {
    Equal,
    NotEqual,
    Less,
    LessOrEqual,
    Greater,
    GreaterOrEqual,
}

/// What is known about the values of some rows of one column.
pub struct Bounds {
    pub smallest: ArrayRef,
    pub largest: ArrayRef,
    pub nulls: UInt64Array,
    pub rows: UInt64Array,
}

/// For every part of a file, whether some of its rows may meet a condition or may fail it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reach {
    pub may_meet: Vec<bool>,
    pub may_fail: Vec<bool>,
}

impl Reach {
    pub fn unknown(parts: usize) -> Self {
        Self {
            may_meet: vec![true; parts],
            may_fail: vec![true; parts],
        }
    }

    pub fn negated(self) -> Self {
        Self {
            may_meet: self.may_fail,
            may_fail: self.may_meet,
        }
    }

    pub fn and(self, other: &Self) -> Self {
        let both = |a: &[bool], b: &[bool]| a.iter().zip(b).map(|(a, b)| *a && *b).collect();
        let any = |a: &[bool], b: &[bool]| a.iter().zip(b).map(|(a, b)| *a || *b).collect();
        Self {
            may_meet: both(&self.may_meet, &other.may_meet),
            may_fail: any(&self.may_fail, &other.may_fail),
        }
    }
}

impl Filter {
    /// Reads a condition such as `{"and": [{"column": "a", "op": "gt", "value": 3}, …]}`.
    pub fn parse(input: &Value, schema: &Schema) -> PackResult<Self> {
        parse(input, schema, "", 0)
    }

    /// Every test, in the order of the text.
    pub fn tests(&self) -> Vec<&Test> {
        match self {
            Self::And(all) | Self::Or(all) => all.iter().flat_map(Self::tests).collect(),
            Self::Not(inner) => inner.tests(),
            Self::Test(test) => vec![test],
        }
    }

    /// Which rows meet the condition. `column` finds the position in `batch` of a column of the
    /// schema that the condition was made for.
    pub fn select(
        &self,
        batch: &RecordBatch,
        column: &dyn Fn(usize) -> usize,
    ) -> Result<BooleanArray, ArrowError> {
        let all = |filters: &[Self], start: bool, join: Join| {
            let everything = BooleanArray::new(uniform(start, batch.num_rows()), None);
            filters.iter().try_fold(everything, |so_far, filter| {
                join(&so_far, &filter.select(batch, column)?)
            })
        };
        match self {
            Self::And(filters) => all(filters, true, boolean::and),
            Self::Or(filters) => all(filters, false, boolean::or),
            Self::Not(filter) => boolean::not(&filter.select(batch, column)?),
            Self::Test(test) => test.select(batch.column(column(test.column))),
        }
    }

    /// What is possible in every part of a file. `bounds` gives what the file says about a column.
    pub fn reach(
        &self,
        parts: usize,
        bounds: &dyn Fn(&Test) -> Option<Bounds>,
    ) -> Result<Reach, ArrowError> {
        match self {
            Self::And(filters) => {
                let all = Reach {
                    may_meet: vec![true; parts],
                    may_fail: vec![false; parts],
                };
                filters.iter().try_fold(all, |so_far, filter| {
                    Ok(so_far.and(&filter.reach(parts, bounds)?))
                })
            }
            // WHY: one of them holds exactly when not all of them fail.
            Self::Or(filters) => {
                let all = Reach {
                    may_meet: vec![true; parts],
                    may_fail: vec![false; parts],
                };
                filters
                    .iter()
                    .try_fold(all, |so_far, filter| {
                        Ok(so_far.and(&filter.reach(parts, bounds)?.negated()))
                    })
                    .map(Reach::negated)
            }
            Self::Not(filter) => filter.reach(parts, bounds).map(Reach::negated),
            Self::Test(test) => match bounds(test) {
                Some(bounds) => test.reach(&bounds),
                None => Ok(Reach::unknown(parts)),
            },
        }
    }
}

type Join = fn(&BooleanArray, &BooleanArray) -> Result<BooleanArray, ArrowError>;

fn uniform(value: bool, length: usize) -> BooleanBuffer {
    if value {
        BooleanBuffer::new_set(length)
    } else {
        BooleanBuffer::new_unset(length)
    }
}

/// Missing answers become `value`.
fn known(array: &BooleanArray, value: bool) -> BooleanArray {
    match array.nulls() {
        None => array.clone(),
        Some(nulls) if value => BooleanArray::new(array.values() | &!nulls.inner(), None),
        Some(nulls) => BooleanArray::new(array.values() & nulls.inner(), None),
    }
}

/// True for values that are there and are no number. What lies under a missing value is left
/// over from a decoder and can be anything.
fn is_nan(array: &dyn Array) -> Option<BooleanBuffer> {
    let found = match array.data_type() {
        DataType::Float64 => {
            let values = array.as_primitive::<Float64Type>().values();
            BooleanBuffer::collect_bool(values.len(), |i| values[i].is_nan())
        }
        DataType::Float32 => {
            let values = array.as_primitive::<Float32Type>().values();
            BooleanBuffer::collect_bool(values.len(), |i| values[i].is_nan())
        }
        _ => return None,
    };
    Some(match array.nulls() {
        Some(nulls) => &found & nulls.inner(),
        None => found,
    })
}

impl Order {
    fn apply(self, array: &ArrayRef, value: &ArrayRef) -> Result<BooleanArray, ArrowError> {
        let value = Scalar::new(value.clone());
        match self {
            Self::Equal => cmp::eq(array, &value),
            Self::NotEqual => cmp::neq(array, &value),
            Self::Less => cmp::lt(array, &value),
            Self::LessOrEqual => cmp::lt_eq(array, &value),
            Self::Greater => cmp::gt(array, &value),
            Self::GreaterOrEqual => cmp::gt_eq(array, &value),
        }
    }
}

impl Test {
    fn select(&self, array: &ArrayRef) -> Result<BooleanArray, ArrowError> {
        if let Check::Null(wanted) = &self.check {
            let nulls = arrow::compute::is_null(array)?;
            return if *wanted {
                Ok(nulls)
            } else {
                boolean::not(&nulls)
            };
        }
        let array = in_type(array, &self.data_type)?;
        let missing_meets = self.missing_meets();
        let found = match &self.check {
            Check::Compare(order, value) => order.apply(&array, value)?,
            Check::Among { values, inside, .. } => {
                let mut found = BooleanArray::new(uniform(false, array.len()), None);
                for value in values {
                    let equal = known(&Order::Equal.apply(&array, value)?, false);
                    found = boolean::or(&found, &equal)?;
                }
                let found = BooleanArray::new(found.values().clone(), array.nulls().cloned());
                if *inside {
                    found
                } else {
                    boolean::not(&found)?
                }
            }
            Check::Like(pattern) => arrow::compute::ilike(&array, &Scalar::new(pattern.clone()))?,
            Check::Null(_) => return Err(ArrowError::ComputeError("handled above".into())),
        };
        let found = known(&found, missing_meets);
        Ok(match is_nan(&array) {
            // WHY: sorted order puts NaN above every number, and a file does not say where it is.
            Some(nan) if self.unequal() => BooleanArray::new(found.values() | &nan, None),
            Some(nan) => BooleanArray::new(found.values() & &!&nan, None),
            None => found,
        })
    }

    fn missing_meets(&self) -> bool {
        match &self.check {
            Check::Compare(order, _) => *order == Order::NotEqual,
            Check::Among { null, inside, .. } => null == inside,
            Check::Like(_) => false,
            Check::Null(wanted) => *wanted,
        }
    }

    /// True when the test asks for everything else.
    fn unequal(&self) -> bool {
        matches!(
            &self.check,
            Check::Compare(Order::NotEqual, _) | Check::Among { inside: false, .. }
        )
    }

    fn reach(&self, bounds: &Bounds) -> Result<Reach, ArrowError> {
        let parts = bounds.smallest.len();
        // WHY: without a count, there may be missing values, and all may be missing.
        let nulls = |part: usize| bounds.nulls.is_null(part) || bounds.nulls.value(part) > 0;
        let present = |part: usize| {
            bounds.nulls.is_null(part)
                || bounds.rows.is_null(part)
                || bounds.nulls.value(part) < bounds.rows.value(part)
        };
        let missing_meets = self.missing_meets();
        let (meet, miss) = match &self.check {
            Check::Null(wanted) => (vec![!wanted; parts], vec![*wanted; parts]),
            Check::Like(_) => (vec![true; parts], vec![true; parts]),
            _ => self.present_reach(bounds)?,
        };
        Ok(Reach {
            may_meet: (0..parts)
                .map(|part| present(part) && meet[part] || nulls(part) && missing_meets)
                .collect(),
            may_fail: (0..parts)
                .map(|part| present(part) && miss[part] || nulls(part) && !missing_meets)
                .collect(),
        })
    }

    /// Whether values that are there may meet or fail the test.
    fn present_reach(&self, bounds: &Bounds) -> Result<(Vec<bool>, Vec<bool>), ArrowError> {
        let smallest = in_type(&bounds.smallest, &self.data_type)?;
        let largest = in_type(&bounds.largest, &self.data_type)?;
        let holds = |order: Order, side: &ArrayRef, value: &ArrayRef| {
            // WHY: bounds that the file does not have rule out nothing.
            order.apply(side, value).map(|found| known(&found, true))
        };
        let both = |a: &BooleanArray, b: &BooleanArray| -> Vec<bool> {
            (a.values() & b.values()).iter().collect()
        };
        let may_equal = |value: &ArrayRef| {
            Ok::<_, ArrowError>(both(
                &holds(Order::LessOrEqual, &smallest, value)?,
                &holds(Order::GreaterOrEqual, &largest, value)?,
            ))
        };
        let may_differ = |value: &ArrayRef| {
            let (low, high) = (
                holds(Order::Less, &smallest, value)?,
                holds(Order::Greater, &largest, value)?,
            );
            Ok::<_, ArrowError>((low.values() | high.values()).iter().collect::<Vec<bool>>())
        };
        // WHY: bounds leave NaN out, so with floats some value may always differ.
        let floats = matches!(self.data_type, DataType::Float32 | DataType::Float64);
        let always = vec![true; smallest.len()];
        let one_side = |order: Order, value: &ArrayRef, side: &ArrayRef| {
            Ok::<_, ArrowError>(
                holds(order, side, value)?
                    .values()
                    .iter()
                    .collect::<Vec<_>>(),
            )
        };
        let (mut meet, mut miss) = match &self.check {
            Check::Compare(Order::Equal, value) => (may_equal(value)?, may_differ(value)?),
            Check::Compare(Order::NotEqual, value) => (may_differ(value)?, may_equal(value)?),
            Check::Compare(order, value) => {
                let (low, high) = (&smallest, &largest);
                let (near, far, opposite) = match order {
                    Order::Less => (low, high, Order::GreaterOrEqual),
                    Order::LessOrEqual => (low, high, Order::Greater),
                    Order::Greater => (high, low, Order::LessOrEqual),
                    _ => (high, low, Order::Less),
                };
                (
                    one_side(*order, value, near)?,
                    one_side(opposite, value, far)?,
                )
            }
            Check::Among { values, inside, .. } => {
                let mut any = vec![false; smallest.len()];
                for value in values {
                    for (any, equal) in any.iter_mut().zip(may_equal(value)?) {
                        *any |= equal;
                    }
                }
                let other = match values.as_slice() {
                    [] => always.clone(),
                    [value] => may_differ(value)?,
                    _ => always.clone(),
                };
                if *inside {
                    (any, other)
                } else {
                    (other, any)
                }
            }
            Check::Like(_) | Check::Null(_) => (always.clone(), always.clone()),
        };
        if floats {
            if self.unequal() {
                meet = always;
            } else {
                miss = always;
            }
        }
        Ok((meet, miss))
    }
}

/// The values in the type for comparing, unpacked from a dictionary if need be.
fn in_type(array: &ArrayRef, data_type: &DataType) -> Result<ArrayRef, ArrowError> {
    if array.data_type() == data_type {
        Ok(array.clone())
    } else {
        cast_with_options(array, data_type, &CastOptions::default())
    }
}

fn parse(input: &Value, schema: &Schema, place: &str, depth: usize) -> PackResult<Filter> {
    let wrong = |text: &str| PackError::invalid(text).at(place);
    if depth > DEEPEST {
        return Err(wrong("the condition is nested too deeply"));
    }
    let parts = input
        .as_object()
        .ok_or_else(|| wrong("a condition is an object"))?;
    if let Some(key) = ["and", "or", "not"]
        .into_iter()
        .find(|key| parts.contains_key(*key))
    {
        if parts.len() != 1 {
            return Err(wrong(&format!("`{key}` stands alone in its object")));
        }
        let inner = &parts[key];
        let place = format!("{place}/{key}");
        if key == "not" {
            return parse(inner, schema, &place, depth + 1).map(|f| Filter::Not(Box::new(f)));
        }
        let list = inner
            .as_array()
            .filter(|list| !list.is_empty())
            .ok_or_else(|| wrong(&format!("`{key}` takes a list of conditions")))?;
        let filters = list
            .iter()
            .enumerate()
            .map(|(index, one)| parse(one, schema, &format!("{place}/{index}"), depth + 1))
            .collect::<PackResult<Vec<Filter>>>()?;
        return Ok(if key == "and" {
            Filter::And(filters)
        } else {
            Filter::Or(filters)
        });
    }
    if let Some(other) = parts
        .keys()
        .find(|key| !["column", "op", "value"].contains(&key.as_str()))
    {
        return Err(wrong(&format!("`{other}` is no part of a condition")));
    }
    let text = |key: &str| {
        parts
            .get(key)
            .and_then(Value::as_str)
            .ok_or_else(|| wrong(&format!("the condition needs `{key}`")))
    };
    let name = text("column")?;
    let column = position(schema, name).map_err(|error| error.at(format!("{place}/column")))?;
    let value = parts.get("value").unwrap_or(&Value::Null);
    test(schema, column, text("op")?, value)
        .map(Filter::Test)
        .map_err(|error| match error.field {
            Some(_) => error,
            None => error.at(format!("{place}/value")),
        })
}

fn test(schema: &Schema, column: usize, op: &str, value: &Value) -> PackResult<Test> {
    let field = schema.field(column);
    let plain = match field.data_type() {
        DataType::Dictionary(_, values) => values.as_ref().clone(),
        other => other.clone(),
    };
    let order = match op {
        "eq" => Some(Order::Equal),
        "ne" => Some(Order::NotEqual),
        "lt" => Some(Order::Less),
        "le" => Some(Order::LessOrEqual),
        "gt" => Some(Order::Greater),
        "ge" => Some(Order::GreaterOrEqual),
        _ => None,
    };
    let (check, data_type) = match (op, order) {
        (_, Some(order)) => {
            let (values, data_type) = literals(&[value], &plain, field.name())?;
            let value = values
                .into_iter()
                .next()
                .ok_or_else(|| PackError::invalid("the comparison needs a value"))?;
            (Check::Compare(order, value), data_type)
        }
        ("in" | "not_in", _) => {
            let list = value
                .as_array()
                .filter(|list| !list.is_empty() && list.len() <= MOST_VALUES)
                .ok_or_else(|| {
                    PackError::invalid(format!("give a list of 1 to {MOST_VALUES} values"))
                })?;
            let present: Vec<&Value> = list.iter().filter(|value| !value.is_null()).collect();
            let null = present.len() < list.len();
            let (values, data_type) = literals(&present, &plain, field.name())?;
            let inside = op == "in";
            (
                Check::Among {
                    values,
                    null,
                    inside,
                },
                data_type,
            )
        }
        ("contains" | "starts_with" | "ends_with", _) => {
            let text = value
                .as_str()
                .ok_or_else(|| PackError::invalid("search for a text"))?;
            let mut pattern = String::new();
            if op != "starts_with" {
                pattern.push('%');
            }
            for c in text.chars() {
                if matches!(c, '%' | '_' | '\\') {
                    pattern.push('\\');
                }
                pattern.push(c);
            }
            if op != "ends_with" {
                pattern.push('%');
            }
            (
                Check::Like(Arc::new(StringArray::from(vec![pattern]))),
                DataType::Utf8,
            )
        }
        ("is_null" | "is_not_null", _) => (Check::Null(op == "is_null"), plain),
        _ => {
            return Err(PackError::invalid(format!(
                "`{op}` is no comparison; there are eq, ne, lt, le, gt, ge, in, not_in, contains, \
                 starts_with, ends_with, is_null and is_not_null"
            )));
        }
    };
    Ok(Test {
        column,
        name: field.name().clone(),
        check,
        data_type,
    })
}

/// The values as arrays of one element, and the type in which the column is compared with them.
fn literals(
    values: &[&Value],
    column: &DataType,
    name: &str,
) -> PackResult<(Vec<ArrayRef>, DataType)> {
    let texts = values
        .iter()
        .map(|value| match value {
            Value::String(text) => Ok(text.clone()),
            Value::Number(number) => Ok(number.to_string()),
            Value::Bool(flag) => Ok(flag.to_string()),
            _ => Err(PackError::invalid(
                "compare with one text, number or truth value",
            )),
        })
        .collect::<PackResult<Vec<String>>>()?;
    let numeric = column.is_numeric();
    if !numeric
        && !matches!(
            column,
            DataType::Utf8
                | DataType::LargeUtf8
                | DataType::Utf8View
                | DataType::Boolean
                | DataType::Date32
                | DataType::Date64
                | DataType::Time32(_)
                | DataType::Time64(_)
                | DataType::Timestamp(..)
        )
    {
        return Err(PackError::invalid(format!(
            "`{name}` is {} and cannot be compared",
            type_name(column)
        )));
    }
    let convert = |text: &str, to: &DataType| -> PackResult<Option<ArrayRef>> {
        let text: ArrayRef = Arc::new(StringArray::from(vec![text]));
        let made = cast_with_options(&text, to, &CastOptions::default())
            .map_err(|error| fail(name, &error))?;
        Ok(made.is_valid(0).then_some(made))
    };
    let exact = texts
        .iter()
        .map(|text| {
            let made = convert(text, column)?;
            let (Some(made), DataType::Decimal128(..) | DataType::Decimal256(..)) = (&made, column)
            else {
                return Ok(made);
            };
            // WHY: a decimal column would round the value, and 1.005 is not 1.01.
            let back = cast_with_options(made, &DataType::Float64, &CastOptions::default())
                .map_err(|error| fail(name, &error))?;
            let same = text
                .parse::<f64>()
                .is_ok_and(|value| value == back.as_primitive::<Float64Type>().value(0));
            Ok(same.then(|| made.clone()))
        })
        .collect::<PackResult<Option<Vec<ArrayRef>>>>()?;
    if let Some(exact) = exact {
        return Ok((exact, column.clone()));
    }
    let wrong = |text: &str| {
        PackError::invalid(format!(
            "`{text}` cannot be compared with `{name}`, which is {}",
            type_name(column)
        ))
    };
    if !numeric {
        let bad = texts
            .iter()
            .find(|text| !matches!(convert(text, column), Ok(Some(_))))
            .map_or("the value", String::as_str);
        return Err(wrong(bad));
    }
    let floats = texts
        .iter()
        .map(|text| convert(text, &DataType::Float64)?.ok_or_else(|| wrong(text)))
        .collect::<PackResult<Vec<ArrayRef>>>()?;
    Ok((floats, DataType::Float64))
}

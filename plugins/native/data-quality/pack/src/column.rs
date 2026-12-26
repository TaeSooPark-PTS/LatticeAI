//! What two readings of a column find out.

use std::collections::HashMap;

use arrow::array::{Array, ArrayRef, AsArray, Float64Array};
use arrow::datatypes::DataType;
use data_parquet::fail;
use lattice_pack_sdk::PackResult;
use serde_json::Value;

use crate::bins;
use crate::hash::{can_hash, hashes};
use crate::number::{floats, Kind};
use crate::sketch::distinct::Distinct;
use crate::sketch::frequent::Frequent;
use crate::sketch::quantile::Quantiles;
use crate::text::{short, Example, Texts, EXAMPLES};

/// Values that are counted exactly in the second reading.
const CANDIDATES: usize = 200;
/// Share of the middle half of the values, beyond its ends, from which a value is an outlier.
const FAR: f64 = 3.0;

/// Mean, spread and lopsidedness, updated value by value (Pébay, 2008).
#[derive(Debug, Clone, Copy, Default)]
pub struct Moments {
    pub count: u64,
    pub mean: f64,
    second: f64,
    third: f64,
}

impl Moments {
    fn add(&mut self, value: f64) {
        let before = self.count as f64;
        self.count += 1;
        let count = self.count as f64;
        let distance = value - self.mean;
        let step = distance / count;
        let square = distance * step * before;
        self.mean += step;
        self.third += square * step * (count - 2.0) - 3.0 * step * self.second;
        self.second += square;
    }

    /// Standard deviation of the values as a sample.
    pub fn deviation(&self) -> Option<f64> {
        (self.count > 1).then(|| (self.second / (self.count - 1) as f64).sqrt())
    }

    pub fn skew(&self) -> Option<f64> {
        let count = self.count as f64;
        (self.count > 2 && self.second > 0.0)
            .then(|| count.sqrt() * self.third / self.second.powf(1.5))
    }
}

/// Numbers and times after the first reading.
#[derive(Debug, Clone, Default)]
pub struct Numbers {
    pub moments: Moments,
    pub smallest: Option<f64>,
    pub largest: Option<f64>,
    pub quantiles: Quantiles,
    pub zeros: u64,
    pub negatives: u64,
    pub not_a_number: u64,
    pub infinite: u64,
}

impl Numbers {
    fn add(&mut self, value: f64) {
        if value.is_nan() {
            self.not_a_number += 1;
            return;
        }
        if value.is_infinite() {
            self.infinite += 1;
            return;
        }
        self.moments.add(value);
        self.quantiles.add(value);
        self.smallest = Some(self.smallest.map_or(value, |least| least.min(value)));
        self.largest = Some(self.largest.map_or(value, |most| most.max(value)));
        self.zeros += u64::from(value == 0.0);
        self.negatives += u64::from(value < 0.0);
    }

    /// Values below the first and above the second are far from all others.
    pub fn fences(&self) -> Option<(f64, f64)> {
        let quarters = self.quantiles.at(&[0.25, 0.75]);
        let [low, high] = quarters.as_slice() else {
            return None;
        };
        let width = high - low;
        (width > 0.0 && self.moments.count >= 20).then(|| (low - FAR * width, high + FAR * width))
    }

    /// The part of the column that a histogram shows, without a few values far away.
    fn range(&self) -> Option<(f64, f64)> {
        let (low, high) = (self.smallest?, self.largest?);
        let ends = self.quantiles.at(&[0.005, 0.995]);
        match ends.as_slice() {
            [from, to] if to > from && high - low > 10.0 * (to - from) => Some((*from, *to)),
            _ => Some((low, high)),
        }
    }
}

/// A column during the first reading.
pub struct First {
    pub name: String,
    pub data_type: DataType,
    pub nullable: bool,
    pub kind: Kind,
    pub missing: u64,
    pub distinct: Option<Distinct>,
    pub frequent: Frequent,
    pub numbers: Option<Numbers>,
    pub texts: Option<Texts>,
    /// Depends on every value and its row, so that equal columns have equal prints.
    pub print: u128,
}

const ODD: u128 = 0x9E37_79B9_7F4A_7C15_F39C_C060_5CED_C835;

/// The hash of a missing value, for prints of rows and columns.
const MISSING: u128 = 0x5851_F42D_4C95_7F2D_1405_7B7E_F767_814F;

pub fn mix(so_far: u128, hash: Option<u128>) -> u128 {
    let mixed = (so_far ^ hash.unwrap_or(MISSING)).wrapping_mul(ODD);
    mixed ^ (mixed >> 64)
}

impl First {
    pub fn new(name: &str, data_type: &DataType, nullable: bool, most_exact: usize) -> Self {
        let kind = Kind::of(data_type);
        let plain = match data_type {
            DataType::Dictionary(_, value) => value.as_ref(),
            other => other,
        };
        Self {
            name: name.to_string(),
            data_type: data_type.clone(),
            nullable,
            kind,
            missing: 0,
            distinct: can_hash(plain).then(|| Distinct::new(most_exact)),
            frequent: Frequent::new(),
            numbers: kind.is_measured().then(Numbers::default),
            texts: (kind == Kind::Text).then(Texts::default),
            print: 0,
        }
    }

    /// Takes the next values, and adds them to the prints of their rows.
    pub fn add(&mut self, first: u64, array: &ArrayRef, rows: &mut [u128]) -> PackResult<()> {
        let wrong = |error| fail(&self.name, &error);
        self.missing += array.logical_null_count() as u64;
        if let Some(distinct) = &mut self.distinct {
            for (hash, row) in hashes(array).map_err(wrong)?.into_iter().zip(rows) {
                *row = mix(*row, hash);
                self.print = mix(self.print, hash);
                if let Some(hash) = hash {
                    distinct.add(hash);
                    self.frequent.add(hash);
                }
            }
        }
        if let (Some(numbers), Some(values)) = (&mut self.numbers, floats(array).map_err(wrong)?) {
            values.iter().flatten().for_each(|value| numbers.add(value));
        }
        if let Some(texts) = &mut self.texts {
            each_text(array, &mut |row, text| {
                texts.add(first + row as u64 + 1, text);
            })
            .map_err(wrong)?;
        }
        Ok(())
    }

    pub fn present(&self, rows: u64) -> u64 {
        rows - self.missing
    }
}

/// Calls `each` for the texts that are there.
pub fn each_text(
    array: &ArrayRef,
    each: &mut dyn FnMut(usize, &str),
) -> Result<(), arrow::error::ArrowError> {
    let mut all = |texts: &mut dyn Iterator<Item = Option<&str>>| {
        for (row, text) in texts.enumerate() {
            if let Some(text) = text {
                each(row, text);
            }
        }
    };
    match array.data_type() {
        DataType::Utf8 => all(&mut array.as_string::<i32>().iter()),
        DataType::LargeUtf8 => all(&mut array.as_string::<i64>().iter()),
        DataType::Utf8View => all(&mut array.as_string_view().iter()),
        other => {
            return Err(arrow::error::ArrowError::CastError(format!(
                "{other} is no text"
            )));
        }
    }
    Ok(())
}

/// What an earlier profile wants to have counted: values up to each edge, and certain values.
#[derive(Debug, Clone, Default)]
pub struct Against {
    pub edges: Vec<f64>,
    pub values: Vec<u128>,
}

/// Values far away.
#[derive(Debug, Clone, Default)]
pub struct Outliers {
    pub rows: u64,
    /// The farthest ones, with their distance from the fence.
    farthest: Vec<(f64, u64, f64)>,
}

impl Outliers {
    fn add(&mut self, row: u64, value: f64, distance: f64) {
        self.rows += 1;
        let place = self
            .farthest
            .partition_point(|(other, _, _)| *other >= distance);
        if place < EXAMPLES {
            self.farthest.insert(place, (distance, row, value));
            self.farthest.truncate(EXAMPLES);
        }
    }

    /// Rows and values, the farthest first.
    pub fn examples(&self) -> impl Iterator<Item = (u64, f64)> + '_ {
        self.farthest.iter().map(|(_, row, value)| (*row, *value))
    }
}

/// A frequent value.
#[derive(Debug, Clone, Default)]
pub struct Common {
    pub value: Value,
    pub count: u64,
}

/// A column during the second reading.
#[derive(Debug, Clone, Default)]
pub struct Second {
    /// Edges and counts of the histogram, and what lies outside.
    pub edges: Vec<f64>,
    pub counts: Vec<u64>,
    pub below: u64,
    pub above: u64,
    pub fences: Option<(f64, f64)>,
    pub outliers: Outliers,
    /// Counts for `cuts`: up to each one, and one more for what is above the last.
    pub cuts: Vec<f64>,
    pub cut_counts: Vec<u64>,
    pub common: HashMap<u128, Common>,
    /// True when `common` holds every value of the column.
    pub whole: bool,
    pub against: Against,
    pub against_edges: Vec<u64>,
    pub against_values: HashMap<u128, u64>,
}

/// Cuts of a snapshot, at equal shares of the column.
const CUTS: usize = 40;

impl Second {
    pub fn new(first: &First, bars: usize, against: Against) -> Self {
        let mut second = Self {
            against_edges: vec![0; against.edges.len() + 1],
            against_values: against.values.iter().map(|hash| (*hash, 0)).collect(),
            against,
            ..Self::default()
        };
        if let Some(numbers) = &first.numbers {
            if let Some((low, high)) = numbers.range() {
                second.edges = bins::edges(first.kind, low, high, bars);
                second.counts = vec![0; second.edges.len().saturating_sub(1)];
            }
            second.fences = numbers.fences();
            let shares: Vec<f64> = (1..CUTS).map(|cut| cut as f64 / CUTS as f64).collect();
            second.cuts = numbers.quantiles.at(&shares);
            second.cuts.dedup();
            second.cut_counts = vec![0; second.cuts.len() + 1];
        }
        let (common, whole) = first.frequent.most(CANDIDATES);
        second.common = common
            .into_iter()
            .map(|hash| (hash, Common::default()))
            .collect();
        second.whole = whole;
        second
    }

    pub fn add(&mut self, first: u64, array: &ArrayRef, column: &First) -> PackResult<()> {
        let wrong = |error| fail(&column.name, &error);
        if column.distinct.is_some() && !(self.common.is_empty() && self.against.values.is_empty())
        {
            for (row, hash) in hashes(array).map_err(wrong)?.into_iter().enumerate() {
                let Some(hash) = hash else { continue };
                if let Some(common) = self.common.get_mut(&hash) {
                    if common.count == 0 {
                        common.value = match data_parquet::value::cell(array.as_ref(), row)? {
                            Value::String(text) => short(&text).into(),
                            other => other,
                        };
                    }
                    common.count += 1;
                }
                if let Some(count) = self.against_values.get_mut(&hash) {
                    *count += 1;
                }
            }
        }
        if column.numbers.is_some() {
            if let Some(values) = floats(array).map_err(wrong)? {
                self.measure(first, &values);
            }
        }
        Ok(())
    }

    fn measure(&mut self, first: u64, values: &Float64Array) {
        for (row, value) in values.iter().enumerate() {
            let Some(value) = value.filter(|value| value.is_finite()) else {
                continue;
            };
            match bins::bar(&self.edges, value) {
                Some(bar) => self.counts[bar] += 1,
                None if self.edges.first().is_some_and(|low| value < *low) => self.below += 1,
                None => self.above += 1,
            }
            self.cut_counts[self.cuts.partition_point(|cut| *cut < value)] += 1;
            if !self.against.edges.is_empty() {
                let place = self.against.edges.partition_point(|cut| *cut < value);
                self.against_edges[place] += 1;
            }
            if let Some((low, high)) = self.fences {
                if value < low || value > high {
                    let distance = (low - value).max(value - high);
                    self.outliers.add(first + row as u64 + 1, value, distance);
                }
            }
        }
    }

    /// The most frequent values, with those of the same count in the order of their names.
    pub fn top(&self) -> Vec<(u128, &Common)> {
        let mut all: Vec<(u128, &Common)> = self
            .common
            .iter()
            .map(|(hash, common)| (*hash, common))
            .collect();
        all.sort_by_cached_key(|(hash, common)| {
            (
                std::cmp::Reverse(common.count),
                common.value.to_string(),
                *hash,
            )
        });
        all
    }
}

/// An example with a value shown like the others of its column.
pub fn example(row: u64, value: f64, data_type: &DataType) -> PackResult<Example> {
    let value = crate::number::shown(value, data_type)?;
    Ok(Example { row, value })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn moments_match_their_definitions() {
        let values = [2.0, 4.0, 4.0, 5.0, 7.0, 20.0];
        let mut moments = Moments::default();
        values.iter().for_each(|value| moments.add(*value));
        let count = values.len() as f64;
        let mean = values.iter().sum::<f64>() / count;
        let power = |power| {
            values
                .iter()
                .map(|value| (value - mean).powi(power))
                .sum::<f64>()
        };
        let deviation = (power(2) / (count - 1.0)).sqrt();
        let skew = (power(3) / count) / (power(2) / count).powf(1.5);
        assert!((moments.mean - mean).abs() < 1e-12);
        assert!(moments
            .deviation()
            .is_some_and(|found| (found - deviation).abs() < 1e-12));
        assert!(moments
            .skew()
            .is_some_and(|found| (found - skew).abs() < 1e-12));
    }
}

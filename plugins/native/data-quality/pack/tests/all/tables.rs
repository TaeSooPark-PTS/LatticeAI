//! Tables for the tests.

use std::sync::Arc;

use arrow::array::{ArrayRef, Float64Array, Int64Array, StringArray, TimestampMillisecondArray};
pub use data_parquet::testing::{arrow_file, problem, ARROW};
use data_quality_pack::DataQuality;
use lattice_pack_sdk::testing::MemoryHost;
use lattice_pack_sdk::PackResult;
use serde_json::Value;

pub type Columns<'a> = Vec<(&'a str, ArrayRef)>;

/// Numbers without a pattern, the same in every run (SplitMix64).
pub struct Chance(pub u64);

impl Chance {
    pub fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut mixed = self.0;
        mixed = (mixed ^ (mixed >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        mixed = (mixed ^ (mixed >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        mixed ^ (mixed >> 31)
    }

    pub fn below(&mut self, most: u64) -> u64 {
        self.next() % most
    }

    /// From 0 to 1.
    pub fn share(&mut self) -> f64 {
        (self.next() >> 11) as f64 / (1_u64 << 53) as f64
    }

    /// Around 0 with a deviation of 1.
    pub fn normal(&mut self) -> f64 {
        let distance = (-2.0 * (1.0 - self.share()).ln()).sqrt();
        distance * (std::f64::consts::TAU * self.share()).cos()
    }
}

pub fn whole(values: impl IntoIterator<Item = Option<i64>>) -> ArrayRef {
    Arc::new(values.into_iter().collect::<Int64Array>())
}

pub fn real(values: impl IntoIterator<Item = Option<f64>>) -> ArrayRef {
    Arc::new(values.into_iter().collect::<Float64Array>())
}

pub fn text<T: AsRef<str>>(values: impl IntoIterator<Item = Option<T>>) -> ArrayRef {
    Arc::new(values.into_iter().collect::<StringArray>())
}

pub fn times(values: impl IntoIterator<Item = Option<i64>>) -> ArrayRef {
    Arc::new(values.into_iter().collect::<TimestampMillisecondArray>())
}

pub fn host() -> PackResult<MemoryHost> {
    MemoryHost::for_pack::<DataQuality>()
}

pub fn run(host: &MemoryHost, action: &str, input: Value) -> PackResult<Value> {
    host.run::<DataQuality>(action, input)
        .map(|outcome| outcome.output)
}

/// Profiles one table.
pub fn profile(columns: Columns<'_>, input: Value) -> PackResult<Value> {
    let host = host()?.file("table", "t.arrow", ARROW, &arrow_file(columns)?);
    run(&host, "profile", input)
}

/// The entry of a list whose field has this text.
pub fn entry<'a>(list: &'a Value, field: &str, wanted: &str) -> &'a Value {
    let found = list
        .as_array()
        .into_iter()
        .flatten()
        .find(|entry| entry[field] == wanted);
    found.unwrap_or(&Value::Null)
}

pub fn near(found: &Value, wanted: f64, most: f64) -> bool {
    found
        .as_f64()
        .is_some_and(|found| (found - wanted).abs() <= most)
}

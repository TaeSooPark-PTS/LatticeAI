//! Arrow files for the tests.

use std::sync::Arc;

use arrow::array::{
    ArrayRef, Date32Array, Float64Array, Int64Array, RecordBatch, StringArray,
    TimestampMicrosecondArray,
};
use data_duckdb_pack::Duckdb;
use data_parquet::testing::batches_file;
use data_parquet::write::{Format, WriteOptions};
use lattice_pack_sdk::testing::MemoryHost;
use lattice_pack_sdk::PackResult;

pub use data_parquet::testing::{arrow_file, problem, ARROW};

/// Eight sales in two regions over two years. One has no amount and one has no region.
pub fn sales() -> PackResult<Vec<u8>> {
    let days = |text: [&str; 8]| -> PackResult<Date32Array> {
        text.iter()
            .map(|day| {
                arrow::datatypes::Date32Type::parse_day(day).ok_or_else(|| problem("a wrong day"))
            })
            .collect::<PackResult<Vec<i32>>>()
            .map(Date32Array::from)
    };
    arrow_file(vec![
        (
            "id",
            Arc::new(Int64Array::from_iter_values(1..=8)) as ArrayRef,
        ),
        (
            "region",
            Arc::new(StringArray::from(vec![
                Some("서울"),
                Some("서울"),
                Some("부산"),
                Some("부산"),
                Some("서울"),
                None,
                Some("부산"),
                Some("서울"),
            ])),
        ),
        (
            "product",
            Arc::new(StringArray::from(vec![
                "A", "B", "A", "A", "A", "B", "B", "A",
            ])),
        ),
        (
            "amount",
            Arc::new(Float64Array::from(vec![
                Some(10.0),
                Some(20.0),
                Some(30.0),
                Some(50.0),
                Some(40.0),
                Some(5.0),
                None,
                Some(10.0),
            ])),
        ),
        (
            "day",
            Arc::new(days([
                "2025-01-15",
                "2025-02-01",
                "2025-02-28",
                "2025-07-04",
                "2026-01-01",
                "2026-01-02",
                "2026-02-10",
                "2026-12-31",
            ])?),
        ),
        (
            "at",
            Arc::new(
                TimestampMicrosecondArray::from_iter_values(
                    (0..8).map(|hour| 1_767_225_600_000_000 + hour * 3_600_000_000),
                )
                .with_timezone("UTC"),
            ),
        ),
    ])
}

trait Days {
    fn parse_day(text: &str) -> Option<i32>;
}

impl Days for arrow::datatypes::Date32Type {
    fn parse_day(text: &str) -> Option<i32> {
        <Self as arrow::compute::kernels::cast_utils::Parser>::parse(text)
    }
}

pub fn host() -> PackResult<MemoryHost> {
    Ok(MemoryHost::for_pack::<Duckdb>()?.file("tables", "sales.arrow", ARROW, &sales()?))
}

/// A column of whole numbers from zero.
pub fn count_to(rows: i64) -> PackResult<Vec<u8>> {
    let schema = Arc::new(arrow::datatypes::Schema::new(vec![
        arrow::datatypes::Field::new("n", arrow::datatypes::DataType::Int64, true),
        arrow::datatypes::Field::new("group", arrow::datatypes::DataType::Int64, true),
        arrow::datatypes::Field::new("value", arrow::datatypes::DataType::Float64, true),
    ]));
    const BATCH: i64 = 65_536;
    let batches = (0..rows)
        .step_by(BATCH as usize)
        .map(|from| {
            let range = from..(from + BATCH).min(rows);
            RecordBatch::try_new(
                schema.clone(),
                vec![
                    Arc::new(Int64Array::from_iter_values(range.clone())) as ArrayRef,
                    Arc::new(Int64Array::from_iter_values(range.clone().map(|n| n % 97))),
                    Arc::new(Float64Array::from_iter_values(
                        range.map(|n| n as f64 / 7.0),
                    )),
                ],
            )
            .map_err(problem)
        })
        .collect::<PackResult<Vec<_>>>()?;
    batches_file(&batches, Format::Arrow, &WriteOptions::default())
}

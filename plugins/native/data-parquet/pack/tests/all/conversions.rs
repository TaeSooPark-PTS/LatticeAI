//! Files in one format come out the same in another.

use std::sync::Arc;

use arrow::array::{
    ArrayRef, BinaryArray, BooleanArray, Date32Array, Decimal128Array, DictionaryArray,
    Float32Array, Int32Array, Int64Array, ListArray, RecordBatch, StringArray,
    TimestampMicrosecondArray,
};
use arrow::datatypes::Int32Type;
use data_parquet::testing::{batches_file, problem};
use data_parquet::write::{Format, WriteOptions};
use data_parquet_pack::DataParquet;
use lattice_pack_sdk::PackResult;
use serde_json::{json, Value};

use crate::{batch, file_of, host, hosts, message, run};

fn everything() -> PackResult<RecordBatch> {
    let words: DictionaryArray<Int32Type> =
        vec![Some("가"), None, Some("나")].into_iter().collect();
    let stamps = TimestampMicrosecondArray::from(vec![Some(1_704_153_600_000_001), None, Some(-1)]);
    let items: Vec<Option<Vec<Option<i32>>>> = vec![Some(vec![Some(1), None]), None, Some(vec![])];
    let price = Decimal128Array::from(vec![Some(12_345), Some(-1), None])
        .with_precision_and_scale(20, 3)
        .map_err(problem)?;
    batch(vec![
        (
            "정수",
            Arc::new(Int64Array::from(vec![Some(i64::MAX), None, Some(-3)])),
        ),
        (
            "real",
            Arc::new(Float32Array::from(vec![Some(0.1), Some(f32::NAN), None])),
        ),
        (
            "flag",
            Arc::new(BooleanArray::from(vec![Some(true), Some(false), None])),
        ),
        (
            "text",
            Arc::new(StringArray::from(vec![
                Some("a,\"b\"\nc"),
                Some("줄"),
                None,
            ])),
        ),
        (
            "bytes",
            Arc::new(BinaryArray::from(vec![
                Some(&b"\0\xff"[..]),
                None,
                Some(b"x"),
            ])),
        ),
        (
            "day",
            Arc::new(Date32Array::from(vec![Some(0), None, Some(20_000)])),
        ),
        ("at", Arc::new(stamps.with_timezone("Asia/Seoul"))),
        ("price", Arc::new(price)),
        ("words", Arc::new(words)),
        (
            "list",
            Arc::new(ListArray::from_iter_primitive::<Int32Type, _, _>(items)),
        ),
    ])
}

fn rows(name: &str, bytes: &[u8], read: &Value) -> PackResult<Value> {
    Ok(run(&host(name, bytes)?, "query", json!({"read": read}))?["rows"].clone())
}

#[test]
fn columnar_formats_keep_every_value() -> PackResult<()> {
    let options = WriteOptions::default();
    let first = batches_file(&[everything()?], Format::Arrow, &options)?;
    let expected = rows("a", &first, &json!({}))?;
    for compression in ["none", "snappy", "lz4", "zstd", "gzip"] {
        let input = json!({"format": "parquet", "options": {"compression": compression}});
        let outcome = host("a.arrow", &first)?.run::<DataParquet>("convert", input)?;
        assert_eq!(outcome.files[0].name, "a.parquet");
        let parquet = file_of(&outcome)?;
        assert_eq!(outcome.output["bytes"], json!(parquet.len()));
        assert_eq!(rows("b", &parquet, &json!({}))?, expected);
        for format in ["arrow", "arrow_stream"] {
            let outcome =
                host("b", &parquet)?.run::<DataParquet>("convert", json!({"format": format}))?;
            assert_eq!(rows("c", &file_of(&outcome)?, &json!({}))?, expected);
        }
    }
    Ok(())
}

#[test]
fn text_formats_keep_what_they_can() -> PackResult<()> {
    let first = batches_file(&[everything()?], Format::Arrow, &WriteOptions::default())?;
    let host = host("a.arrow", &first)?;
    let expected = rows("a", &first, &json!({}))?;
    let types = json!({
        "정수": "int64", "real": "float32", "at": "timestamp(us,Asia/Seoul)", "price": "decimal(20,3)",
        "day": "date",
    });
    for format in ["csv", "jsonl"] {
        let outcome = host.run::<DataParquet>("convert", json!({"format": format}))?;
        let got = rows("b", &file_of(&outcome)?, &json!({"types": types}))?;
        for (got, expected) in got
            .as_array()
            .into_iter()
            .flatten()
            .zip(expected.as_array().into_iter().flatten())
        {
            let kept = if format == "csv" { 9 } else { 10 };
            assert_eq!(
                got.as_array().map(|row| &row[..kept]),
                expected.as_array().map(|row| &row[..kept])
            );
        }
    }
    Ok(())
}

#[test]
fn many_files_become_one() -> PackResult<()> {
    let host = hosts(&[
        (
            "1월.csv",
            "\u{feff}날짜,금액,메모\n2024-01-02,\"1,000\",a\n2024-01-03,50,\n".as_bytes(),
        ),
        (
            "2월.jsonl",
            "{\"날짜\":\"2024-02-01\",\"금액\":2.5,\"지점\":\"부산\"}\n".as_bytes(),
        ),
    ])?;
    let input = json!({
        "format": "parquet",
        "read": {"types": {"날짜": "date", "지점": "string"}},
        "columns": [{"column": "날짜", "rename": "date"}, {"column": "금액"}, {"column": "지점"}],
        "filter": {"column": "금액", "op": "ne", "value": 50},
        "file_column": "file",
        "name": "합계",
    });
    let outcome = host.run::<DataParquet>("convert", input)?;
    assert_eq!(outcome.files[0].name, "합계.parquet");
    assert_eq!(outcome.output["rows"], json!(2));
    let names = |index: usize| outcome.output["inputs"][index]["missing_columns"].clone();
    assert_eq!((names(0), names(1)), (json!(["지점"]), json!(["메모"])));
    assert_eq!(
        rows("a", &file_of(&outcome)?, &json!({}))?,
        json!([
            ["2024-01-02", 1000.0, null, "1월.csv"],
            ["2024-02-01", 2.5, "부산", "2월.jsonl"]
        ])
    );
    assert_eq!(
        host.reported_progress().last().map(|(done, _)| *done),
        Some(1_000)
    );
    Ok(())
}

#[test]
fn a_condition_on_one_file_and_a_column_of_another() -> PackResult<()> {
    let narrow = batch(vec![(
        "n",
        Arc::new(Int32Array::from(vec![1, 2, 3])) as ArrayRef,
    )])?;
    let wide = batch(vec![
        ("n", Arc::new(Int64Array::from(vec![10, 20])) as ArrayRef),
        ("tag", Arc::new(StringArray::from(vec!["x", "y"]))),
    ])?;
    let options = WriteOptions::default();
    let host = hosts(&[
        (
            "a.parquet",
            &batches_file(&[narrow], Format::Parquet, &options)?,
        ),
        (
            "b.parquet",
            &batches_file(&[wide], Format::Parquet, &options)?,
        ),
    ])?;
    let filter = json!({"or": [{"column": "tag", "op": "eq", "value": "y"}, {"column": "n", "op": "lt", "value": 3}]});
    let input = json!({"format": "arrow", "columns": [{"column": "n"}], "filter": filter});
    let outcome = host.run::<DataParquet>("convert", input)?;
    assert_eq!(
        rows("a", &file_of(&outcome)?, &json!({}))?,
        json!([[1], [2], [20]])
    );
    Ok(())
}

#[test]
fn mistakes_are_refused() -> PackResult<()> {
    let host = host("a.csv", b"a,b\n1,2\n")?;
    for (input, expected) in [
        (
            json!({"format": "csv", "columns": [{"column": "a"}, {"column": "b", "rename": "a"}]}),
            "[/columns]",
        ),
        (json!({"format": "csv", "file_column": "a"}), "[/columns]"),
        (
            json!({"format": "arrow", "options": {"compression": "gzip"}}),
            "`none` []",
        ),
        (
            json!({"format": "csv", "filter": {"column": "c", "op": "is_null"}}),
            "[/filter/column]",
        ),
        (
            json!({"format": "csv", "read": {"types": {"c": "int8"}}}),
            "/types/c]",
        ),
    ] {
        let got = message(run(&host, "convert", input.clone()));
        assert!(got.ends_with(expected), "{input}: {got}");
    }
    Ok(())
}

//! Groups, orders, pages and exports.

use std::sync::Arc;

use arrow::array::{Decimal128Array, Float64Array, Int64Array, StringArray, UInt64Array};
use data_parquet::testing::problem;
use data_parquet_pack::DataParquet;
use lattice_pack_sdk::testing::MemoryHost;
use lattice_pack_sdk::PackResult;
use serde_json::json;

use crate::{batch, file_of, host, message, parquet, run};

fn sales() -> PackResult<MemoryHost> {
    let price = Decimal128Array::from(vec![Some(1_050), Some(995), None, Some(5), Some(1)])
        .with_precision_and_scale(10, 2)
        .map_err(problem)?;
    let table = batch(vec![
        (
            "city",
            Arc::new(StringArray::from(vec![
                Some("서울"),
                Some("부산"),
                Some("서울"),
                None,
                None,
            ])),
        ),
        (
            "count",
            Arc::new(Int64Array::from(vec![
                Some(3),
                Some(1),
                Some(4),
                Some(1),
                None,
            ])),
        ),
        ("price", Arc::new(price)),
        (
            "rate",
            Arc::new(Float64Array::from(vec![1e16, 1.0, -1e16, 1.0, f64::NAN])),
        ),
        (
            "big",
            Arc::new(UInt64Array::from(vec![u64::MAX, u64::MAX, 1, 0, 0])),
        ),
    ])?;
    host("sales.parquet", &parquet(table, 2)?)
}

#[test]
fn groups_without_rounding() -> PackResult<()> {
    let output = run(
        &sales()?,
        "query",
        json!({
            "group_by": ["city"],
            "aggregates": [
                {"function": "count"},
                {"function": "count", "column": "price"},
                {"function": "sum", "column": "count"},
                {"function": "sum", "column": "price", "name": "매출"},
                {"function": "avg", "column": "count"},
                {"function": "min", "column": "price"},
                {"function": "max", "column": "city"},
            ],
            "order_by": [{"column": "매출", "descending": true}],
        }),
    )?;
    let names: Vec<&str> = output["columns"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|c| c["name"].as_str())
        .collect();
    assert_eq!(
        names,
        [
            "city",
            "count",
            "count(price)",
            "sum(count)",
            "매출",
            "avg(count)",
            "min(price)",
            "max(city)"
        ]
    );
    assert_eq!(
        output["rows"],
        json!([
            ["서울", 2, 1, 7, "10.50", 3.5, "10.50", "서울"],
            ["부산", 1, 1, 1, "9.95", 1.0, "9.95", "부산"],
            [null, 2, 2, 1, "0.06", 1.0, "0.01", null],
        ])
    );
    assert_eq!(output["total_rows"], json!(3));
    Ok(())
}

#[test]
fn totals_of_all_rows_or_none() -> PackResult<()> {
    let host = sales()?;
    let aggregates = json!([
        {"function": "sum", "column": "rate"},
        {"function": "sum", "column": "big"},
        {"function": "count"},
        {"function": "max", "column": "count"},
    ]);
    let present = json!({"column": "city", "op": "is_not_null"});
    let output = run(
        &host,
        "query",
        json!({"aggregates": aggregates, "filter": present}),
    )?;
    assert_eq!(output["rows"], json!([[1.0, "36893488147419103231", 3, 4]]));
    let none = json!({"column": "count", "op": "gt", "value": 99});
    let output = run(
        &host,
        "query",
        json!({"aggregates": aggregates, "filter": none}),
    )?;
    assert_eq!(output["rows"], json!([[null, null, 0, null]]));
    let input = json!({"aggregates": aggregates, "group_by": ["city"], "filter": none});
    assert_eq!(run(&host, "query", input)?["rows"], json!([]));
    Ok(())
}

#[test]
fn sorts_and_pages() -> PackResult<()> {
    let rows = 200_000_i64;
    let table = batch(vec![
        ("n", Arc::new(Int64Array::from_iter_values(0..rows))),
        (
            "m",
            Arc::new(Int64Array::from_iter(
                (0..rows).map(|n| (n != 5).then_some(n * 7_919 % 100_003)),
            )),
        ),
    ])?;
    let mut expected: Vec<(i64, i64)> = (0..rows)
        .filter(|n| *n != 5)
        .map(|n| (n * 7_919 % 100_003, n))
        .collect();
    expected.sort_by_key(|(m, n)| (-m, *n));
    let host = host("a.parquet", &parquet(table, 30_000)?)?;
    let input = json!({
        "columns": ["n"],
        "order_by": [{"column": "m", "descending": true}],
        "offset": 1_000,
        "max_rows": 3,
    });
    let output = run(&host, "query", input)?;
    let page: Vec<_> = expected[1_000..1_003]
        .iter()
        .map(|(_, n)| json!([n]))
        .collect();
    assert_eq!(output["rows"], json!(page));
    assert_eq!(output["truncated"], json!(true));
    assert_eq!(output["total_rows"], json!(rows));
    assert_eq!(output["columns"].as_array().map(Vec::len), Some(1));
    let last = json!({"columns": ["n"], "order_by": [{"column": "m"}], "offset": rows - 1});
    assert_eq!(run(&host, "query", last)?["rows"], json!([[5]]));

    let output = run(&host, "query", json!({"max_rows": 2}))?;
    assert_eq!(output["rows"], json!([[0, 0], [1, 7_919]]));
    assert_eq!(output["truncated"], json!(true));
    assert!(output.get("total_rows").is_none());
    assert!(output["scan"]["bytes_read"].as_u64() < output["scan"]["bytes"].as_u64());
    let output = run(&host, "query", json!({"max_rows": 2, "count_rows": true}))?;
    assert_eq!(output["total_rows"], json!(rows));
    Ok(())
}

#[test]
fn exports_every_row_in_order() -> PackResult<()> {
    let outcome = sales()?.run::<DataParquet>(
        "query",
        json!({
            "columns": ["city", "price"],
            "filter": {"column": "price", "op": "is_not_null"},
            "order_by": [{"column": "price"}],
            "max_rows": 1,
            "export": {"format": "csv", "options": {"byte_order_mark": true}},
        }),
    )?;
    assert_eq!(outcome.files[0].name, "sales.csv");
    let text = String::from_utf8(file_of(&outcome)?).map_err(problem)?;
    assert_eq!(
        text,
        "\u{feff}city,price\n,0.01\n,0.05\n부산,9.95\n서울,10.50\n"
    );
    assert_eq!(outcome.output["rows"], json!([[null, "0.01"]]));
    assert_eq!(outcome.output["total_rows"], json!(4));
    Ok(())
}

#[test]
fn mistakes_are_named_where_they_are() -> PackResult<()> {
    let host = sales()?;
    for (input, expected) in [
        (
            json!({"columns": ["town"]}),
            "there are: city, count, price, rate, big [/columns/0]",
        ),
        (
            json!({"filter": {"column": "count", "op": "gt", "value": "many"}}),
            "int64 [/filter/value]",
        ),
        (
            json!({"filter": {"and": [{"column": "count", "op": "near", "value": 1}]}}),
            "is_not_null [/filter/and/0/value]",
        ),
        (
            json!({"filter": {"or": []}}),
            "takes a list of conditions [/filter]",
        ),
        (
            json!({"aggregates": [{"function": "sum", "column": "city"}]}),
            "has no `sum` [/aggregates/0]",
        ),
        (json!({"group_by": ["x"]}), "[/group_by/0]"),
        (
            json!({"order_by": [{"column": "x"}]}),
            "[/order_by/0/column]",
        ),
        (
            json!({"group_by": ["city"], "columns": ["city"]}),
            "[/columns]",
        ),
        (
            json!({"read": {"types": {"count": "number"}}}),
            "[/types/count]",
        ),
    ] {
        let got = message(run(&host, "query", input.clone()));
        assert!(got.ends_with(expected), "{input}: {got}");
    }
    Ok(())
}

//! Tables, queries, parameters, exports and plans.

use std::sync::Arc;

use arrow::array::{
    ArrayRef, Decimal128Array, DictionaryArray, LargeStringArray, ListArray, RecordBatch,
    StringViewArray, Time32SecondArray, TimestampMicrosecondArray, UInt64Array,
};
use arrow::datatypes::{Int32Type, Int8Type};
use data_duckdb_pack::Duckdb;
use data_parquet::{IpcReader, Source};
use lattice_pack_sdk::testing::MemoryHost;
use lattice_pack_sdk::{Bytes, Content, ErrorCode, PackResult};
use serde_json::{json, Value};

use crate::tables::{arrow_file, host, problem, sales, ARROW};

fn ask(sql: &str) -> PackResult<Value> {
    Ok(host()?
        .run::<Duckdb>("query", json!({ "sql": sql }))?
        .output)
}

#[test]
fn lists_tables_with_types_and_samples() -> PackResult<()> {
    let bytes = sales()?;
    let host = host()?
        .file("tables", "2026 매출.v2.arrow", ARROW, &bytes)
        .file("tables", "sales.arrow", ARROW, &bytes);
    let output = host
        .run::<Duckdb>("tables", json!({"sample_rows": 1}))?
        .output;
    let names: Vec<&str> = (0..3)
        .filter_map(|index| output["tables"][index]["table"].as_str())
        .collect();
    assert_eq!(names, ["sales", "t_2026_매출_v2", "sales_2"]);
    let first = &output["tables"][0];
    assert_eq!(first["rows"], 8);
    assert_eq!(
        first["columns"][3],
        json!({"name": "amount", "type": "float64", "nullable": true})
    );
    assert_eq!(
        first["sample"],
        json!([[
            1,
            "서울",
            "A",
            10.0,
            "2025-01-15",
            "2026-01-01T09:00:00+09:00"
        ]])
    );
    let named = host
        .run::<Duckdb>("tables", json!({"names": ["a", "b", "c"]}))?
        .output;
    assert_eq!(named["tables"][2]["table"], "c");
    for wrong in [json!({"names": ["a"]}), json!({"names": ["a", "A", "b"]})] {
        let error = host.run::<Duckdb>("tables", wrong).err();
        assert_eq!(error.map(|error| error.code), Some(ErrorCode::InvalidInput));
    }
    Ok(())
}

#[test]
fn answers_with_types_pages_and_counts() -> PackResult<()> {
    let output = ask(
        "SELECT region, sum(amount) AS total, count(*) AS n FROM sales \
         GROUP BY region ORDER BY region NULLS LAST",
    )?;
    assert_eq!(
        output["rows"],
        json!([["부산", 80.0, 3], ["서울", 80.0, 4], [null, 5.0, 1]])
    );
    assert_eq!(
        output["columns"][2],
        json!({"name": "n", "type": "int64", "nullable": true})
    );
    assert_eq!(
        (&output["truncated"], &output["total_rows"]),
        (&json!(false), &json!(3))
    );
    assert_eq!(output["sources"][0]["file"], "sales.arrow");

    let page = host()?
        .run::<Duckdb>(
            "query",
            json!({"sql": "SELECT id FROM sales ORDER BY id", "max_rows": 2, "offset": 3,
                   "count_rows": true}),
        )?
        .output;
    assert_eq!(page["rows"], json!([[4], [5]]));
    assert_eq!(
        (&page["truncated"], &page["total_rows"]),
        (&json!(true), &json!(8))
    );
    Ok(())
}

#[test]
fn keeps_large_numbers_decimals_and_nested_values() -> PackResult<()> {
    let output = ask(
        "SELECT 170141183460469231731687303715884105727::HUGEINT AS huge, 12.340::DECIMAL(10,3) AS d, \
         [1, NULL] AS list, {'a': 1, 'b': 'x'} AS struct, MAP {'k': 2} AS map, \
         INTERVAL 90 MINUTE AS i, 'x'::BLOB AS blob, DATE '2026-12-24' AS day, \
         TIMESTAMP '2026-12-24 01:02:03' AS t, 'a'::ENUM('a','b') AS e, \
         '123e4567-e89b-12d3-a456-426614174000'::UUID AS u, 'nan'::DOUBLE AS nan",
    )?;
    let row = &output["rows"][0];
    assert!(
        row[0]
            .to_string()
            .contains("170141183460469231731687303715884105727"),
        "{row}"
    );
    assert!(row[1].to_string().contains("12.340"), "{row}");
    assert_eq!(row[2], json!([1, null]));
    assert_eq!(row[3], json!({"a": 1, "b": "x"}));
    assert_eq!(row[7], "2026-12-24");
    assert_eq!(row[9], "a");
    assert_eq!(row[10], "123e4567-e89b-12d3-a456-426614174000");
    Ok(())
}

/// Types that DuckDB lacks arrive as the closest one, with the same values.
#[test]
fn takes_every_common_arrow_type() -> PackResult<()> {
    let list =
        ListArray::from_iter_primitive::<Int32Type, _, _>(vec![Some(vec![Some(1), None]), None]);
    let words: DictionaryArray<Int8Type> = vec![Some("가"), None].into_iter().collect();
    let bytes = arrow_file(vec![
        (
            "large",
            Arc::new(LargeStringArray::from(vec![Some("a"), None])) as ArrayRef,
        ),
        (
            "view",
            Arc::new(StringViewArray::from(vec![
                Some("longer than twelve bytes"),
                None,
            ])),
        ),
        ("dictionary", Arc::new(words)),
        (
            "time",
            Arc::new(Time32SecondArray::from(vec![Some(3_661), None])),
        ),
        (
            "unsigned",
            Arc::new(UInt64Array::from(vec![Some(u64::MAX), None])),
        ),
        (
            "decimal",
            Arc::new(
                Decimal128Array::from(vec![Some(12_345), None])
                    .with_precision_and_scale(20, 2)
                    .map_err(problem)?,
            ),
        ),
        ("list", Arc::new(list)),
        (
            "zoned",
            Arc::new(
                TimestampMicrosecondArray::from(vec![Some(0), None]).with_timezone("Asia/Seoul"),
            ),
        ),
    ])?;
    let host = MemoryHost::for_pack::<Duckdb>()?.file("tables", "t.arrow", ARROW, &bytes);
    let output = host
        .run::<Duckdb>("query", json!({"sql": "FROM t"}))?
        .output;
    assert_eq!(
        output["rows"][0].to_string(),
        "[\"a\",\"longer than twelve bytes\",\"가\",\"01:01:01\",\"18446744073709551615\",\
         \"123.45\",[1,null],\"1970-01-01T09:00:00+09:00\"]"
    );
    assert_eq!(
        output["rows"][1],
        json!([null, null, null, null, null, null, null, null])
    );
    Ok(())
}

#[test]
fn binds_values_by_place_and_by_name() -> PackResult<()> {
    let sql = "SELECT id FROM sales WHERE region = ? AND amount >= ? ORDER BY id";
    let run = |input: Value| host()?.run::<Duckdb>("query", input);
    let placed = run(json!({"sql": sql, "params": ["서울", 20]}))?;
    assert_eq!(placed.output["rows"], json!([[2], [5]]));
    let sql = "SELECT id FROM sales WHERE amount > $least AND region = $region AND $least > 0";
    let named = run(json!({"sql": sql, "params": {"region": "부산", "least": 30.5}}))?;
    assert_eq!(named.output["rows"], json!([[4]]));
    let empty = run(
        json!({"sql": "SELECT count(*) FROM sales WHERE region IS NOT DISTINCT FROM ?",
                           "params": [null]}),
    )?;
    assert_eq!(empty.output["rows"], json!([[1]]));
    for wrong in [
        json!({"sql": sql, "params": {"region": "부산"}}),
        json!({"sql": sql, "params": {"region": "부산", "least": 1, "more": 1}}),
        json!({"sql": "SELECT ?", "params": []}),
        json!({"sql": "SELECT ?", "params": [[1]]}),
    ] {
        let error = run(wrong.clone())
            .err()
            .map(|error| (error.code, error.field));
        assert!(
            matches!(&error, Some((ErrorCode::InvalidInput, Some(field))) if field.starts_with("/params")),
            "{wrong}: {error:?}"
        );
    }
    Ok(())
}

#[test]
fn explains_mistakes() -> PackResult<()> {
    let complaint = |sql: &str| {
        ask(sql)
            .err()
            .map(|error| (error.code, error.message))
            .unwrap_or((ErrorCode::Internal, "it ran".into()))
    };
    let (code, message) = complaint("SELEC id FROM sales");
    assert_eq!(code, ErrorCode::InvalidInput);
    assert!(
        message.contains("SELEC") && message.contains("character"),
        "{message}"
    );
    let (code, message) = complaint("SELECT amoun FROM sales");
    assert_eq!(code, ErrorCode::InvalidInput);
    assert!(message.contains("amount"), "{message}");
    assert!(complaint("SELECT * FROM salez").1.contains("sales"));
    assert_eq!(complaint("SELECT 'a'::INTEGER").0, ErrorCode::InvalidInput);
    Ok(())
}

#[test]
fn exports_the_whole_result() -> PackResult<()> {
    let run = |export: Value| {
        host()?.run::<Duckdb>(
            "query",
            json!({"sql": "SELECT id, region FROM sales ORDER BY id", "max_rows": 1, "export": export}),
        )
    };
    let csv = run(json!({"format": "csv", "name": "지역", "byte_order_mark": true}))?;
    assert_eq!(
        (csv.output["rows"].clone(), csv.output["total_rows"].clone()),
        (json!([[1, "서울"]]), json!(8))
    );
    assert_eq!(csv.files[0].name, "지역.csv");
    let Content::Inline(Bytes(text)) = &csv.files[0].content else {
        return Err(problem("not inline"));
    };
    let text = String::from_utf8_lossy(text);
    assert!(text.starts_with("\u{feff}id,region\n1,서울\n"), "{text}");
    assert_eq!(text.lines().count(), 9);

    let arrow = run(json!({"format": "arrow"}))?;
    let Content::Inline(Bytes(bytes)) = &arrow.files[0].content else {
        return Err(problem("not inline"));
    };
    let again = MemoryHost::for_pack::<Duckdb>()?.file("tables", "r.arrow", ARROW, bytes);
    let request = again.request("tables", json!({}));
    let source = Source::open(&again, &request.blobs[0])?;
    let batches = IpcReader::open(&source)?.collect::<PackResult<Vec<RecordBatch>>>()?;
    assert_eq!(batches.iter().map(RecordBatch::num_rows).sum::<usize>(), 8);
    let output = again
        .run::<Duckdb>("query", json!({"sql": "SELECT max(id) FROM r"}))?
        .output;
    assert_eq!(output["rows"], json!([[8]]));
    Ok(())
}

#[test]
fn shows_plans() -> PackResult<()> {
    let sql = "SELECT region, count(*) FROM sales WHERE id > ? GROUP BY ALL";
    let plan = host()?
        .run::<Duckdb>("explain", json!({"sql": sql, "params": [2]}))?
        .output;
    assert!(plan["plan"].to_string().contains("sales"), "{plan}");
    let measured = host()?
        .run::<Duckdb>(
            "explain",
            json!({"sql": sql, "params": [2], "analyze": true}),
        )?
        .output;
    assert!(
        measured["plan"].to_string().contains("rows_scanned"),
        "{measured}"
    );
    let error = host()?
        .run::<Duckdb>(
            "explain",
            json!({"sql": "DROP TABLE sales", "analyze": true}),
        )
        .err();
    assert_eq!(error.map(|error| error.code), Some(ErrorCode::Denied));
    Ok(())
}

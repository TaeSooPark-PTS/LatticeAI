//! Pivot tables and the rows behind their cells.

use data_duckdb_pack::Duckdb;
use lattice_pack_sdk::{ErrorCode, PackResult};
use serde_json::{json, Value};

use crate::tables::host;

fn pivot(input: Value) -> PackResult<Value> {
    Ok(host()?.run::<Duckdb>("pivot", input)?.output)
}

#[test]
fn groups_both_ways_with_totals() -> PackResult<()> {
    let output = pivot(json!({
        "table": "sales",
        "rows": [{"column": "region"}],
        "columns": [{"column": "day", "period": "year"}],
        "values": [{"function": "sum", "column": "amount"}, {"function": "count"}]
    }))?;
    assert_eq!(output["values"], json!(["sum(amount)", "count"]));
    assert_eq!(
        output["column_keys"],
        json!([["2025-01-01"], ["2026-01-01"]])
    );
    assert_eq!(
        output["rows"],
        json!([
            {"key": ["부산"], "cells": [[80.0, 2], [null, 1]], "total": [80.0, 3]},
            {"key": ["서울"], "cells": [[30.0, 2], [50.0, 2]], "total": [80.0, 4]},
            {"key": [null], "cells": [[null, null], [5.0, 1]], "total": [5.0, 1]}
        ])
    );
    assert_eq!(output["column_totals"], json!([[110.0, 4], [55.0, 4]]));
    assert_eq!(output["grand_total"], json!([165.0, 8]));
    assert_eq!(output["total_rows"], 3);

    let sql = output["sql"].clone();
    let same = host()?
        .run::<Duckdb>("query", json!({"sql": sql, "params": output["params"]}))?
        .output;
    assert_eq!(same["rows"][0], json!(["부산", "2025-01-01", 80.0, 2]));
    assert_eq!(same["total_rows"], 5);
    Ok(())
}

/// The total of an average is the average of the rows, not of the cells.
#[test]
fn totals_come_from_the_rows() -> PackResult<()> {
    let output = pivot(json!({
        "table": "sales",
        "rows": [{"column": "product"}],
        "columns": [{"column": "region"}],
        "values": [
            {"function": "avg", "column": "amount", "label": "평균"},
            {"function": "count_distinct", "column": "region"},
            {"function": "median", "column": "amount"}
        ]
    }))?;
    assert_eq!(output["values"][0], "평균");
    assert_eq!(output["rows"][0]["total"], json!([28.0, 2, 30.0]));
    assert_eq!(output["grand_total"], json!([165.0 / 7.0, 2, 20.0]));
    Ok(())
}

#[test]
fn shows_shares_of_the_totals() -> PackResult<()> {
    let shown = |show: &str| {
        pivot(json!({
            "table": "sales",
            "rows": [{"column": "product"}],
            "columns": [{"column": "day", "period": "year"}],
            "values": [{"function": "count", "show": show}]
        }))
    };
    let row = shown("row_percent")?;
    assert_eq!(row["rows"][0]["cells"], json!([[60.0], [40.0]]));
    assert_eq!(
        (&row["rows"][0]["total"], &row["column_totals"]),
        (&json!([100.0]), &json!([[50.0], [50.0]]))
    );
    let column = shown("column_percent")?;
    assert_eq!(column["rows"][0]["cells"], json!([[75.0], [50.0]]));
    assert_eq!(
        (&column["rows"][0]["total"], &column["column_totals"]),
        (&json!([62.5]), &json!([[100.0], [100.0]]))
    );
    let total = shown("total_percent")?;
    assert_eq!(total["rows"][0]["cells"], json!([[37.5], [25.0]]));
    assert_eq!(total["grand_total"], json!([100.0]));
    Ok(())
}

#[test]
fn sorts_filters_and_pages() -> PackResult<()> {
    let input = |offset: usize| {
        json!({
            "table": "sales",
            "rows": [{"column": "id"}],
            "columns": [{"column": "product"}],
            "values": [{"function": "sum", "column": "amount"}],
            "filters": [
                {"column": "region", "op": "in", "value": ["서울", "부산"]},
                {"column": "amount", "op": "is_not_null"},
                {"column": "day", "op": "lt", "value": "2026-12-01"}
            ],
            "sort": {"value": 0, "descending": true},
            "max_rows": 2,
            "offset": offset
        })
    };
    let first = pivot(input(0))?;
    assert_eq!(
        first["rows"][0],
        json!({"key": [4], "cells": [[50.0], [null]], "total": [50.0]})
    );
    assert_eq!(first["rows"][1]["key"], json!([5]));
    assert_eq!(
        (&first["total_rows"], &first["truncated"]),
        (&json!(5), &json!(true))
    );
    let last = pivot(input(4))?;
    assert_eq!(last["rows"][0]["key"], json!([1]));
    assert_eq!(
        (&last["total_rows"], &last["truncated"]),
        (&json!(5), &json!(false))
    );
    let past = pivot(input(9))?;
    assert_eq!(
        (&past["rows"], &past["total_rows"]),
        (&json!([]), &json!(5))
    );
    Ok(())
}

#[test]
fn filters_treat_missing_values_as_people_do() -> PackResult<()> {
    let count = |filter: Value| -> PackResult<Value> {
        let output = pivot(
            json!({"table": "sales", "values": [{"function": "count"}], "filters": [filter]}),
        )?;
        Ok(output["grand_total"][0].clone())
    };
    for (filter, expected) in [
        (json!({"column": "region", "op": "ne", "value": "서울"}), 4),
        (
            json!({"column": "region", "op": "not_in", "value": ["서울"]}),
            4,
        ),
        (
            json!({"column": "region", "op": "not_in", "value": ["서울", null]}),
            3,
        ),
        (json!({"column": "region", "op": "in", "value": [null]}), 1),
        (json!({"column": "region", "op": "is_null"}), 1),
        (
            json!({"column": "product", "op": "contains", "value": "a"}),
            5,
        ),
        (
            json!({"column": "region", "op": "starts_with", "value": "부"}),
            3,
        ),
        (json!({"column": "amount", "op": "ge", "value": 20}), 4),
    ] {
        assert_eq!(count(filter.clone())?, json!(expected), "{filter}");
    }
    Ok(())
}

#[test]
fn groups_numbers_into_steps_and_times_into_periods() -> PackResult<()> {
    let keys = |axis: Value| -> PackResult<Vec<Value>> {
        let output =
            pivot(json!({"table": "sales", "rows": [axis], "values": [{"function": "count"}]}))?;
        Ok(output["rows"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|row| json!([row["key"][0], row["cells"][0][0]]))
            .collect())
    };
    assert_eq!(
        keys(json!({"column": "amount", "step": 20.0}))?,
        [
            json!([0.0, 3]),
            json!([20.0, 2]),
            json!([40.0, 2]),
            json!([null, 1])
        ]
    );
    assert_eq!(
        keys(json!({"column": "day", "period": "quarter"}))?[0],
        json!(["2025-01-01", 3])
    );
    assert_eq!(
        keys(json!({"column": "day", "period": "week"}))?[0],
        json!(["2025-01-13", 1])
    );
    assert_eq!(
        keys(json!({"column": "day", "period": "weekday"}))?[0],
        json!([2, 1])
    );
    assert_eq!(
        keys(json!({"column": "at", "period": "day"}))?,
        [json!(["2026-01-01", 8])]
    );
    for wrong in [
        json!({"column": "region", "period": "day"}),
        json!({"column": "region", "step": 2}),
        json!({"column": "day", "period": "day", "step": 2}),
        json!({"column": "amount", "step": -1.0}),
    ] {
        assert!(keys(wrong.clone()).is_err(), "{wrong}");
    }
    Ok(())
}

#[test]
fn refuses_what_makes_no_sense() -> PackResult<()> {
    for (input, field) in [
        (
            json!({"table": "sales", "values": [{"function": "sum", "column": "region"}]}),
            "/values/0",
        ),
        (
            json!({"table": "sales", "values": [{"function": "sum"}]}),
            "/values/0",
        ),
        (
            json!({"table": "sales", "values": [{"function": "avg", "column": "amount", "show": "row_percent"}]}),
            "/values/0",
        ),
        (
            json!({"table": "other", "values": [{"function": "count"}]}),
            "/table",
        ),
        (
            json!({"table": "sales", "values": [{"function": "count"}], "sort": {"value": 1}}),
            "/sort/value",
        ),
        (
            json!({"table": "sales", "values": [{"function": "count"}],
                "filters": [{"column": "id", "op": "in", "value": 3}]}),
            "/filters/0/value",
        ),
        (
            json!({"table": "sales", "values": [{"function": "count"}],
                "rows": [{"column": "nothing"}]}),
            "/rows/0",
        ),
    ] {
        let error = pivot(input.clone()).err();
        assert_eq!(
            error
                .as_ref()
                .map(|error| (error.code, error.field.as_deref())),
            Some((ErrorCode::InvalidInput, Some(field))),
            "{input}: {error:?}"
        );
    }
    let many = pivot(json!({"table": "sales", "columns": [{"column": "id"}],
                            "values": [{"function": "count"}], "max_columns": 7}));
    assert_eq!(
        many.err().map(|error| error.code),
        Some(ErrorCode::LimitExceeded)
    );
    Ok(())
}

#[test]
fn every_cell_leads_back_to_its_rows() -> PackResult<()> {
    let fields = json!({
        "table": "sales",
        "rows": [{"column": "region"}, {"column": "amount", "step": 20.0}],
        "columns": [{"column": "day", "period": "month"}, {"column": "at", "period": "hour"}],
        "filters": [{"column": "id", "op": "gt", "value": 1}]
    });
    let with = |more: Value| {
        let mut all = fields.clone();
        if let (Some(all), Value::Object(more)) = (all.as_object_mut(), more) {
            all.extend(more);
        }
        all
    };
    let table = pivot(with(json!({"values": [{"function": "count"}]})))?;
    let mut cells = 0;
    let rows = table["rows"].as_array().cloned().unwrap_or_default();
    let columns = table["column_keys"].as_array().cloned().unwrap_or_default();
    for row in &rows {
        for (column, cell) in columns
            .iter()
            .zip(row["cells"].as_array().into_iter().flatten())
        {
            let found = host()?
                .run::<Duckdb>(
                    "drill",
                    with(json!({"row_key": row["key"], "column_key": column})),
                )?
                .output;
            let expected = cell[0].as_u64().unwrap_or(0);
            assert_eq!(found["total_rows"], json!(expected), "{row} {column}");
            cells += expected;
        }
    }
    assert_eq!(cells, 7);
    let all = host()?
        .run::<Duckdb>("drill", with(json!({"max_rows": 2})))?
        .output;
    assert_eq!(
        (&all["total_rows"], &all["truncated"]),
        (&json!(7), &json!(true))
    );
    let wrong = host()?.run::<Duckdb>("drill", with(json!({"row_key": ["서울"]})));
    assert_eq!(
        wrong.err().and_then(|error| error.field),
        Some("/row_key".into())
    );
    Ok(())
}

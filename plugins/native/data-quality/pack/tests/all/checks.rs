//! Every kind of rule, with rows that break it.

use std::sync::Arc;

use arrow::array::{ArrayRef, Date32Array};
use lattice_pack_sdk::{ErrorCode, PackResult};
use serde_json::{json, Value};

use crate::tables::{arrow_file, host, real, run, text, whole, Chance, Columns, ARROW};

fn orders() -> Columns<'static> {
    let ends: ArrayRef = Arc::new(Date32Array::from(vec![Some(5), Some(9), None, Some(3)]));
    let starts: ArrayRef = Arc::new(Date32Array::from(vec![Some(4), Some(10), Some(1), Some(3)]));
    vec![
        ("id", whole([Some(1), Some(2), Some(2), Some(4)])),
        ("customer", real([Some(1.0), Some(2.0), Some(9.0), None])),
        (
            "amount",
            real([Some(10.0), Some(-5.0), None, Some(f64::NAN)]),
        ),
        (
            "state",
            text([Some("paid"), Some("open"), Some("lost"), None]),
        ),
        (
            "code",
            text([Some("A-001"), Some("A-02"), Some("B-003x"), Some("한글")]),
        ),
        ("start", starts),
        ("end", ends),
    ]
}

fn check(rules: Value) -> PackResult<Value> {
    let customers = vec![("no", whole([Some(1), Some(2), Some(3)]))];
    let host = host()?
        .file("tables", "orders.arrow", ARROW, &arrow_file(orders())?)
        .file("tables", "customers.arrow", ARROW, &arrow_file(customers)?);
    run(&host, "check", Value::from_iter([("rules", rules)]))
}

#[test]
fn every_rule_finds_the_rows_that_break_it() -> PackResult<()> {
    let cases = [
        (json!({"kind": "not_null", "column": "amount"}), 4, vec![3]),
        (
            json!({"kind": "range", "column": "amount", "min": 0}),
            3,
            vec![2, 4],
        ),
        (
            json!({"kind": "range", "column": "end", "max": "1970-01-06"}),
            3,
            vec![2],
        ),
        (
            json!({"kind": "one_of", "column": "state", "values": ["paid", "open"]}),
            3,
            vec![3],
        ),
        (
            json!({"kind": "pattern", "column": "code", "pattern": "[AB]-\\d{3}"}),
            4,
            vec![2, 3, 4],
        ),
        (
            json!({"kind": "length", "column": "code", "min": 3, "max": 5}),
            4,
            vec![3, 4],
        ),
        (
            json!({"kind": "condition", "condition": {"or": [
                {"column": "amount", "op": "gt", "value": 0},
                {"column": "state", "op": "eq", "value": "lost"}
            ]}}),
            4,
            vec![2, 4],
        ),
        (
            json!({"kind": "compare", "left": "start", "op": "le", "right": "end"}),
            3,
            vec![2],
        ),
        (
            json!({"kind": "compare", "left": "id", "op": "eq", "right": "customer"}),
            3,
            vec![3],
        ),
        (json!({"kind": "unique", "columns": ["id"]}), 4, vec![2, 3]),
        (
            json!({"kind": "unique", "columns": ["id", "state"]}),
            4,
            vec![],
        ),
        (
            json!({"kind": "references", "columns": ["customer"], "to_table": "customers",
            "to_columns": ["no"]}),
            4,
            vec![3],
        ),
        (
            json!({"kind": "not_null", "column": "state",
            "where": {"column": "id", "op": "lt", "value": 4}}),
            3,
            vec![],
        ),
    ];
    let rules: Vec<Value> = cases
        .iter()
        .map(|(rule, _, _)| {
            let mut rule = rule.clone();
            rule["table"] = "orders".into();
            rule
        })
        .collect();
    let output = check(json!(rules))?;
    assert_eq!(output["passed"], false);
    for (index, (rule, checked, rows)) in cases.iter().enumerate() {
        let result = &output["results"][index];
        let found: Vec<&Value> = result["examples"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|failure| &failure["row"])
            .collect();
        assert_eq!(
            found,
            rows.iter()
                .map(|row| json!(row))
                .collect::<Vec<_>>()
                .iter()
                .collect::<Vec<_>>(),
            "{rule}: {result}"
        );
        assert_eq!(result["checked"], json!(checked), "{rule}: {result}");
        // WHY: examples of a repeated key show the first row that has it too.
        let first = usize::from(rule["columns"] == json!(["id"]));
        assert_eq!(
            result["failed"],
            json!(rows.len() - first),
            "{rule}: {result}"
        );
        assert_eq!(result["passed"], json!(rows.is_empty()), "{rule}: {result}");
    }
    assert_eq!(
        output["results"][7]["examples"][0]["values"],
        json!({"start": "1970-01-11", "end": "1970-01-10"})
    );
    assert_eq!(
        output["results"][11]["examples"][0]["values"],
        json!({"customer": 9.0})
    );
    Ok(())
}

#[test]
fn whole_tables_have_a_size_and_an_age() -> PackResult<()> {
    let day = 86_400_000;
    let hours = |ago: i64| Some(1_798_761_600_000 - ago * day / 24);
    let table = vec![(
        "when",
        crate::tables::times([hours(30), hours(5), Some(253_402_214_400_000)]),
    )];
    let host = host()?.file("tables", "t.arrow", ARROW, &arrow_file(table)?);
    let output = run(
        &host,
        "check",
        json!({"rules": [
            {"kind": "fresh", "column": "when", "max_age_hours": 6},
            {"kind": "fresh", "column": "when", "max_age_hours": 4, "severity": "warning"},
            {"kind": "row_count", "min": 3, "max": 3},
            {"kind": "row_count", "min": 4, "severity": "warning"},
        ]}),
    )?;
    let passed: Vec<&Value> = output["results"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|result| &result["passed"])
        .collect();
    assert_eq!(
        passed,
        [&json!(true), &json!(false), &json!(true), &json!(false)],
        "{output}"
    );
    assert_eq!(output["passed"], true, "warnings alone do not fail a table");
    Ok(())
}

#[test]
fn a_share_of_the_rows_may_fail() -> PackResult<()> {
    let output = check(json!([
        {"kind": "not_null", "table": "orders", "column": "amount", "max_share": 0.25},
        {"kind": "not_null", "table": "orders", "column": "amount", "max_share": 0.2},
    ]))?;
    assert_eq!(output["results"][0]["passed"], true);
    assert_eq!(output["results"][1]["passed"], false);
    Ok(())
}

#[test]
fn wrong_rules_say_where_they_are_wrong() -> PackResult<()> {
    let cases = [
        (
            json!({"kind": "not_null", "table": "orders", "column": "amout"}),
            "/rules/0/column",
        ),
        (
            json!({"kind": "not_null", "column": "id"}),
            "/rules/0/table",
        ),
        (
            json!({"kind": "range", "table": "orders", "column": "id"}),
            "/rules/0",
        ),
        (
            json!({"kind": "pattern", "table": "orders", "column": "code", "pattern": "("}),
            "/rules/0/pattern",
        ),
        (
            json!({"kind": "pattern", "table": "orders", "column": "id", "pattern": "1"}),
            "/rules/0/column",
        ),
        (
            json!({"kind": "references", "table": "orders", "columns": ["state"], "to_table": "customers",
            "to_columns": ["no"]}),
            "/rules/0/to_columns/0",
        ),
        (
            json!({"kind": "references", "table": "orders", "columns": ["id"], "to_table": "clients",
            "to_columns": ["no"]}),
            "/rules/0/to_table",
        ),
        (
            json!({"kind": "compare", "table": "orders", "left": "id", "op": "lt", "right": "state"}),
            "/rules/0/right",
        ),
    ];
    for (rule, field) in cases {
        let Err(error) = check(json!([rule])) else {
            return Err(crate::tables::problem(format!("{rule} was accepted")));
        };
        assert_eq!(error.code, ErrorCode::InvalidInput, "{rule}: {error:?}");
        assert_eq!(error.field.as_deref(), Some(field), "{rule}: {error:?}");
    }
    Ok(())
}

#[test]
fn keys_match_a_count_by_brute_force() -> PackResult<()> {
    let mut chance = Chance(3);
    for _ in 0..20 {
        let draw = |chance: &mut Chance| -> Vec<Option<i64>> {
            (0..3_000)
                .map(|_| (chance.below(50) > 0).then(|| chance.below(4_000) as i64))
                .collect()
        };
        let (left, right) = (draw(&mut chance), draw(&mut chance));
        let known: std::collections::HashSet<i64> = right.iter().flatten().copied().collect();
        let strays = left
            .iter()
            .flatten()
            .filter(|key| !known.contains(key))
            .count();
        let own: std::collections::HashSet<i64> = left.iter().flatten().copied().collect();
        let again = left.iter().flatten().count() - own.len();
        let host = host()?
            .file(
                "tables",
                "a.arrow",
                ARROW,
                &arrow_file(vec![("k", whole(left))])?,
            )
            .file(
                "tables",
                "b.arrow",
                ARROW,
                &arrow_file(vec![("k", whole(right))])?,
            );
        let output = run(
            &host,
            "check",
            json!({"rules": [
                {"kind": "unique", "table": "a", "columns": ["k"]},
                {"kind": "references", "table": "a", "columns": ["k"], "to_table": "b", "to_columns": ["k"]},
            ]}),
        )?;
        assert_eq!(output["results"][0]["failed"], json!(again));
        assert_eq!(output["results"][1]["failed"], json!(strays));
    }
    Ok(())
}

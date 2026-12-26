//! Mistakes that are planted in tables, and tables without any.

use lattice_pack_sdk::PackResult;
use serde_json::{json, Value};

use crate::tables::{entry, profile, real, text, times, whole, Chance, Columns};

const ROWS: u64 = 1_000;
const NOW: i64 = 1_798_761_600_000;
const DAY: i64 = 86_400_000;

fn found(columns: Columns<'_>) -> PackResult<Value> {
    Ok(profile(columns, json!({}))?["issues"].clone())
}

/// Checks that there is one issue of this kind, with this many rows.
fn holds(issues: &Value, kind: &str, rows: u64) {
    let issue = entry(issues, "kind", kind);
    assert_eq!(issue["rows"], json!(rows), "{kind} in {issues}");
    for language in ["en", "ko"] {
        assert!(issue["message"][language]
            .as_str()
            .is_some_and(|text| text.len() > 10));
    }
}

/// A table as it should be.
fn clean(chance: &mut Chance) -> Columns<'static> {
    let cities = ["서울", "부산", "대구"];
    vec![
        ("id", whole((0..ROWS as i64).map(Some))),
        (
            "city",
            text((0..ROWS).map(|_| Some(cities[chance.below(3) as usize]))),
        ),
        (
            "name",
            text((0..ROWS).map(|row| Some(format!("손님 {row}")))),
        ),
        (
            "amount",
            real((0..ROWS).map(|_| Some((1_000.0 + 50.0 * chance.normal()).round()))),
        ),
        (
            "when",
            times((0..ROWS as i64).map(|row| Some(NOW - DAY * (row % 300) - DAY))),
        ),
    ]
}

#[test]
fn a_clean_table_has_no_issues() -> PackResult<()> {
    for seed in 0..20 {
        let issues = found(clean(&mut Chance(seed)))?;
        assert_eq!(issues, json!([]), "seed {seed}");
    }
    Ok(())
}

#[test]
fn missing_values_in_all_their_disguises() -> PackResult<()> {
    let names = |at: u64, odd: &'static str| {
        text((0..ROWS).map(move |row| {
            Some(if row < at {
                odd.to_string()
            } else {
                format!("n{row}")
            })
        }))
    };
    let nothing: Vec<Option<i64>> = vec![None; ROWS as usize];
    let issues = found(vec![
        ("empty", whole(nothing)),
        (
            "half",
            whole((0..ROWS as i64).map(|row| (row % 2 == 0).then_some(row))),
        ),
    ])?;
    holds(&issues, "empty_column", ROWS);
    holds(&issues, "missing", ROWS / 2);
    assert_eq!(issues[0]["severity"], "high");
    for (odd, kind) in [
        ("", "blank"),
        ("  ", "blank"),
        ("N/A", "placeholder"),
        ("없음", "placeholder"),
    ] {
        holds(&found(vec![("name", names(30, odd))])?, kind, 30);
    }
    Ok(())
}

#[test]
fn texts_that_are_not_what_the_column_is() -> PackResult<()> {
    let numbers = |odd: u64| {
        text((0..ROWS).map(move |row| {
            Some(if row < odd {
                format!("약 {row}개")
            } else {
                format!("{}", row * 7)
            })
        }))
    };
    let issues = found(vec![("n", numbers(0))])?;
    holds(&issues, "stored_as_text", ROWS);
    let issues = found(vec![("n", numbers(12))])?;
    holds(&issues, "mixed_values", 12);
    assert_eq!(
        entry(&issues, "kind", "mixed_values")["examples"][0],
        json!({"row": 1, "value": "약 0개"})
    );

    let dates =
        text((0..ROWS).map(|row| Some(format!("2024-{:02}-{:02}", row % 12 + 1, row % 28 + 1))));
    holds(&found(vec![("d", dates)])?, "stored_as_text", ROWS);
    let broken = text((0..ROWS).map(|row| {
        Some(if row == 7 {
            "서\u{FFFD}울".to_string()
        } else {
            format!("도시 {row}")
        })
    }));
    holds(&found(vec![("b", broken)])?, "broken_characters", 1);
    let padded = text((0..ROWS).map(|row| {
        Some(if row < 5 {
            format!("x{row} ")
        } else {
            format!("x{row}")
        })
    }));
    holds(&found(vec![("p", padded)])?, "outer_spaces", 5);
    let ways = text((0..ROWS).map(|row| {
        Some(match row % 10 {
            0 => "seoul",
            1 => "Seoul ",
            2..=5 => "Seoul",
            _ => "Busan",
        })
    }));
    holds(&found(vec![("w", ways)])?, "spelling_variants", 200);
    Ok(())
}

#[test]
fn numbers_and_dates_far_from_the_others() -> PackResult<()> {
    let mut chance = Chance(5);
    let amounts = real((0..ROWS).map(|row| {
        Some(match row {
            10 => 9_000_000.0,
            20 => -50_000.0,
            30 => f64::NAN,
            _ => 1_000.0 + 50.0 * chance.normal(),
        })
    }));
    let when = times((0..ROWS as i64).map(|row| {
        Some(match row {
            0..=3 => -25_567 * DAY,
            4 => NOW + 400 * DAY,
            _ => NOW - DAY * (row % 300) - DAY,
        })
    }));
    let issues = found(vec![("amount", amounts), ("when", when)])?;
    let far = entry(&issues, "kind", "outliers");
    assert_eq!(far["rows"], 2, "{issues}");
    assert_eq!(far["examples"][0], json!({"row": 11, "value": 9_000_000.0}));
    assert_eq!(far["examples"][1], json!({"row": 21, "value": -50_000.0}));
    holds(&issues, "not_a_number", 1);
    holds(&issues, "placeholder_date", 4);
    assert_eq!(
        entry(&issues, "kind", "future_dates")["column"],
        "when",
        "{issues}"
    );
    Ok(())
}

#[test]
fn keys_and_rows_that_repeat() -> PackResult<()> {
    let ids: Vec<Option<i64>> = (0..ROWS as i64)
        .map(|row| Some(if row == 999 { 3 } else { row }))
        .collect();
    let columns = || vec![("id", whole(ids.clone())), ("copy", whole(ids.clone()))];
    let issues = found(columns())?;
    holds(&issues, "repeated_key", 2);
    assert_eq!(
        entry(&issues, "kind", "repeated_key")["examples"][0]["row"],
        4,
        "{issues}"
    );
    holds(&issues, "repeated_rows", 1);
    holds(&issues, "same_as_column", ROWS);
    let same = found(vec![
        ("x", whole((0..50).map(|_| Some(1)))),
        ("id", whole((0..50).map(Some))),
    ])?;
    holds(&same, "constant", 50);
    Ok(())
}

#[test]
fn suggested_rules_hold_for_the_table_they_come_from() -> PackResult<()> {
    let mut chance = Chance(9);
    let host = crate::tables::host()?;
    let file = crate::tables::arrow_file(clean(&mut chance))?;
    let host = host.file("table", "t.arrow", crate::tables::ARROW, &file);
    let rules = crate::tables::run(&host, "profile", json!({}))?["suggested_rules"].clone();
    assert!(
        rules.as_array().is_some_and(|rules| rules.len() >= 7),
        "{rules}"
    );
    let host = crate::tables::host()?.file("tables", "t.arrow", crate::tables::ARROW, &file);
    let output = crate::tables::run(&host, "check", json!({"rules": rules}))?;
    assert_eq!(output["passed"], true, "{output}");
    Ok(())
}

//! Numbers of a profile against the same ones calculated in the simplest way.

use std::collections::HashMap;
use std::sync::Arc;

use arrow::array::{
    ArrayRef, BooleanArray, Date32Array, Decimal128Array, DictionaryArray, Int64Array, ListArray,
    NullArray, StringViewArray, Time64MicrosecondArray, TimestampNanosecondArray,
};
use arrow::datatypes::{Int32Type, Int64Type};
use lattice_pack_sdk::PackResult;
use serde_json::json;

use crate::tables::{entry, near, profile, real, text, times, whole, Chance};

#[test]
fn numbers_match_a_calculation_by_brute_force() -> PackResult<()> {
    let mut chance = Chance(1);
    for round in 0..12 {
        let rows = [1, 2, 7, 50, 1_000, 30_000][round % 6];
        let values: Vec<Option<f64>> = (0..rows)
            .map(|_| {
                let value = 100.0 + 15.0 * chance.normal();
                (chance.below(10) > 0).then_some((value * 100.0).round() / 100.0)
            })
            .collect();
        let mut present: Vec<f64> = values.iter().flatten().copied().collect();
        present.sort_by(f64::total_cmp);
        let output = profile(vec![("n", real(values.clone()))], json!({"top": 3}))?;
        let column = &output["columns"][0];
        assert_eq!(column["missing"], json!(rows - present.len()));
        let mut different = present.clone();
        different.dedup();
        assert_eq!(column["distinct"], json!(different.len()), "{column}");
        let numbers = &column["numbers"];
        let Some((smallest, largest)) = present.first().zip(present.last()) else {
            assert!(numbers.get("mean").is_none());
            continue;
        };
        assert_eq!(numbers["smallest"], json!(smallest));
        assert_eq!(numbers["largest"], json!(largest));
        let count = present.len() as f64;
        let mean = present.iter().sum::<f64>() / count;
        assert!(near(&numbers["mean"], mean, 1e-8), "{mean} {numbers}");
        if present.len() > 1 {
            let square: f64 = present.iter().map(|value| (value - mean).powi(2)).sum();
            let deviation = (square / (count - 1.0)).sqrt();
            assert!(
                near(&numbers["deviation"], deviation, 1e-8),
                "{deviation} {numbers}"
            );
        }
        for (name, wanted) in [("p05", 0.05), ("p25", 0.25), ("p95", 0.95)] {
            let found = numbers["quantiles"][name].as_f64().unwrap_or(f64::NAN);
            let from = present.partition_point(|value| *value < found) as f64 / count;
            let to = present.partition_point(|value| *value <= found) as f64 / count;
            let slack = 0.01 + 1.0 / count;
            assert!(
                from <= wanted + slack && to >= wanted - slack,
                "{name} {from}..{to}"
            );
        }
        let histogram = &column["histogram"];
        let counts: Vec<u64> = serde_json::from_value(histogram["counts"].clone())?;
        let edges: Vec<f64> = serde_json::from_value(histogram["edges"].clone())?;
        assert_eq!(edges.len(), counts.len() + 1);
        for (bar, held) in counts.iter().enumerate() {
            let last = bar + 1 == counts.len();
            let inside = present.iter().filter(|value| {
                let below = **value < edges[bar + 1] || last && **value == edges[bar + 1];
                **value >= edges[bar] && below
            });
            assert_eq!(inside.count() as u64, *held, "bar {bar} of {histogram}");
        }
    }
    Ok(())
}

#[test]
fn frequent_values_and_shares_are_exact() -> PackResult<()> {
    let mut chance = Chance(2);
    let names = ["서울", "부산", "대구", "인천", "광주"];
    let values: Vec<Option<String>> = (0..40_000)
        .map(|_| {
            // WHY: half of the values are rare, so the frequent ones must be found among them.
            Some(match chance.below(2) {
                0 => names[(chance.share().powi(2) * 5.0) as usize].to_string(),
                _ => format!("동네 {}", chance.below(15_000)),
            })
        })
        .collect();
    let mut counts: HashMap<&str, u64> = HashMap::new();
    for value in values.iter().flatten() {
        *counts.entry(value).or_default() += 1;
    }
    let mut wanted: Vec<(&str, u64)> = counts
        .iter()
        .map(|(value, count)| (*value, *count))
        .collect();
    wanted.sort_by_key(|(_, count)| std::cmp::Reverse(*count));
    let output = profile(vec![("city", text(values.clone()))], json!({"top": 5}))?;
    let column = &output["columns"][0];
    let top: Vec<(String, u64)> = column["top"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|top| {
            let value = top["value"].as_str().unwrap_or_default().to_string();
            (value, top["count"].as_u64().unwrap_or(0))
        })
        .collect();
    let wanted: Vec<(String, u64)> = wanted
        .iter()
        .take(5)
        .map(|(value, count)| (value.to_string(), *count))
        .collect();
    assert_eq!(top, wanted);
    assert_eq!(column["distinct"], json!(counts.len()));
    assert_eq!(column["distinct_exact"], json!(true));
    assert_eq!(column["texts"]["shortest"], json!(2));
    Ok(())
}

#[test]
fn every_type_has_a_profile() -> PackResult<()> {
    let lists = ListArray::from_iter_primitive::<Int64Type, _, _>([
        Some(vec![Some(1)]),
        None,
        Some(vec![]),
    ]);
    let words: DictionaryArray<Int32Type> = [Some("a"), None, Some("a")].into_iter().collect();
    let money = Decimal128Array::from(vec![Some(1_050), Some(-200), None])
        .with_precision_and_scale(10, 2)
        .map_err(crate::tables::problem)?;
    let columns: Vec<(&str, ArrayRef)> = vec![
        ("list", Arc::new(lists)),
        ("word", Arc::new(words)),
        ("money", Arc::new(money)),
        (
            "day",
            Arc::new(Date32Array::from(vec![Some(0), Some(19_000), None])),
        ),
        (
            "clock",
            Arc::new(Time64MicrosecondArray::from(vec![
                Some(1_500_000),
                None,
                None,
            ])),
        ),
        (
            "moment",
            Arc::new(TimestampNanosecondArray::from(vec![
                Some(1_700_000_000_123_456_789),
                None,
                None,
            ])),
        ),
        (
            "flag",
            Arc::new(BooleanArray::from(vec![
                Some(true),
                Some(false),
                Some(true),
            ])),
        ),
        (
            "view",
            Arc::new(StringViewArray::from(vec![Some("x"), Some(""), None])),
        ),
        ("nothing", Arc::new(NullArray::new(3))),
        ("same", Arc::new(Int64Array::from(vec![5, 5, 5]))),
    ];
    let output = profile(columns, json!({}))?;
    let of = |name: &str| entry(&output["columns"], "name", name);
    assert_eq!(of("list")["kind"], "other");
    assert_eq!(of("list")["missing"], 1);
    assert_eq!(of("word")["type"], "string");
    assert_eq!(
        of("word")["top"][0],
        json!({"value": "a", "count": 2, "share": 1.0})
    );
    assert_eq!(of("money")["numbers"]["smallest"], json!(-2.0));
    assert_eq!(of("money")["numbers"]["negatives"], 1);
    assert_eq!(of("day")["numbers"]["smallest"], "1970-01-01");
    assert_eq!(of("clock")["numbers"]["largest"], "00:00:01.500");
    let moment = of("moment")["numbers"]["largest"]
        .as_str()
        .unwrap_or_default();
    assert!(moment.starts_with("2023-11-14T22:13:20.123"), "{moment}");
    assert_eq!(of("flag")["distinct"], 2);
    assert_eq!(of("view")["texts"]["blank"], 1);
    assert_eq!(of("nothing")["missing_share"], json!(1.0));
    assert_eq!(output["repeated_rows"], 0);
    Ok(())
}

#[test]
fn tables_without_rows_are_fine() -> PackResult<()> {
    let output = profile(vec![("n", whole([])), ("t", text::<&str>([]))], json!({}))?;
    assert_eq!(output["rows"], 0);
    assert_eq!(output["issues"], json!([]));
    assert_eq!(output["columns"][0]["missing_share"], json!(0.0));
    Ok(())
}

#[test]
fn times_have_calendar_bars_and_columns_can_be_chosen() -> PackResult<()> {
    let day = 86_400_000;
    let moments = times((0..365).map(|index| Some(1_704_067_200_000 + index * day)));
    let output = profile(
        vec![("when", moments), ("n", whole((0..365).map(Some)))],
        json!({"columns": ["when"], "bars": 12}),
    )?;
    assert_eq!(output["columns"].as_array().map(Vec::len), Some(1));
    let edges = &output["columns"][0]["histogram"]["edges"];
    assert_eq!(edges[0], "2024-01-01T00:00:00", "{edges}");
    assert_eq!(edges[1], "2024-02-01T00:00:00", "{edges}");
    assert_eq!(output["columns"][0]["histogram"]["counts"][1], 29);
    Ok(())
}

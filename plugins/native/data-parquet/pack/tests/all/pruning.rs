//! A condition gives the same rows with and without what the file says about itself, and a
//! selective one reads a small part of the file.

use std::sync::Arc;

use arrow::array::{ArrayRef, Date32Array, Decimal128Array, Float64Array, Int64Array, StringArray};
use data_parquet::testing::{batches_file, problem};
use data_parquet::write::{Format, WriteOptions};
use lattice_pack_sdk::PackResult;
use serde_json::{json, Value};

use crate::{batch, host, parquet, run};

/// A small generator, so that a failure can be repeated.
struct Dice(u64);

impl Dice {
    fn roll(&mut self, sides: u64) -> u64 {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963);
        (self.0 >> 33) % sides
    }
}

const WORDS: [&str; 6] = ["가", "나", "apple", "Apple pie", "50%_x", "z"];

fn columns(rows: i64, dice: &mut Dice) -> PackResult<Vec<(&'static str, ArrayRef)>> {
    let floats = [f64::NAN, 0.0, -1.5, 2.25, f64::INFINITY];
    let whole = |dice: &mut Dice, n: i64| (dice.roll(10) > 0).then(|| n / 7 + dice.roll(5) as i64);
    let sorted: Int64Array = (0..rows).map(|n| whole(dice, n)).collect();
    let real: Float64Array = (0..rows)
        .map(|_| (dice.roll(8) > 0).then(|| floats[dice.roll(5) as usize]))
        .collect();
    let word: StringArray = (0..rows)
        .map(|_| (dice.roll(6) > 0).then(|| WORDS[dice.roll(6) as usize]))
        .collect();
    let day: Date32Array = (0..rows).map(|n| Some(19_000 + (n / 50) as i32)).collect();
    let price: Decimal128Array = (0..rows)
        .map(|n| (n % 97 != 0).then(|| i128::from(dice.roll(500))))
        .collect();
    let price = price.with_precision_and_scale(12, 2).map_err(problem)?;
    let gap: Int64Array = (0..rows).map(|n| (n > rows / 2).then_some(n)).collect();
    Ok(vec![
        ("n", Arc::new(Int64Array::from_iter_values(0..rows))),
        ("sorted", Arc::new(sorted)),
        ("real", Arc::new(real)),
        ("word", Arc::new(word)),
        ("day", Arc::new(day)),
        ("price", Arc::new(price)),
        ("gap", Arc::new(gap)),
    ])
}

fn condition(dice: &mut Dice, depth: u64) -> Value {
    if depth > 0 && dice.roll(3) > 0 {
        let parts: Vec<Value> = (0..1 + dice.roll(3))
            .map(|_| condition(dice, depth - 1))
            .collect();
        return match dice.roll(3) {
            0 => json!({ "and": parts }),
            1 => json!({ "or": parts }),
            _ => json!({ "not": condition(dice, depth - 1) }),
        };
    }
    let compare = ["eq", "ne", "lt", "le", "gt", "ge"][dice.roll(6) as usize];
    let list = ["in", "not_in"][dice.roll(2) as usize];
    let one = |dice: &mut Dice, column: &str| match column {
        "real" => [json!(0), json!(-1.5), json!(3), json!(2.25)][dice.roll(4) as usize].clone(),
        "word" => json!(WORDS[dice.roll(6) as usize]),
        "day" => json!(format!("2022-0{}-15", 1 + dice.roll(9))),
        "price" => {
            [json!(1.25), json!("2.5"), json!(1.005), json!(3)][dice.roll(4) as usize].clone()
        }
        _ => match dice.roll(4) {
            0 => json!(dice.roll(400) as f64 + 0.5),
            _ => json!(dice.roll(3_000)),
        },
    };
    let column = ["n", "sorted", "real", "word", "day", "price", "gap"][dice.roll(7) as usize];
    match dice.roll(8) {
        0 => json!({"column": column, "op": "is_null"}),
        1 => json!({"column": column, "op": "is_not_null"}),
        2 | 3 => {
            let mut values: Vec<Value> = (0..1 + dice.roll(3)).map(|_| one(dice, column)).collect();
            if dice.roll(3) == 0 {
                values.push(Value::Null);
            }
            json!({"column": column, "op": list, "value": values})
        }
        4 if column == "word" => {
            let op = ["contains", "starts_with", "ends_with"][dice.roll(3) as usize];
            let part = ["p", "50%_", "%", "가", "E"][dice.roll(5) as usize];
            json!({"column": column, "op": op, "value": part})
        }
        _ => json!({"column": column, "op": compare, "value": one(dice, column)}),
    }
}

/// What the condition means for one row, written down once more and as plainly as possible.
fn meets(condition: &Value, row: &dyn Fn(&str) -> Value) -> bool {
    if let Some(all) = condition["and"].as_array() {
        return all.iter().all(|one| meets(one, row));
    }
    if let Some(any) = condition["or"].as_array() {
        return any.iter().any(|one| meets(one, row));
    }
    if condition["not"].is_object() {
        return !meets(&condition["not"], row);
    }
    let name = condition["column"].as_str().unwrap_or_default();
    let value = row(name);
    let wanted = &condition["value"];
    let op = condition["op"].as_str().unwrap_or_default();
    let missing = value.is_null();
    let number = |value: &Value| match value {
        Value::String(text) => text.parse::<f64>().unwrap_or(f64::NAN),
        value => value.as_f64().unwrap_or(f64::NAN),
    };
    let order = |wanted: &Value| match name {
        "word" | "day" => value.as_str().partial_cmp(&wanted.as_str()),
        _ => number(&value).partial_cmp(&number(wanted)),
    };
    use std::cmp::Ordering::{Equal, Greater, Less};
    let text = || value.as_str().unwrap_or_default().to_lowercase();
    let part = || wanted.as_str().unwrap_or_default().to_lowercase();
    let among = || {
        let mut list = wanted.as_array().into_iter().flatten();
        list.any(|one| {
            if missing {
                one.is_null()
            } else {
                !one.is_null() && order(one) == Some(Equal)
            }
        })
    };
    match op {
        "is_null" => missing,
        "is_not_null" => !missing,
        "in" => among(),
        "not_in" => !among(),
        "ne" => missing || order(wanted) != Some(Equal),
        _ if missing => false,
        "eq" => order(wanted) == Some(Equal),
        "lt" => order(wanted) == Some(Less),
        "le" => matches!(order(wanted), Some(Less | Equal)),
        "gt" => order(wanted) == Some(Greater),
        "ge" => matches!(order(wanted), Some(Greater | Equal)),
        "contains" => text().contains(&part()),
        "starts_with" => text().starts_with(&part()),
        "ends_with" => text().ends_with(&part()),
        _ => false,
    }
}

#[test]
fn a_thousand_conditions_give_the_right_rows() -> PackResult<()> {
    let mut dice = Dice(7);
    let rows = 3_000;
    let table = batch(columns(rows, &mut dice)?)?;
    let names: Vec<String> = table
        .schema()
        .fields()
        .iter()
        .map(|field| field.name().clone())
        .collect();
    let in_groups = host("a.parquet", &parquet(table.clone(), 256)?)?;
    let plain = host(
        "a.arrow",
        &batches_file(&[table], Format::Arrow, &WriteOptions::default())?,
    )?;
    let every = run(&plain, "query", json!({"max_rows": 10_000}))?;
    let every = every["rows"].as_array().cloned().unwrap_or_default();
    assert_eq!(every.len() as i64, rows);
    let mut pruned = 0;
    for _ in 0..1_000 {
        let filter = condition(&mut dice, 3);
        let expected: Vec<&Value> = every
            .iter()
            .filter(|row| {
                let cell = |name: &str| {
                    let place = names
                        .iter()
                        .position(|known| known == name)
                        .unwrap_or_default();
                    row[place].clone()
                };
                meets(&filter, &cell)
            })
            .map(|row| &row[0])
            .collect();
        for host in [&in_groups, &plain] {
            let input = json!({"columns": ["n"], "filter": filter, "max_rows": 10_000});
            let output = run(host, "query", input)?;
            let got: Vec<&Value> = output["rows"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|row| &row[0])
                .collect();
            let scan = &output["scan"];
            assert!(
                got == expected,
                "{filter}: {:?} is wrong, {scan}",
                every
                    .iter()
                    .find(|row| got.contains(&&row[0]) != expected.contains(&&row[0]))
            );
            if scan["row_groups_read"].as_u64() < scan["row_groups"].as_u64() {
                pruned += 1;
            }
        }
    }
    assert!(pruned > 200, "only {pruned} conditions left out row groups");
    Ok(())
}

#[test]
fn a_selective_question_reads_a_small_part() -> PackResult<()> {
    let rows = 400_000_i64;
    let mut dice = Dice(1);
    let noise = |dice: &mut Dice| -> ArrayRef {
        Arc::new(Int64Array::from_iter_values(
            (0..rows).map(|_| dice.roll(1 << 40) as i64),
        ))
    };
    let table = batch(vec![
        ("id", Arc::new(Int64Array::from_iter_values(0..rows))),
        ("a", noise(&mut dice)),
        ("b", noise(&mut dice)),
        ("c", noise(&mut dice)),
        ("d", noise(&mut dice)),
    ])?;
    let bytes = parquet(table, 50_000)?;
    let host = host("a.parquet", &bytes)?;
    let share = |input: Value| -> PackResult<(Value, f64)> {
        let output = run(&host, "query", input)?;
        let read = output["scan"]["bytes_read"].as_u64().unwrap_or(u64::MAX);
        Ok((output, read as f64 / bytes.len() as f64))
    };
    let (_, all) = share(json!({"count_rows": true, "max_rows": 0}))?;
    let (_, one) = share(json!({"columns": ["a"], "count_rows": true, "max_rows": 0}))?;
    let filter = json!({"column": "id", "op": "eq", "value": 123_456});
    let (found, point) = share(json!({"filter": filter}))?;
    eprintln!(
        "read of {} bytes: all {all:.3}, one column {one:.3}, one row {point:.3}",
        bytes.len()
    );
    eprintln!("{}", found["scan"]);
    assert_eq!(found["rows"][0][0], json!(123_456));
    assert_eq!(found["scan"]["row_groups_read"], json!(1));
    assert!(found["scan"]["pages_read"].as_u64() < found["scan"]["pages"].as_u64());
    assert!(all > 0.99);
    assert!(one < 0.3);
    assert!(point < 0.12);
    let (none, nothing) = share(json!({"filter": {"column": "id", "op": "lt", "value": 0}}))?;
    assert_eq!(none["scan"]["row_groups_read"], json!(0));
    assert_eq!(none["total_rows"], json!(0));
    assert!(nothing < 0.05);
    Ok(())
}

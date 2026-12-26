//! Changes between two tables, planted and by chance.

use lattice_pack_sdk::testing::MemoryHost;
use lattice_pack_sdk::{ErrorCode, Host, PackResult};
use serde_json::{json, Value};

use crate::tables::{
    arrow_file, entry, host, near, real, run, text, whole, Chance, Columns, ARROW,
};

fn compare(before: Columns<'_>, after: Columns<'_>) -> PackResult<Value> {
    let host = host()?
        .file("table", "new.arrow", ARROW, &arrow_file(after)?)
        .file("baseline", "old.arrow", ARROW, &arrow_file(before)?);
    run(&host, "compare", json!({}))
}

/// A new host with the records of another.
fn stored(other: &MemoryHost) -> PackResult<MemoryHost> {
    let mut new = host()?;
    for entry in other.store_scan("", None, 10)? {
        new = new.record(&entry.key, &entry.value.0);
    }
    Ok(new)
}

/// Orders of a shop, with a different draw for every seed.
fn orders(seed: u64, rows: u64) -> Columns<'static> {
    let mut chance = Chance(seed);
    let cities = ["서울", "부산", "대구", "인천"];
    vec![
        (
            "order_id",
            whole((0..rows as i64).map(|row| Some(row + seed as i64 * 1_000_000))),
        ),
        (
            "city",
            text((0..rows).map(|_| Some(cities[(chance.share().powi(2) * 4.0) as usize]))),
        ),
        (
            "amount",
            real((0..rows).map(|_| Some((10_000.0 + 2_000.0 * chance.normal()).round()))),
        ),
        (
            "count",
            whole((0..rows).map(|_| Some(chance.below(6) as i64))),
        ),
        (
            "note",
            text((0..rows).map(|row| (chance.below(3) > 0).then(|| format!("메모 {row}")))),
        ),
    ]
}

#[test]
fn chance_alone_is_no_change() -> PackResult<()> {
    for seed in 0..60 {
        let rows = [80, 300, 2_000][seed as usize % 3];
        let output = compare(orders(2 * seed, rows), orders(2 * seed + 1, rows + 17))?;
        let real = output["findings"]
            .as_array()
            .into_iter()
            .flatten()
            // WHY: the share of notes in 80 rows does vary by 5 points.
            .filter(|finding| finding["kind"] != "missing");
        assert_eq!(real.count(), 0, "seed {seed}: {}", output["findings"]);
    }
    Ok(())
}

#[test]
fn a_file_equals_itself() -> PackResult<()> {
    let output = compare(orders(1, 500), orders(1, 500))?;
    assert_eq!(output["verdict"], "same");
    assert_eq!(output["findings"], json!([]));
    assert!(near(
        &entry(&output["columns"], "name", "amount")["psi"],
        0.0,
        1e-9
    ));
    Ok(())
}

#[test]
fn changes_of_the_columns() -> PackResult<()> {
    let mut after = orders(4, 2_000);
    after[0].0 = "orderNo";
    after[2].0 = "total";
    after.swap(0, 1);
    let note = after.pop();
    assert!(note.is_some());
    after.push(("coupon", text((0..2_000).map(|_| None::<&str>))));
    let output = compare(orders(3, 2_000), after)?;
    let findings = &output["findings"];
    assert_eq!(output["verdict"], "breaking");
    let names: Vec<(&Value, &Value)> = findings
        .as_array()
        .into_iter()
        .flatten()
        .filter(|finding| finding["kind"] == "renamed")
        .map(|finding| (&finding["before"], &finding["after"]))
        .collect();
    assert_eq!(
        names,
        [
            (&json!("order_id"), &json!("orderNo")),
            (&json!("amount"), &json!("total"))
        ]
    );
    assert_eq!(entry(findings, "kind", "removed")["column"], "note");
    assert_eq!(entry(findings, "kind", "added")["column"], "coupon");
    assert_eq!(entry(findings, "kind", "order")["severity"], "info");
    Ok(())
}

#[test]
fn types_missing_values_and_keys() -> PackResult<()> {
    let rows = 1_000;
    let mut after = orders(6, rows);
    after[0].1 = whole((0..rows as i64).map(|row| Some(row / 2)));
    after[1].1 = text((0..rows).map(|row| (row % 4 > 0).then_some("서울")));
    after[2].1 = text((0..rows).map(|row| Some(format!("{row}원"))));
    after[3].1 = real((0..rows).map(|row| (row != 3).then_some((row % 6) as f64)));
    let findings = compare(orders(5, rows), after)?["findings"].clone();
    assert_eq!(
        entry(&findings, "kind", "no_longer_unique")["column"],
        "order_id"
    );
    let types = entry(&findings, "kind", "type_changed");
    assert_eq!(
        (&types["before"], &types["after"]),
        (&json!("float64"), &json!("string"))
    );
    assert_eq!(types["severity"], "breaking");
    let missing = entry(&findings, "kind", "missing");
    assert_eq!(
        (&missing["column"], &missing["after"]),
        (&json!("city"), &json!(0.25))
    );
    assert_eq!(entry(&findings, "kind", "first_missing")["column"], "count");
    let lost = entry(&findings, "kind", "lost_values");
    assert_eq!(lost["column"], "city");
    assert_eq!(lost["before"].as_array().map(Vec::len), Some(3), "{lost}");
    Ok(())
}

#[test]
fn values_that_moved() -> PackResult<()> {
    let rows = 3_000;
    let mut chance = Chance(70);
    let mut after = orders(8, rows);
    after[1].1 = text((0..rows).map(|row| Some(if row % 5 == 0 { "제주" } else { "서울" })));
    after[2].1 = real((0..rows).map(|_| Some(13_000.0 + 2_000.0 * chance.normal())));
    after[3].1 = whole((0..rows).map(|row| Some((row % 6) as i64 - 1)));
    let output = compare(orders(7, rows), after)?;
    let findings = &output["findings"];
    let new = entry(findings, "kind", "new_values");
    assert_eq!(new["after"], json!(["제주"]));
    let moved: Vec<&Value> = findings
        .as_array()
        .into_iter()
        .flatten()
        .filter(|finding| finding["kind"] == "distribution")
        .map(|finding| &finding["column"])
        .collect();
    assert!(
        moved.contains(&&json!("amount")) && moved.contains(&&json!("city")),
        "{findings}"
    );
    assert_eq!(entry(findings, "kind", "first_negative")["column"], "count");
    // WHY: moving by 1.5 deviations puts 2·Φ(0.75) − 1 = 0.547 between the two curves.
    let amount = entry(&output["columns"], "name", "amount");
    assert!(near(&amount["ks"], 0.547, 0.03), "{amount}");

    let mut smaller = orders(9, rows);
    smaller[2].1 = real((0..rows).map(|_| Some(10.0 + 2.0 * chance.normal())));
    let findings = compare(orders(7, rows), smaller)?["findings"].clone();
    let unit = entry(&findings, "kind", "unit_changed");
    assert_eq!(unit["severity"], "breaking", "{findings}");
    assert!(
        unit["message"]["en"]
            .as_str()
            .is_some_and(|text| text.contains("1/1000")),
        "{unit}"
    );
    Ok(())
}

#[test]
fn profiles_are_kept_and_compared_and_forgotten() -> PackResult<()> {
    let first = host()?.file("table", "jan.arrow", ARROW, &arrow_file(orders(1, 400))?);
    let saved = run(&first, "profile", json!({"save_as": "월별 주문"}))?;
    assert_eq!(saved["saved"]["name"], "월별 주문");
    let kept = run(&stored(&first)?, "snapshots", json!({}))?;
    assert_eq!(kept["snapshots"][0]["file"], "jan.arrow");
    assert_eq!(kept["snapshots"][0]["rows"], 400);

    let mut later = orders(2, 420);
    later.remove(4);
    let second = stored(&first)?.file("table", "feb.arrow", ARROW, &arrow_file(later)?);
    let output = run(
        &second,
        "compare",
        json!({"baseline": {"name": "월별 주문"}, "save_as": "월별 주문"}),
    )?;
    assert_eq!(output["before"]["file"], "jan.arrow");
    assert_eq!(output["findings"][0]["kind"], "removed", "{output}");
    assert_eq!(
        output["findings"].as_array().map(Vec::len),
        Some(1),
        "{output}"
    );

    let none = run(
        &second,
        "compare",
        json!({"baseline": {"name": "주별 주문"}}),
    );
    assert!(none.is_err_and(|error| error.code == ErrorCode::NotFound));
    let store = stored(&second)?;
    let gone = run(&store, "forget", json!({"name": "월별 주문"}))?;
    assert_eq!(gone["deleted"], 1);
    let left = run(&store, "snapshots", json!({}))?;
    assert_eq!(left["snapshots"], json!([]));
    Ok(())
}

#[test]
fn kept_profiles_hold_no_personal_values() -> PackResult<()> {
    let table = vec![
        (
            "email",
            text((0..300).map(|row| Some(format!("person{row}@example.com")))),
        ),
        (
            "city",
            text((0..300).map(|row| Some(["서울", "부산"][row % 2]))),
        ),
    ];
    let host = host()?.file("table", "p.arrow", ARROW, &arrow_file(table)?);
    run(&host, "profile", json!({"save_as": "people"}))?;
    let kept: Vec<String> = host
        .store_scan("", None, 10)?
        .iter()
        .map(|entry| String::from_utf8_lossy(&entry.value.0).into_owned())
        .collect();
    assert!(kept.len() == 1 && kept[0].contains("서울"));
    let json = run(&stored(&host)?, "snapshots", json!({}))?;
    assert_eq!(json["snapshots"][0]["columns"], 2);
    assert!(!kept[0].contains("example.com"));
    Ok(())
}

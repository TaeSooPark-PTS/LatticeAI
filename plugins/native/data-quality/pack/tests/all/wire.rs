//! The pack as its own process: how much memory and time a large table takes.

use arrow::array::{ArrayRef, RecordBatch};
use data_parquet::testing::{batches_file, Folder, Process};
use data_parquet::write::{Format, WriteOptions};
use lattice_pack_sdk::PackResult;
use serde_json::json;

use crate::tables::{entry, host, problem, real, text, times, whole, Chance, ARROW};

const PROGRAM: &str = env!("CARGO_BIN_EXE_data-quality-pack");
const ROWS: u64 = 1_000_000;
const BATCH: u64 = 50_000;

fn large(seed: u64) -> PackResult<Vec<u8>> {
    let mut chance = Chance(seed);
    let mut batches = Vec::new();
    for start in (0..ROWS).step_by(BATCH as usize) {
        let rows = || start..start + BATCH;
        let mut columns: Vec<(String, ArrayRef, bool)> = vec![
            ("id".into(), whole(rows().map(|row| Some(row as i64))), true),
            (
                "uuid".into(),
                text(rows().map(|_| Some(format!("{:032x}", u128::from(chance.next()))))),
                true,
            ),
            (
                "when".into(),
                times(rows().map(|row| Some(1_700_000_000_000 + row as i64 * 1_000))),
                true,
            ),
        ];
        for index in 0..5 {
            let name = format!("text{index}");
            let most = 10_u64.pow(index + 1);
            columns.push((
                name,
                text(rows().map(|_| Some(format!("값 {}", chance.below(most))))),
                true,
            ));
        }
        for index in 0..12 {
            let name = format!("n{index}");
            let values = rows().map(|_| (chance.below(20) > 0).then(|| chance.normal() * 100.0));
            columns.push((name, real(values), true));
        }
        batches.push(RecordBatch::try_from_iter_with_nullable(columns).map_err(problem)?);
    }
    batches_file(&batches, Format::Arrow, &WriteOptions::default())
}

#[test]
fn a_million_rows_fit_into_the_memory_of_the_pack() -> PackResult<()> {
    let bytes = large(1)?;
    let host = host()?
        .file("table", "large.arrow", ARROW, b"")
        .file("baseline", "large.arrow", ARROW, b"")
        .file("tables", "large.arrow", ARROW, b"");
    let folder = Folder::new()?;
    let mut request = host.request("profile", json!({}));
    let all = request.blobs.clone();
    let most = u64::from(host.manifest().limits.memory_mib);
    let mut process = Process::start(PROGRAM)?;

    request.blobs = all
        .iter()
        .filter(|blob| blob.slot == "table")
        .cloned()
        .collect();
    folder.place(&mut request, "table", &bytes)?;
    let (outcome, took) = process.invoke(&host, &request)?;
    let peak = process.peak_memory()? / (1024 * 1024);
    let megabytes = bytes.len() / (1024 * 1024);
    eprintln!(
        "profile: {ROWS} rows, 20 columns, {megabytes} MiB of Arrow, {took:?}, peak {peak} MiB"
    );
    assert!(peak <= most, "the process held {peak} of {most} MiB");
    let columns = &outcome.output["columns"];
    assert_eq!(outcome.output["rows"], ROWS);
    assert_eq!(entry(columns, "name", "uuid")["unique"], true);
    let distinct = entry(columns, "name", "text4")["distinct"]
        .as_f64()
        .unwrap_or(0.0);
    let wanted = 100_000.0 * (1.0 - (-10.0_f64).exp());
    assert!((distinct / wanted - 1.0).abs() < 0.03, "{distinct}");

    request.action = "compare".to_string();
    request.blobs = all
        .iter()
        .filter(|blob| blob.slot != "tables")
        .cloned()
        .collect();
    folder.place(&mut request, "table", &bytes)?;
    folder.place(&mut request, "baseline", &bytes)?;
    let (outcome, took) = process.invoke(&host, &request)?;
    let peak = process.peak_memory()? / (1024 * 1024);
    eprintln!("compare: twice {ROWS} rows, {took:?}, peak {peak} MiB");
    assert_eq!(
        outcome.output["verdict"], "same",
        "{}",
        outcome.output["findings"]
    );
    assert!(peak <= most, "the process held {peak} of {most} MiB");

    request.action = "check".to_string();
    request.input = json!({"rules": [
        {"kind": "unique", "columns": ["uuid"]},
        {"kind": "unique", "columns": ["id", "text0"]},
        {"kind": "references", "columns": ["id"], "to_table": "large", "to_columns": ["id"]},
        {"kind": "pattern", "column": "text4", "pattern": "값 \\d+"},
    ]});
    request.blobs = all
        .iter()
        .filter(|blob| blob.slot == "tables")
        .cloned()
        .collect();
    folder.place(&mut request, "tables", &bytes)?;
    let (outcome, took) = process.invoke(&host, &request)?;
    let peak = process.peak_memory()? / (1024 * 1024);
    eprintln!("check: 4 rules, {took:?}, peak {peak} MiB");
    assert_eq!(outcome.output["passed"], true, "{}", outcome.output);
    assert!(peak <= most, "the process held {peak} of {most} MiB");
    Ok(())
}

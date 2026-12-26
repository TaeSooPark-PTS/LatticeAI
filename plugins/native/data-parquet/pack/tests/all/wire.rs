//! The pack as its own process, on a file larger than what it may hold.

use std::sync::Arc;

use arrow::array::{ArrayRef, Int64Array, StringArray};
use data_parquet::testing::{batches_file, problem, Folder, Process};
use data_parquet::write::{Format, WriteOptions};
use data_parquet_pack::DataParquet;
use lattice_pack_sdk::testing::MemoryHost;
use lattice_pack_sdk::PackResult;
use serde_json::{json, Value};

use crate::batch;

const PROGRAM: &str = env!("CARGO_BIN_EXE_data-parquet-pack");
const ROWS: i64 = 6_000_000;

fn large(format: Format) -> PackResult<Vec<u8>> {
    let step = 100_000_i64;
    let batches = (0..ROWS / step)
        .map(|part| {
            let range = part * step..(part + 1) * step;
            let mixed = range
                .clone()
                .map(|n| n.wrapping_mul(0x9E37_79B9_7F4A_7C15_u64 as i64));
            let names = range
                .clone()
                .map(|n| format!("customer {:>12}", n * 7_919 % 1_000_003));
            batch(vec![
                (
                    "id",
                    Arc::new(Int64Array::from_iter_values(range)) as ArrayRef,
                ),
                ("mixed", Arc::new(Int64Array::from_iter_values(mixed))),
                ("name", Arc::new(StringArray::from_iter_values(names))),
            ])
        })
        .collect::<PackResult<Vec<_>>>()?;
    batches_file(&batches, format, &WriteOptions::default())
}

/// Answers and the most memory in MiB that the process held.
fn ask(bytes: &[u8], name: &str, questions: &[(&str, Value)]) -> PackResult<(Vec<Value>, u64)> {
    let host =
        MemoryHost::for_pack::<DataParquet>()?.file("files", name, "application/octet-stream", b"");
    let inputs = Folder::new()?;
    let mut process = Process::start(PROGRAM)?;
    let mut answers = Vec::new();
    for (action, input) in questions {
        let mut request = host.request(action, input.clone());
        inputs.place(&mut request, "files", bytes)?;
        let (outcome, took) = process.invoke(&host, &request)?;
        eprintln!("{name} {action} {took:?} {}", outcome.output["scan"]);
        answers.push(outcome.output);
    }
    Ok((answers, process.peak_memory()? / (1024 * 1024)))
}

#[test]
fn a_file_larger_than_the_memory_is_read_in_parts() -> PackResult<()> {
    let one =
        json!({"filter": {"column": "id", "op": "eq", "value": 4_321_987}, "columns": ["name"]});
    let all = json!({"aggregates": [
        {"function": "sum", "column": "id"}, {"function": "max", "column": "name"}, {"function": "count"},
    ]});
    let name = format!("customer {:>12}", 4_321_987_i64 * 7_919 % 1_000_003);
    let total = ROWS * (ROWS - 1) / 2;
    for (format, file, most) in [
        (Format::Parquet, "large.parquet", 512),
        (Format::Arrow, "large.arrow", 1_024),
    ] {
        let bytes = large(format)?;
        let questions = [
            ("query", one.clone()),
            ("query", all.clone()),
            ("convert", json!({"format": "parquet"})),
        ];
        let (answers, peak) = ask(&bytes, file, &questions)?;
        eprintln!(
            "{file}: {} MiB, peak {peak} MiB",
            bytes.len() / (1024 * 1024)
        );
        assert_eq!(answers[0]["rows"], json!([[name]]));
        assert_eq!(
            answers[1]["rows"],
            json!([[total, "customer      1000002", ROWS]])
        );
        assert_eq!(answers[2]["rows"], json!(ROWS));
        assert!(peak < most, "{file}: the process held {peak} MiB");
    }
    Ok(())
}

#[test]
fn text_is_turned_into_columns_in_parts() -> PackResult<()> {
    let mut text = String::from("id,day,amount,memo\n");
    for n in 0..2_000_000_u32 {
        use std::fmt::Write;
        writeln!(
            text,
            "{n},2024-{:02}-{:02},{}.{:02},메모 {}",
            n % 12 + 1,
            n % 28 + 1,
            n % 9_000,
            n % 100,
            n % 77
        )
        .map_err(problem)?;
    }
    let (answers, peak) = ask(
        text.as_bytes(),
        "large.csv",
        &[("convert", json!({"format": "arrow"}))],
    )?;
    eprintln!(
        "large.csv: {} MiB, peak {peak} MiB",
        text.len() / (1024 * 1024)
    );
    assert_eq!(answers[0]["rows"], json!(2_000_000));
    assert_eq!(answers[0]["columns"][1]["type"], json!("date"));
    assert!(peak < 512, "the process held {peak} MiB");
    Ok(())
}

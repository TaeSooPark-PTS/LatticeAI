//! The pack as its own process: how long the first query and the following ones take.

use std::time::Duration;

use data_parquet::testing::{Folder, Process};
use lattice_pack_sdk::testing::MemoryHost;
use lattice_pack_sdk::PackResult;
use serde_json::json;

use data_duckdb_pack::Duckdb;

use crate::tables::{count_to, problem, ARROW};

const PROGRAM: &str = env!("CARGO_BIN_EXE_data-duckdb-pack");

/// Time that a query on loaded tables may add, from the request to the answer.
const WARM: Duration = Duration::from_millis(8);
/// Time from the start of the process to the first answer.
const FIRST: Duration = Duration::from_millis(250);

#[test]
fn a_warm_query_adds_little() -> PackResult<()> {
    let bytes = count_to(100_000)?;
    let host = MemoryHost::for_pack::<Duckdb>()?.file("tables", "t.arrow", ARROW, b"");
    let inputs = Folder::new()?;
    let mut request = host.request("query", json!({"sql": "SELECT count(*) FROM t"}));
    inputs.place(&mut request, "tables", &bytes)?;

    let started = std::time::Instant::now();
    let mut process = Process::start(PROGRAM)?;
    let (outcome, _) = process.invoke(&host, &request)?;
    let first = started.elapsed();
    assert_eq!(outcome.output["rows"], json!([[100_000]]));

    request.input = json!({"sql": "SELECT ? + 1", "params": [41]});
    let mut times = (0..200)
        .map(|_| process.invoke(&host, &request).map(|(_, took)| took))
        .collect::<PackResult<Vec<Duration>>>()?;
    times.sort();
    let (middle, late) = (times[100], times[189]);
    request.input = json!({
        "sql": "SELECT \"group\", sum(value) FROM t GROUP BY ALL ORDER BY 2 DESC LIMIT 10"
    });
    let (_, grouped) = process.invoke(&host, &request)?;
    eprintln!(
        "first {first:?}, warm p50 {middle:?}, p95 {late:?}, grouping 100000 rows {grouped:?}"
    );
    // WHY: only the optimized build is what people run; the other one is several times slower.
    let slack = if cfg!(debug_assertions) { 8 } else { 1 };
    assert!(late <= WARM * slack, "a warm query took {late:?}");
    assert!(first <= FIRST * slack, "the first query took {first:?}");
    Ok(())
}

#[test]
fn the_process_stays_within_its_memory() -> PackResult<()> {
    let bytes = count_to(4_000_000)?;
    let host = MemoryHost::for_pack::<Duckdb>()?.file("tables", "t.arrow", ARROW, b"");
    let inputs = Folder::new()?;
    let mut request = host.request(
        "query",
        json!({"sql": "SELECT \"group\", median(value), count(DISTINCT n) FROM t GROUP BY ALL", "max_rows": 1}),
    );
    inputs.place(&mut request, "tables", &bytes)?;
    let mut process = Process::start(PROGRAM)?;
    let answer = process.invoke(&host, &request);
    let peak = process.peak_memory()? / (1024 * 1024);
    eprintln!(
        "4000000 rows, {} MiB of Arrow, peak {peak} MiB",
        bytes.len() / (1024 * 1024)
    );
    let most = host.manifest().limits.memory_mib;
    assert!(peak < most.into(), "the process held {peak} of {most} MiB");
    match answer {
        Ok(_) => Ok(()),
        Err(error) if error.code == lattice_pack_sdk::ErrorCode::LimitExceeded => Ok(()),
        Err(error) => Err(problem(error)),
    }
}

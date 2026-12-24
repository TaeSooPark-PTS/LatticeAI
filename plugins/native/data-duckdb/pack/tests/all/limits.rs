//! Memory, stopping, and tables that stay loaded.

use std::time::{Duration, Instant};

use data_duckdb_pack::Duckdb;
use lattice_pack_sdk::testing::MemoryHost;
use lattice_pack_sdk::{ErrorCode, Pack, PackResult};
use serde_json::json;

use crate::tables::{count_to, host, problem, ARROW};

#[test]
fn a_query_that_needs_too_much_memory_ends() -> PackResult<()> {
    let mut pack = Duckdb::default();
    let host = host()?;
    let hungry = host.request(
        "query",
        json!({"sql": "SELECT max(len(l)) FROM (SELECT list(a.range || 'some text that takes room' || b.range) \
                       FROM range(20000) a, range(20000) b) AS t(l)"}),
    );
    let error = pack.invoke(&host, &hungry).err();
    assert_eq!(
        error.as_ref().map(|error| error.code),
        Some(ErrorCode::LimitExceeded),
        "{error:?}"
    );
    let small = host.request("query", json!({"sql": "SELECT count(*) FROM sales"}));
    assert_eq!(pack.invoke(&host, &small)?.output["rows"], json!([[8]]));
    Ok(())
}

#[test]
fn a_long_query_stops_when_asked() -> PackResult<()> {
    let host = host()?;
    let request = host.request(
        "query",
        json!({"sql": "SELECT sum(sin(a.range * b.range)) FROM range(100000000) a, range(1000) b"}),
    );
    let mut pack = Duckdb::default();
    let started = Instant::now();
    let error = std::thread::scope(|scope| {
        let running = scope.spawn(|| pack.invoke(&host, &request).err());
        std::thread::sleep(Duration::from_millis(300));
        host.cancel();
        running.join().map_err(|_| problem("the query broke"))
    })?;
    assert_eq!(error.map(|error| error.code), Some(ErrorCode::Cancelled));
    assert!(
        started.elapsed() < Duration::from_secs(5),
        "{:?}",
        started.elapsed()
    );
    Ok(())
}

#[test]
fn an_endless_answer_is_cut() -> PackResult<()> {
    let started = Instant::now();
    let output = host()?
        .run::<Duckdb>(
            "query",
            json!({"sql": "SELECT repeat('가', 1000) FROM range(100000000000)", "max_rows": 10000}),
        )?
        .output;
    assert_eq!(output["truncated"], true);
    assert!(output.to_string().len() < 5 * 1024 * 1024);
    assert!(
        started.elapsed() < Duration::from_secs(10),
        "{:?}",
        started.elapsed()
    );
    Ok(())
}

#[test]
fn tables_stay_loaded_until_they_change() -> PackResult<()> {
    let first =
        MemoryHost::for_pack::<Duckdb>()?.file("tables", "t.arrow", ARROW, &count_to(200_000)?);
    let second = MemoryHost::for_pack::<Duckdb>()?.file("tables", "t.arrow", ARROW, &count_to(10)?);
    let sql = json!({"sql": "SELECT count(*) FROM t"});
    let mut pack = Duckdb::default();
    let mut ask = |host: &MemoryHost| -> PackResult<(serde_json::Value, usize)> {
        let before = host.reported_progress().len();
        let outcome = pack.invoke(host, &host.request("query", sql.clone()))?;
        Ok((
            outcome.output["rows"][0][0].clone(),
            host.reported_progress().len() - before,
        ))
    };
    let (rows, steps) = ask(&first)?;
    assert_eq!(rows, 200_000);
    assert!(steps > 0);
    assert_eq!(ask(&first)?, (json!(200_000), 0));
    assert_eq!(ask(&second)?.0, 10);
    assert_eq!(ask(&first)?.0, 200_000);
    Ok(())
}

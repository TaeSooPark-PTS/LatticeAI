//! The pack as its own process: how much memory and time large files take, and who can reach it.

use std::fmt::Write as _;
use std::io::Write;
use std::net::{SocketAddr, TcpStream, UdpSocket};
use std::thread;
use std::time::{Duration, Instant};

use data_parquet::testing::{content, Folder, Process};
use lattice_pack_sdk::testing::MemoryHost;
use lattice_pack_sdk::{Outcome, PackResult};
use otel_explorer_pack::OtelExplorer;
use serde_json::{json, Value};

use crate::collect::{answer, connect, free_port, post};
use crate::support::{problem, span, spans, START, TRACES};

const PROGRAM: &str = env!("CARGO_BIN_EXE_otel-explorer-pack");
/// The unoptimized build gets a smaller file, so that the tests do not take minutes.
const RECORDS: u64 = if cfg!(debug_assertions) {
    100_000
} else {
    1_000_000
};

fn log() -> PackResult<String> {
    let mut file = String::new();
    for n in 0..RECORDS {
        let level = ["INFO ", "INFO ", "INFO ", "WARN ", "ERROR"][(n % 5) as usize];
        let (hours, minutes, seconds) = (n / 100 / 3_600, n / 100 / 60 % 60, n / 100 % 60);
        writeln!(
            file,
            "2027-01-01T{hours:02}:{minutes:02}:{seconds:02}.{:02}0Z {level} [shop.web] request {n} for user {} token=s3cr3t{n} took {} ms",
            n % 100, n % 7_919, n % 503
        )
        .map_err(problem)?;
    }
    Ok(file)
}

fn trace_file() -> String {
    let mut file = String::new();
    for batch in 0..RECORDS / 500 {
        let all: Vec<Value> = (0..500_u64)
            .map(|n| {
                let (trace, id) = (batch * 50 + n / 10 + 1, batch * 500 + n + 1);
                let parent = if n % 10 == 0 { 0 } else { id - n % 10 };
                let at = trace * 20 + n % 10;
                let more = json!({
                    "attributes": [{"key": "http.route", "value": {"stringValue": format!("/items/{}", id % 97)}}],
                    "status": {"code": if id % 1_000 == 0 { 2 } else { 0 }},
                });
                span(trace, id, parent, &format!("step {}", n % 10), (at, at + 1 + id % 40), more)
            })
            .collect();
        file.push_str(&spans(&format!("service-{}", batch % 9), &all));
    }
    file
}

fn measure(
    process: &mut Process,
    name: &str,
    file: &str,
    action: &str,
    input: Value,
) -> PackResult<Outcome> {
    let host = MemoryHost::for_pack::<OtelExplorer>()?.file("files", name, "text/plain", b"");
    let folder = Folder::new()?;
    let mut request = host.request(action, input);
    folder.place(&mut request, "files", file.as_bytes())?;
    let (outcome, took) = process.invoke(&host, &request)?;
    let peak = process.peak_memory()? / (1024 * 1024);
    let most = u64::from(host.manifest().limits.memory_mib);
    eprintln!(
        "{action} of {name}: {} MiB, {took:?}, peak {peak} MiB",
        file.len() >> 20
    );
    assert!(peak <= most, "the process held {peak} of {most} MiB");
    Ok(outcome)
}

#[test]
fn a_long_log_fits_into_the_memory_of_the_pack() -> PackResult<()> {
    let file = log()?;
    let mut process = Process::start(PROGRAM)?;
    let all = measure(&mut process, "web.log", &file, "logs", json!({}))?.output;
    assert_eq!(all["records"], RECORDS);
    assert_eq!(all["levels"]["error"], RECORDS / 5);
    assert_eq!(all["masked"], json!([{"kind": "named", "count": RECORDS}]));
    let few = json!({"text": "user 4242 .* 17 ms", "regex": true});
    measure(&mut process, "web.log", &file, "logs", few)?;
    let errors = measure(&mut process, "web.log", &file, "errors", json!({}))?.output;
    assert_eq!(errors["errors"], RECORDS / 5);
    assert_eq!(errors["groups"], 1);
    let copy = measure(&mut process, "web.log", &file, "export", json!({}))?;
    assert_eq!(copy.output["items"], RECORDS);
    let bytes = content(&copy.files[0].content, &process.work.0)?;
    assert_eq!(copy.output["bytes"], bytes.len());
    assert!(!String::from_utf8_lossy(&bytes).contains("s3cr3t"));
    Ok(())
}

#[test]
fn a_file_with_many_traces_fits_into_the_memory_of_the_pack() -> PackResult<()> {
    let file = trace_file();
    let mut process = Process::start(PROGRAM)?;
    let all = measure(&mut process, "all.jsonl", &file, "traces", json!({}))?.output;
    assert_eq!(all["spans"], RECORDS);
    assert_eq!(all["traces"], RECORDS / 10);
    let trace = format!("{:032x}", 77);
    let one = measure(
        &mut process,
        "all.jsonl",
        &file,
        "waterfall",
        json!({"trace": trace}),
    )?
    .output;
    assert_eq!(one["span_count"], 10);
    measure(&mut process, "all.jsonl", &file, "errors", json!({}))?;
    Ok(())
}

/// The address of this computer in its network, if it has one. Nothing is sent for it.
fn own_address() -> Option<SocketAddr> {
    let socket = UdpSocket::bind("0.0.0.0:0").ok()?;
    socket.connect("192.0.2.1:9").ok()?;
    let address = socket.local_addr().ok()?;
    (!address.ip().is_loopback() && !address.ip().is_unspecified()).then_some(address)
}

#[test]
fn the_collector_is_only_there_for_this_computer() -> PackResult<()> {
    let port = free_port()?;
    let host = MemoryHost::for_pack::<OtelExplorer>()?;
    let mut process = Process::start(PROGRAM)?;
    let request = host.request(
        "collect",
        json!({"port": port, "seconds": 30, "idle_seconds": 1}),
    );
    let rounds: u32 = if cfg!(debug_assertions) { 200 } else { 5_000 };
    let (outcome, took) = thread::scope(|scope| -> PackResult<(Outcome, Duration)> {
        let sender = scope.spawn(move || -> PackResult<Duration> {
            let mut stream = connect(port)?;
            if let Some(mut elsewhere) = own_address() {
                elsewhere.set_port(port);
                let reached = TcpStream::connect_timeout(&elsewhere, Duration::from_secs(2));
                assert!(
                    reached.is_err(),
                    "other computers can reach it at {elsewhere}"
                );
            }
            let message = post("/v1/traces", "application/x-protobuf", "", TRACES);
            let started = Instant::now();
            for _ in 0..rounds {
                stream.write_all(&message).map_err(problem)?;
                assert_eq!(answer(&mut stream)?.0, 200);
            }
            Ok(started.elapsed())
        });
        let (outcome, _) = process.invoke(&host, &request)?;
        Ok((
            outcome,
            sender.join().map_err(|_| problem("the sender broke"))??,
        ))
    })?;
    let peak = process.peak_memory()? / (1024 * 1024);
    eprintln!(
        "collect: {rounds} messages, {} spans, {took:?}, peak {peak} MiB",
        outcome.output["spans"]
    );
    assert_eq!(outcome.output["spans"], rounds * 24);
    assert_eq!(outcome.output["ended"], "idle");
    let file = content(&outcome.files[0].content, &process.work.0)?;
    let start = format!("\"startTimeUnixNano\":\"{START}\"");
    let found = String::from_utf8_lossy(&file).matches(&start).count();
    assert_eq!(found % rounds as usize, 0);
    assert!(found > 0);
    Ok(())
}

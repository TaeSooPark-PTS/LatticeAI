//! The collector, and who may send to it.

use std::io::{Read, Write};
use std::net::{Ipv4Addr, TcpListener, TcpStream};
use std::thread;
use std::time::{Duration, Instant};

use flate2::write::GzEncoder;
use lattice_pack_sdk::testing::MemoryHost;
use lattice_pack_sdk::{ErrorCode, Outcome, PackResult};
use otel_explorer_pack::OtelExplorer;
use serde_json::{json, Value};

use crate::support::{ask, code, inline, problem, LOGS, METRICS, TRACES};

/// A port that nobody uses right now.
pub fn free_port() -> PackResult<u16> {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).map_err(problem)?;
    Ok(listener.local_addr().map_err(problem)?.port())
}

pub fn connect(port: u16) -> PackResult<TcpStream> {
    let until = Instant::now() + Duration::from_secs(10);
    loop {
        match TcpStream::connect((Ipv4Addr::LOCALHOST, port)) {
            Ok(stream) => {
                stream
                    .set_read_timeout(Some(Duration::from_secs(10)))
                    .map_err(problem)?;
                return Ok(stream);
            }
            Err(error) if Instant::now() > until => return Err(problem(error)),
            Err(_) => thread::sleep(Duration::from_millis(10)),
        }
    }
}

pub fn post(path: &str, form: &str, more: &str, body: &[u8]) -> Vec<u8> {
    let head = format!(
        "POST {path} HTTP/1.1\r\nHost: localhost\r\nContent-Type: {form}\r\n{more}Content-Length: {}\r\n\r\n",
        body.len()
    );
    [head.as_bytes(), body].concat()
}

const BINARY: &str = "application/x-protobuf";

/// Reads one answer: its status and its body.
pub fn answer(stream: &mut TcpStream) -> PackResult<(u16, Vec<u8>)> {
    let mut head = Vec::new();
    let mut byte = [0];
    while !head.ends_with(b"\r\n\r\n") {
        stream.read_exact(&mut byte).map_err(problem)?;
        head.push(byte[0]);
    }
    let head = String::from_utf8_lossy(&head).to_lowercase();
    let status = head
        .get(9..12)
        .and_then(|status| status.parse().ok())
        .unwrap_or(0);
    let length = head
        .lines()
        .find_map(|line| line.strip_prefix("content-length: ")?.trim().parse().ok())
        .unwrap_or(0);
    let mut body = vec![0; length];
    stream.read_exact(&mut body).map_err(problem)?;
    Ok((status, body))
}

/// Sends on a new connection.
fn send(port: u16, bytes: &[u8]) -> PackResult<u16> {
    let mut stream = connect(port)?;
    stream.write_all(bytes).map_err(problem)?;
    Ok(answer(&mut stream)?.0)
}

/// Collects while something sends.
fn collect<T: Send>(
    input: Value,
    sender: impl FnOnce(u16) -> PackResult<T> + Send,
) -> PackResult<(Outcome, T)> {
    let port = free_port()?;
    let host = MemoryHost::for_pack::<OtelExplorer>()?;
    let mut wanted = json!({"port": port, "seconds": 20, "idle_seconds": 1});
    if let (Some(wanted), Value::Object(input)) = (wanted.as_object_mut(), input) {
        wanted.extend(input);
    }
    thread::scope(|scope| {
        let sender = scope.spawn(move || sender(port));
        let outcome = host.run::<OtelExplorer>("collect", wanted)?;
        let sent = sender.join().map_err(|_| problem("the sender broke"))??;
        Ok((outcome, sent))
    })
}

#[test]
fn what_programs_send_becomes_a_file_for_the_other_actions() -> PackResult<()> {
    let (outcome, sent) = collect(json!({"name": "shop"}), |port| {
        let mut stream = connect(port)?;
        let mut statuses = Vec::new();
        // WHY: one connection for all, as exporters do it, and two requests at once at the end.
        stream
            .write_all(&post("/v1/traces", BINARY, "", TRACES))
            .map_err(problem)?;
        statuses.push(answer(&mut stream)?.0);
        let mut packed = GzEncoder::new(Vec::new(), flate2::Compression::default());
        packed.write_all(LOGS).map_err(problem)?;
        let packed = packed.finish().map_err(problem)?;
        let mut both = post("/v1/logs", BINARY, "Content-Encoding: gzip\r\n", &packed);
        both.extend(post("/v1/metrics", BINARY, "", METRICS));
        stream.write_all(&both).map_err(problem)?;
        statuses.push(answer(&mut stream)?.0);
        statuses.push(answer(&mut stream)?.0);
        Ok(statuses)
    })?;
    assert_eq!(sent, [200, 200, 200]);
    let output = &outcome.output;
    assert_eq!(output["ended"], "idle");
    assert_eq!(output["messages"], 3);
    assert_eq!(output["refused"], 0);
    assert_eq!(
        (&output["spans"], &output["logs"], &output["metrics"]),
        (&json!(24), &json!(10), &json!(7))
    );
    assert_eq!(output["services"], json!(["cart", "payment", "web"]));
    assert_eq!(outcome.files[0].name, "shop.otlp.jsonl");
    let file = inline(&outcome, 0)?;
    assert!(!file.contains("4111") && !file.contains("hunter2") && !file.contains("s3cr3t"));
    let errors = ask(&[("shop.otlp.jsonl", file.as_bytes())], "errors", json!({}))?;
    assert_eq!(errors["errors"], 3);
    Ok(())
}

#[test]
fn bodies_come_in_pieces_too() -> PackResult<()> {
    let line = json!({"resourceLogs": [{"scopeLogs": [{"logRecords": [{"body": {"stringValue": "hello"}}]}]}]}).to_string();
    let (outcome, ()) = collect(json!({}), |port| {
        let mut stream = connect(port)?;
        stream
            .write_all(b"POST /v1/logs HTTP/1.1\r\nHost: localhost\r\nContent-Type: application/json\r\nTransfer-Encoding: chunked\r\nExpect: 100-continue\r\n\r\n")
            .map_err(problem)?;
        let mut go_on = [0; 25];
        stream.read_exact(&mut go_on).map_err(problem)?;
        assert_eq!(&go_on, b"HTTP/1.1 100 Continue\r\n\r\n");
        for part in line.as_bytes().chunks(7) {
            stream
                .write_all(format!("{:x};note=1\r\n", part.len()).as_bytes())
                .map_err(problem)?;
            stream.write_all(part).map_err(problem)?;
            stream.write_all(b"\r\n").map_err(problem)?;
            thread::sleep(Duration::from_millis(1));
        }
        stream.write_all(b"0\r\nLast: 1\r\n\r\n").map_err(problem)?;
        let (status, body) = answer(&mut stream)?;
        assert_eq!((status, body.as_slice()), (200, b"{}".as_slice()));
        Ok(())
    })?;
    assert_eq!(outcome.output["logs"], 1);
    assert!(inline(&outcome, 0)?.contains("\"hello\""));
    Ok(())
}

#[test]
fn strangers_and_damaged_messages_are_refused() -> PackResult<()> {
    let huge = format!("POST /v1/logs HTTP/1.1\r\nHost: localhost\r\nContent-Type: {BINARY}\r\nContent-Length: 99999999999\r\n\r\n");
    let mut bomb = GzEncoder::new(Vec::new(), flate2::Compression::best());
    for _ in 0..65 {
        bomb.write_all(&vec![0; 1 << 20]).map_err(problem)?;
    }
    let bomb = bomb.finish().map_err(problem)?;
    let elsewhere = String::from_utf8_lossy(&post("/v1/logs", BINARY, "", b""))
        .replace("localhost", "evil.example");
    let requests: Vec<(u16, Vec<u8>)> = vec![
        (403, elsewhere.into_bytes()),
        (
            403,
            post("/v1/logs", BINARY, "Origin: https://evil.example\r\n", LOGS),
        ),
        (404, post("/v1/profiles", BINARY, "", LOGS)),
        (
            405,
            b"GET /v1/logs HTTP/1.1\r\nHost: localhost\r\n\r\n".to_vec(),
        ),
        (415, post("/v1/logs", "text/plain", "", LOGS)),
        (400, post("/v1/logs", BINARY, "", &LOGS[..LOGS.len() - 5])),
        (
            400,
            post("/v1/logs", "application/json", "", b"{\"resourceLogs\": ["),
        ),
        (
            400,
            post("/v1/logs", BINARY, "Content-Encoding: gzip\r\n", b"no gzip"),
        ),
        (413, huge.into_bytes()),
        (
            413,
            post("/v1/logs", BINARY, "Content-Encoding: gzip\r\n", &bomb),
        ),
        (
            400,
            b"\x16\x03\x01\x02\x00\x01\x00\x01\xfc\x03\x03\r\n\r\n".to_vec(),
        ),
        (
            431,
            format!(
                "GET / HTTP/1.1\r\nHost: localhost\r\nX: {}\r\n",
                "x".repeat(40_000)
            )
            .into_bytes(),
        ),
        (200, post("/v1/logs", BINARY, "", LOGS)),
    ];
    let count = requests.len() as u64;
    let (outcome, statuses) = collect(json!({}), move |port| {
        requests
            .into_iter()
            .map(|(wanted, request)| Ok((wanted, send(port, &request)?)))
            .collect::<PackResult<Vec<_>>>()
    })?;
    for (place, (wanted, got)) in statuses.into_iter().enumerate() {
        assert_eq!(got, wanted, "request {place}");
    }
    assert_eq!(outcome.output["refused"], count - 1);
    assert_eq!(outcome.output["messages"], 1);
    assert_eq!(outcome.output["logs"], 10);
    Ok(())
}

#[test]
fn many_programs_send_at_the_same_time() -> PackResult<()> {
    let (outcome, ()) = collect(json!({}), |port| {
        thread::scope(|scope| {
            let all: Vec<_> = (0..50)
                .map(|_| {
                    scope.spawn(move || {
                        for _ in 0..4 {
                            assert_eq!(send(port, &post("/v1/logs", BINARY, "", LOGS))?, 200);
                        }
                        Ok(())
                    })
                })
                .collect();
            all.into_iter()
                .try_for_each(|one| one.join().map_err(|_| problem("a sender broke"))?)
        })
    })?;
    // WHY: 200 messages are more than what stays inside an answer, so the file goes to the folder.
    assert_eq!(outcome.output["messages"], 200);
    assert_eq!(outcome.output["logs"], 2_000);
    drop(std::fs::remove_file("result.part"));
    Ok(())
}

#[test]
fn collecting_ends_when_it_should() -> PackResult<()> {
    let started = Instant::now();
    let host = MemoryHost::for_pack::<OtelExplorer>()?;
    let quiet = host.run::<OtelExplorer>(
        "collect",
        json!({"port": 0, "seconds": 1, "idle_seconds": 1}),
    )?;
    assert_eq!(quiet.output["ended"], "time");
    assert!(quiet.files.is_empty());
    let port = quiet.output["addresses"][0]
        .as_str()
        .unwrap_or_default()
        .to_string();
    assert!(port.starts_with("http://127.0.0.1:") && !port.ends_with(":0"));
    assert!(started.elapsed() < Duration::from_secs(3));

    // WHY: a program that is connected and says nothing must not hold up the end.
    let (silent, stream) = collect(json!({"seconds": 1}), |port| {
        let mut stream = connect(port)?;
        stream
            .write_all(b"POST /v1/logs HTTP/1.1\r\nHost: loc")
            .map_err(problem)?;
        Ok(stream)
    })?;
    assert_eq!(silent.output["ended"], "time");
    drop(stream);

    let cancelled = MemoryHost::for_pack::<OtelExplorer>()?;
    cancelled.cancel();
    let result = cancelled.run::<OtelExplorer>("collect", json!({"port": 0}));
    assert_eq!(code(result), Some(ErrorCode::Cancelled));
    Ok(())
}

#[test]
fn a_port_in_use_is_told() -> PackResult<()> {
    let taken = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).map_err(problem)?;
    let port = taken.local_addr().map_err(problem)?.port();
    let host = MemoryHost::for_pack::<OtelExplorer>()?;
    let result = host.run::<OtelExplorer>("collect", json!({"port": port, "seconds": 1}));
    assert_eq!(code(result), Some(ErrorCode::Unavailable));
    Ok(())
}

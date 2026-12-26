//! Files and runs for the tests.

use lattice_pack_sdk::testing::MemoryHost;
use lattice_pack_sdk::{Content, ErrorCode, Outcome, PackError, PackResult};
use otel_explorer_pack::OtelExplorer;
use serde_json::{json, Value};

pub const TRACES: &[u8] = include_bytes!("../../cases/traces.pb");
pub const LOGS: &[u8] = include_bytes!("../../cases/logs.pb");
pub const METRICS: &[u8] = include_bytes!("../../cases/metrics.pb");
pub const SHOP: &[u8] = include_bytes!("../../cases/shop.otlp.jsonl");
/// When the shop starts, in nanoseconds.
pub const START: u64 = 1_798_761_600_000_000_000;

pub fn host(files: &[(&str, &[u8])]) -> PackResult<MemoryHost> {
    let mut host = MemoryHost::for_pack::<OtelExplorer>()?;
    for (name, bytes) in files {
        host = host.file("files", name, "application/octet-stream", bytes);
    }
    Ok(host)
}

pub fn run(files: &[(&str, &[u8])], action: &str, input: Value) -> PackResult<Outcome> {
    host(files)?.run::<OtelExplorer>(action, input)
}

pub fn ask(files: &[(&str, &[u8])], action: &str, input: Value) -> PackResult<Value> {
    Ok(run(files, action, input)?.output)
}

/// The text of a file that stayed inside the answer.
pub fn inline(outcome: &Outcome, place: usize) -> PackResult<String> {
    match outcome.files.get(place).map(|file| &file.content) {
        Some(Content::Inline(bytes)) => String::from_utf8(bytes.0.clone())
            .map_err(|error| PackError::internal(error.to_string())),
        _ => Err(PackError::internal(
            "there is no such file inside the answer",
        )),
    }
}

/// The entry of a list whose field has this value.
pub fn entry<'v>(list: &'v Value, name: &str, value: &str) -> &'v Value {
    const NOTHING: Value = Value::Null;
    list.as_array()
        .and_then(|all| all.iter().find(|one| one[name] == value))
        .unwrap_or(&NOTHING)
}

pub fn len(list: &Value) -> usize {
    list.as_array().map_or(0, Vec::len)
}

/// One field of every entry of a list.
pub fn column(list: &Value, name: &str) -> Vec<Value> {
    list.as_array()
        .map(|all| all.iter().map(|one| one[name].clone()).collect())
        .unwrap_or_default()
}

/// The error code of a run that has to fail.
pub fn code(result: PackResult<impl Sized>) -> Option<ErrorCode> {
    result.err().map(|error| error.code)
}

pub fn problem(error: impl std::fmt::Display) -> PackError {
    PackError::internal(error.to_string())
}

/// A span in OTLP JSON.
pub fn span(
    trace: u64,
    id: u64,
    parent: u64,
    name: &str,
    (from, to): (u64, u64),
    more: Value,
) -> Value {
    let mut span = json!({
        "traceId": format!("{trace:032x}"),
        "spanId": format!("{id:016x}"),
        "name": name,
        "kind": 2,
        "startTimeUnixNano": (START + from * 1_000_000).to_string(),
        "endTimeUnixNano": (START + to * 1_000_000).to_string(),
    });
    if parent > 0 {
        span["parentSpanId"] = json!(format!("{parent:016x}"));
    }
    if let (Some(span), Value::Object(more)) = (span.as_object_mut(), more) {
        span.extend(more);
    }
    span
}

/// A line of OTLP JSON with the spans of one service.
pub fn spans(service: &str, spans: &[Value]) -> String {
    json!({"resourceSpans": [{
        "resource": {"attributes": [text("service.name", service)]},
        "scopeSpans": [{"scope": {"name": "test"}, "spans": spans}],
    }]})
    .to_string()
        + "\n"
}

pub fn text(name: &str, value: &str) -> Value {
    json!({"key": name, "value": {"stringValue": value}})
}

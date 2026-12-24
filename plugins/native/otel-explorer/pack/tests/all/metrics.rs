//! Metrics as series over time.

use lattice_pack_sdk::{ErrorCode, PackResult};
use serde_json::{json, Value};

use crate::support::{ask, code, column, entry, len, METRICS, SHOP, START};

fn show(input: Value) -> PackResult<Value> {
    ask(&[("metrics.pb", METRICS)], "metrics", input)
}

/// A line of OTLP JSON with one counter; points are start, time and value in seconds.
fn counter(host: &str, how: u8, rising: bool, points: &[(Option<u64>, u64, f64)]) -> String {
    let at = |seconds: u64| (START + seconds * 1_000_000_000).to_string();
    let points: Vec<Value> = points
        .iter()
        .map(|(start, time, value)| {
            let mut point = json!({"timeUnixNano": at(*time), "asDouble": value});
            if let Some(start) = start {
                point["startTimeUnixNano"] = json!(at(*start));
            }
            point
        })
        .collect();
    json!({"resourceMetrics": [{
        "resource": {"attributes": [{"key": "host.name", "value": {"stringValue": host}}]},
        "scopeMetrics": [{"metrics": [{"name": "n", "sum": {"aggregationTemporality": how, "isMonotonic": rising, "dataPoints": points}}]}],
    }]})
    .to_string()
        + "\n"
}

fn total(file: &str, input: Value) -> PackResult<Value> {
    let mut wanted = json!({"name": "n"});
    if let (Some(wanted), Value::Object(input)) = (wanted.as_object_mut(), input) {
        wanted.extend(input);
    }
    ask(&[("a.jsonl", file.as_bytes())], "metrics", wanted)
}

#[test]
fn all_metrics_are_listed() -> PackResult<()> {
    let answer = show(json!({}))?;
    let kinds = |name: &str| entry(&answer["metrics"], "name", name)["kind"].clone();
    assert_eq!(len(&answer["metrics"]), 6);
    assert_eq!(kinds("http.server.requests"), "counter");
    assert_eq!(kinds("connections"), "up_down_counter");
    assert_eq!(kinds("queue.length"), "gauge");
    assert_eq!(kinds("http.server.duration"), "histogram");
    assert_eq!(kinds("rpc.size"), "exponential_histogram");
    assert_eq!(kinds("gc.pause"), "summary");
    let requests = entry(&answer["metrics"], "name", "http.server.requests");
    assert_eq!(requests["series"], 2);
    assert_eq!(requests["points"], 10);
    assert_eq!(requests["services"], json!(["web", "payment"]));
    let json = ask(&[("shop.otlp.jsonl", SHOP)], "metrics", json!({}))?;
    assert_eq!(
        json["metrics"], answer["metrics"],
        "both forms say the same"
    );
    Ok(())
}

#[test]
fn a_restart_loses_nothing() -> PackResult<()> {
    let answer = show(json!({"name": "http.server.requests", "group_by": ["service.name"]}))?;
    assert_eq!(answer["restarts"], 1);
    assert_eq!(answer["shows"], "increase");
    let web = &answer["groups"][0];
    assert_eq!(web["group"], json!({"service.name": "web"}));
    // WHY: 60 before the restart and 25 after it.
    assert_eq!(web["total"]["value"], 85.0);
    assert_eq!(
        column(&web["over_time"]["bars"], "value"),
        [10.0, 20.0, 30.0, 5.0, 20.0]
    );
    assert_eq!(web["over_time"]["width_ms"], 60_000);
    let all = show(json!({"name": "http.server.requests"}))?;
    assert_eq!(all["groups"][0]["total"]["value"], 90.0);
    assert_eq!(all["groups"][0]["series"], 2);
    Ok(())
}

#[test]
fn a_restart_without_start_times_is_seen_too() -> PackResult<()> {
    let points = [
        (None, 10, 100.0),
        (None, 20, 130.0),
        (None, 30, 7.0),
        (None, 40, 9.0),
    ];
    let answer = total(&counter("a", 2, true, &points), json!({}))?;
    // WHY: what was counted before the first point is not known.
    assert_eq!(answer["groups"][0]["total"]["value"], 39.0);
    assert_eq!(answer["restarts"], 1);
    Ok(())
}

#[test]
fn what_was_counted_long_before_is_no_peak() -> PackResult<()> {
    let points = [
        (Some(0), 9_000, 5_000.0),
        (Some(0), 9_010, 5_002.0),
        (Some(0), 9_020, 5_005.0),
    ];
    let answer = total(&counter("a", 2, true, &points), json!({}))?;
    assert_eq!(answer["groups"][0]["total"]["value"], 5.0);
    assert_eq!(answer["groups"][0]["total"]["per_second"], 0.25);

    let points = [
        (Some(0), 60, 10.0),
        (Some(0), 120, 30.0),
        (Some(0), 180, 60.0),
    ];
    let file = counter("a", 2, true, &points);
    assert_eq!(
        total(&file, json!({}))?["groups"][0]["total"]["value"],
        60.0
    );
    let later = json!({"filter": {"from": "2027-01-01T09:02:00"}});
    assert_eq!(total(&file, later)?["groups"][0]["total"]["value"], 30.0);

    let once = counter("a", 2, true, &[(Some(0), 9_000, 12.0)]);
    assert_eq!(
        total(&once, json!({}))?["groups"][0]["total"]["value"],
        12.0,
        "a program that sends once at its end"
    );
    let short = [(Some(0), 40, 3.0), (Some(0), 41, 3.0), (Some(0), 42, 4.0)];
    let answer = total(&counter("a", 2, true, &short), json!({}))?;
    assert_eq!(
        answer["groups"][0]["total"]["value"], 4.0,
        "a program that is over before it sends regularly"
    );
    Ok(())
}

#[test]
fn deltas_are_added() -> PackResult<()> {
    let points = [(Some(0), 10, 3.0), (Some(10), 20, 4.0), (Some(20), 30, 5.0)];
    let answer = total(&counter("a", 1, true, &points), json!({}))?;
    assert_eq!(answer["groups"][0]["total"]["value"], 12.0);
    assert_eq!(answer["groups"][0]["total"]["per_second"], 0.4);
    let points = [(Some(0), 10, 3.0), (Some(10), 20, -1.0)];
    let answer = total(&counter("a", 1, false, &points), json!({}))?;
    assert_eq!(answer["shows"], "increase");
    assert_eq!(answer["groups"][0]["total"]["value"], 2.0);
    Ok(())
}

#[test]
fn points_that_come_twice_count_once() -> PackResult<()> {
    let one = counter("a", 1, true, &[(Some(0), 10, 3.0), (Some(10), 20, 4.0)]);
    let answer = total(
        &format!(
            "{one}{one}{}",
            counter("b", 1, true, &[(Some(0), 10, 10.0)])
        ),
        json!({}),
    )?;
    assert_eq!(answer["groups"][0]["total"]["value"], 17.0);
    assert_eq!(answer["series"], 2);
    let answer = total(&one, json!({"group_by": ["host.name", "nothing"]}))?;
    assert_eq!(
        answer["groups"][0]["group"],
        json!({"host.name": "a", "nothing": null})
    );
    Ok(())
}

#[test]
fn quantiles_come_out_of_buckets() -> PackResult<()> {
    let answer = show(json!({"name": "http.server.duration", "quantiles": [0.5, 0.99, 1.0]}))?;
    let all = &answer["groups"][0]["total"];
    assert_eq!(all["count"], 100);
    assert_eq!(all["average"], 100.0);
    // WHY: the middle one of 100 values is the 25th of 50 between 50 and 100.
    assert_eq!(all["quantiles"]["p50"], 75.0);
    assert_eq!(all["quantiles"]["p100"], 400.0);
    let sizes = show(json!({"name": "rpc.size"}))?;
    assert_eq!(sizes["groups"][0]["total"]["count"], 11);
    let pauses = show(json!({"name": "gc.pause"}))?;
    assert_eq!(
        pauses["groups"][0]["total"]["quantiles"],
        json!({"p50": 9.0, "p99": 21.0})
    );
    let level = show(json!({"name": "connections"}))?;
    assert_eq!(level["shows"], "average");
    assert_eq!(
        level["groups"][0]["total"],
        json!({"value": 5.0, "min": 2.0, "max": 8.0})
    );
    Ok(())
}

#[test]
fn a_metric_that_is_not_there_is_an_error() {
    assert_eq!(
        code(show(json!({"name": "nothing"}))),
        Some(ErrorCode::NotFound)
    );
    let two = counter("a", 1, true, &[(Some(0), 10, 3.0)])
        + &json!({"resourceMetrics": [{"scopeMetrics": [{"metrics": [{"name": "n", "gauge": {"dataPoints": [{"asInt": "4", "timeUnixNano": START.to_string()}]}}]}]}]}).to_string();
    assert_eq!(code(total(&two, json!({}))), Some(ErrorCode::Unsupported));
}

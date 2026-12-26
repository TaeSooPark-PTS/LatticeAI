//! Traces, their waterfall and the path that the end waited for.

use lattice_pack_sdk::testing::MemoryHost;
use lattice_pack_sdk::{ErrorCode, GraphNode, PackResult, TrustLabel};
use otel_explorer_pack::OtelExplorer;
use serde_json::{json, Value};

use crate::support::{
    ask, code, column, entry, inline, len, run, span, spans, text, LOGS, SHOP, TRACES,
};

const BAD: &str = "4bf92f3577b34da60000000000000004";

#[test]
fn traces_are_listed_with_their_operations_and_calls() -> PackResult<()> {
    let answer = ask(&[("traces.pb", TRACES)], "traces", json!({}))?;
    assert_eq!(answer["spans"], 24);
    assert_eq!(answer["traces"], 4);
    let first = &answer["items"][0];
    assert_eq!(first["trace"], BAD);
    assert_eq!(first["name"], "GET /checkout");
    assert_eq!(first["service"], "web");
    assert_eq!(first["ms"], 400.0);
    assert_eq!(first["spans"], 6);
    assert_eq!(first["failed"], 3);
    assert_eq!(first["complete"], true);
    assert_eq!(first["start"], "2027-01-01T00:03:00Z");

    let charge = entry(&answer["operations"], "name", "Charge");
    assert_eq!(charge["calls"], 4);
    assert_eq!(charge["failed"], 1);
    assert_eq!(charge["total_ms"], 480.0);
    assert_eq!(charge["max_ms"], 330.0);

    let calls = &answer["calls"];
    assert_eq!(len(calls), 2);
    let payment = entry(calls, "to", "payment");
    assert_eq!(payment["from"], "web");
    assert_eq!(payment["calls"], 4);
    assert_eq!(payment["failed"], 1);
    Ok(())
}

#[test]
fn traces_are_filtered_and_sorted() -> PackResult<()> {
    let found = |input: Value| -> PackResult<Vec<String>> {
        let answer = ask(&[("traces.pb", TRACES)], "traces", input)?;
        let traces = column(&answer["items"], "trace");
        Ok(traces
            .iter()
            .filter_map(|trace| trace.as_str()?.get(31..).map(str::to_string))
            .collect())
    };
    assert_eq!(found(json!({"failed": true}))?, ["4"]);
    assert_eq!(found(json!({"min_ms": 200}))?, ["4"]);
    assert_eq!(found(json!({"order": "oldest"}))?, ["1", "2", "3", "4"]);
    assert_eq!(
        found(json!({"order": "newest", "skip": 1, "limit": 2}))?,
        ["3", "2"]
    );
    assert_eq!(found(json!({"name": "charge"}))?.len(), 4);
    assert_eq!(found(json!({"name": "nothing"}))?.len(), 0);
    let hour = json!({"from": "2027-01-01T09:01:00", "to": "2027-01-01T09:02:30"});
    assert_eq!(
        found(json!({"filter": hour, "order": "oldest"}))?,
        ["2", "3"]
    );
    let status =
        json!({"attributes": [{"name": "http.response.status_code", "op": "gt", "value": 499}]});
    assert_eq!(found(json!({"filter": status}))?, ["4"]);
    let backwards = json!({"filter": {"from": 5, "to": 5}});
    assert_eq!(code(found(backwards)), Some(ErrorCode::InvalidInput));
    Ok(())
}

#[test]
fn both_forms_of_otlp_say_the_same() -> PackResult<()> {
    for (action, input) in [
        ("traces", json!({})),
        ("waterfall", json!({"trace": BAD, "logs": false})),
        ("errors", json!({"filter": {"services": ["web"]}})),
    ] {
        let of = |file: (&str, &[u8])| -> PackResult<Value> {
            let mut answer = ask(&[file], action, input.clone())?;
            if let Some(answer) = answer.as_object_mut() {
                answer.remove("sources");
                answer.remove("masked");
            }
            let mut text = answer.to_string();
            text = text
                .replace("shop.otlp.jsonl", "file")
                .replace("traces.pb", "file");
            text = text.replace("\"line\":1,", "");
            serde_json::from_str(&text).map_err(crate::support::problem)
        };
        assert_eq!(
            of(("traces.pb", TRACES))?,
            of(("shop.otlp.jsonl", SHOP))?,
            "{action}"
        );
    }
    Ok(())
}

#[test]
fn a_waterfall_is_a_tree_with_the_critical_path() -> PackResult<()> {
    let files = [("traces.pb", TRACES), ("logs.pb", LOGS)];
    let outcome = run(&files, "waterfall", json!({}))?;
    let answer = &outcome.output;
    assert_eq!(answer["trace"], BAD, "the failed one comes first");
    assert_eq!(answer["ms"], 400.0);
    let names = column(&answer["spans"], "name");
    let wanted = [
        "GET /checkout",
        "POST cart",
        "GetCart",
        "SELECT items",
        "POST payment",
        "Charge",
    ];
    assert_eq!(names, wanted);
    assert_eq!(column(&answer["spans"], "depth"), [0, 1, 2, 3, 1, 2]);
    let root = &answer["spans"][0];
    // WHY: of 400 ms, 40 went to the cart and 340 to the payment, one after the other.
    assert_eq!(root["self_ms"], 20.0);
    let critical: f64 = column(&answer["services"], "critical_ms")
        .iter()
        .filter_map(Value::as_f64)
        .sum();
    assert!((critical - 400.0).abs() < 1e-6, "{critical}");
    assert_eq!(
        entry(&answer["services"], "name", "payment")["critical_ms"],
        330.0
    );
    let path = answer["critical_path"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    let mut at = 0.0;
    for part in &path {
        assert_eq!(part["from_ms"], at, "the path has no gaps");
        at = part["to_ms"].as_f64().unwrap_or(-1.0);
    }
    assert_eq!(at, 400.0);
    assert_eq!(len(&answer["logs"]), 3);

    let picture = inline(&outcome, 0)?;
    assert!(picture.starts_with("<svg ") && picture.trim_end().ends_with("</svg>"));
    assert_eq!(outcome.files[0].media_type, "image/svg+xml");
    assert!(!picture.contains("<script") && !picture.contains("href"));
    Ok(())
}

#[test]
fn names_of_spans_are_only_text_in_the_picture() -> PackResult<()> {
    let evil = "</text><script>alert(1)</script>&\u{0}\"";
    let line = spans("<b>", &[span(1, 1, 0, evil, (0, 9), json!({}))]);
    let outcome = run(&[("a.jsonl", line.as_bytes())], "waterfall", json!({}))?;
    let picture = inline(&outcome, 0)?;
    assert!(
        !picture.contains("<script") && !picture.contains("<b>"),
        "{picture}"
    );
    assert!(!picture.contains('\u{0}'));
    assert!(picture.contains("&lt;script&gt;"));
    Ok(())
}

#[test]
fn damaged_traces_are_shown_as_far_as_they_go() -> PackResult<()> {
    let line = spans(
        "a",
        &[
            span(1, 1, 9, "parent is missing", (0, 100), json!({})),
            span(1, 2, 1, "child", (10, 60), json!({})),
            span(1, 2, 1, "child", (10, 60), json!({})),
            span(1, 3, 4, "circle", (20, 30), json!({})),
            span(1, 4, 3, "circle too", (20, 30), json!({})),
            span(1, 5, 5, "own parent", (40, 50), json!({})),
            span(1, 6, 1, "ends before it starts", (90, 80), json!({})),
        ],
    ) + &spans("b", &[span(1, 7, 2, "early clock", (4, 30), json!({}))]);
    let answer = ask(&[("a.jsonl", line.as_bytes())], "waterfall", json!({}))?;
    assert_eq!(answer["span_count"], 7);
    assert_eq!(len(&answer["spans"]), 7);
    let problems = &answer["problems"];
    assert_eq!(problems["missing_parents"], 1);
    assert_eq!(problems["repeated"], 1);
    assert_eq!(
        problems["circles"].as_u64().map(|circles| circles >= 2),
        Some(true)
    );
    assert_eq!(problems["clock_skew_ms"], 6.0);
    Ok(())
}

#[test]
fn a_large_trace_keeps_to_its_limit() -> PackResult<()> {
    let all: Vec<Value> = (1..=5_000)
        .map(|id| {
            let more = json!({"attributes": [text("n", &"x".repeat(900))]});
            span(1, id, id / 2, "work", (id, 10_000 - id), more)
        })
        .collect();
    let file = spans("a", &all);
    let answer = ask(
        &[("a.jsonl", file.as_bytes())],
        "waterfall",
        json!({"limit": 100}),
    )?;
    assert_eq!(answer["span_count"], 5_000);
    assert_eq!(len(&answer["spans"]), 100);
    assert_eq!(answer["problems"]["not_shown"], 4_900);
    let hidden: u64 = column(&answer["spans"], "hidden")
        .iter()
        .filter_map(Value::as_u64)
        .sum();
    assert!(hidden > 0);
    let answer = ask(
        &[("a.jsonl", file.as_bytes())],
        "waterfall",
        json!({"limit": 10_000}),
    )?;
    assert_eq!(len(&answer["spans"]), 5_000);
    assert!(answer["problems"]["without_details"].as_u64() > Some(0));
    Ok(())
}

#[test]
fn a_trace_that_is_not_there_is_an_error() {
    let missing = json!({"trace": "00000000000000000000000000000abc"});
    let result = ask(&[("traces.pb", TRACES)], "waterfall", missing);
    assert_eq!(code(result), Some(ErrorCode::NotFound));
    let wrong = json!({"trace": "this is not a trace"});
    let result = ask(&[("traces.pb", TRACES)], "waterfall", wrong);
    assert_eq!(code(result), Some(ErrorCode::InvalidInput));
}

pub fn symbol(id: &str, title: &str, path: &str, (start, end): (u32, u32)) -> GraphNode {
    GraphNode {
        id: id.into(),
        kind: "function".into(),
        title: title.into(),
        summary: path.into(),
        properties: json!({"path": path, "start_line": start, "end_line": end, "repo": "shop", "qualified_name": title}),
        label: TrustLabel::user_direct(),
        evidence: Vec::new(),
    }
}

#[test]
fn spans_lead_to_their_source_code() -> PackResult<()> {
    let host = MemoryHost::for_pack::<OtelExplorer>()?
        .file("files", "traces.pb", "application/x-protobuf", TRACES)
        .graph(
            vec![
                symbol("n1", "charge", "app/payment/charge.py", (30, 60)),
                symbol("n2", "charge", "other/billing/charge.py", (30, 60)),
                symbol("n3", "refund", "app/payment/charge.py", (70, 90)),
            ],
            Vec::new(),
        );
    let answer = host.run::<OtelExplorer>("waterfall", json!({}))?.output;
    let source = &entry(&answer["spans"], "name", "Charge")["source"];
    assert_eq!(source["node"], "n1", "{source}");
    assert_eq!(source["line"], 41);
    assert_eq!(source["same_parts"], 3);
    assert_eq!(answer["source_links"], true);
    Ok(())
}

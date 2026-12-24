//! Errors in groups, and the source code that they lead to.

use lattice_pack_sdk::testing::MemoryHost;
use lattice_pack_sdk::PackResult;
use otel_explorer_pack::OtelExplorer;
use serde_json::{json, Value};

use crate::support::{ask, column, entry, len, span, spans, text, LOGS, SHOP, TRACES};
use crate::traces::symbol;

fn exception(kind: &str, message: &str, stack: &str, at: u64) -> Value {
    json!({
        "name": "exception",
        "timeUnixNano": (crate::support::START + at * 1_000_000).to_string(),
        "attributes": [text("exception.type", kind), text("exception.message", message), text("exception.stacktrace", stack)],
    })
}

fn python(file: &str, line: u32, function: &str) -> String {
    format!("Traceback (most recent call last):\n  File \"{file}\", line {line}, in {function}\n    x\nValueError: no\n")
}

#[test]
fn a_span_and_its_log_tell_of_one_error() -> PackResult<()> {
    let files = [("traces.pb", TRACES), ("logs.pb", LOGS)];
    let answer = ask(&files, "errors", json!({}))?;
    let declined = entry(&answer["items"], "kind", "payment.errors.CardDeclined");
    assert_eq!(declined["count"], 1);
    assert_eq!(declined["services"], json!(["payment"]));
    assert_eq!(
        declined["message"],
        "card [masked:card_number] was declined for order 7"
    );
    let own = &declined["frames"][0];
    assert_eq!(own["file"], "/srv/app/payment/charge.py");
    assert_eq!(own["line"], 41);
    assert_eq!(own["function"], "charge");
    assert_eq!(own["own"], true);
    // WHY: the other two spans only failed because of this one, and have no exception of their own.
    assert_eq!(answer["errors"], 3);
    assert_eq!(answer["groups"], 3);
    assert_eq!(
        ask(&[("shop.otlp.jsonl", SHOP)], "errors", json!({}))?["errors"],
        3
    );
    Ok(())
}

#[test]
fn errors_group_by_cause_and_not_by_numbers() -> PackResult<()> {
    let mut all = Vec::new();
    for turn in 1..=60_u64 {
        // WHY: the line moves as in a new release, and every message has other numbers.
        let line = if turn > 30 { 12 } else { 10 };
        let events = match turn % 3 {
            0 => exception(
                "ValueError",
                &format!("row {turn} is bad"),
                &python("/app/a.py", line, "load"),
                turn,
            ),
            1 => exception(
                "ValueError",
                &format!("row {turn} is bad"),
                &python("/app/b.py", line, "load"),
                turn,
            ),
            _ => exception(
                "KeyError",
                &format!("no order {turn} for 10.0.0.{turn}"),
                "",
                turn,
            ),
        };
        let more = json!({"events": [events], "status": {"code": 2}});
        all.push(span(turn, turn, 0, "job", (turn, turn + 1), more));
    }
    let file = spans("jobs", &all);
    let answer = ask(&[("a.jsonl", file.as_bytes())], "errors", json!({}))?;
    assert_eq!(answer["errors"], 60);
    assert_eq!(answer["groups"], 3, "{:#}", answer["items"]);
    assert_eq!(column(&answer["items"], "count"), [20, 20, 20]);
    assert_eq!(column(&answer["items"], "traces"), [20, 20, 20]);
    assert_eq!(len(&answer["items"][0]["examples"]), 5);
    let ids = column(&answer["items"], "id");
    let again = ask(
        &[("other.jsonl", file.as_bytes())],
        "errors",
        json!({"order": "frequent"}),
    )?;
    assert_eq!(column(&again["items"], "id"), ids, "the ids stay the same");
    let found = ask(
        &[("a.jsonl", file.as_bytes())],
        "errors",
        json!({"text": "keyerror"}),
    )?;
    assert_eq!(found["groups"], 1);
    Ok(())
}

#[test]
fn the_same_error_twice_in_one_span_counts_twice() -> PackResult<()> {
    let twice = json!({"events": [exception("E", "no", "", 1), exception("E", "no", "", 2)], "status": {"code": 2}});
    let file = spans("a", &[span(1, 1, 0, "retry", (0, 9), twice)]);
    let answer = ask(&[("a.jsonl", file.as_bytes())], "errors", json!({}))?;
    assert_eq!(answer["errors"], 2);
    assert_eq!(answer["groups"], 1);
    Ok(())
}

#[test]
fn new_errors_come_first_when_asked() -> PackResult<()> {
    let at = |id: u64, kind: &str, at: u64| {
        let more = json!({"events": [exception(kind, "no", "", at)], "status": {"code": 2}});
        span(id, id, 0, "job", (at, at + 1), more)
    };
    let file = spans(
        "a",
        &[
            at(1, "Old", 0),
            at(2, "Old", 900),
            at(3, "Old", 901),
            at(4, "New", 500),
        ],
    );
    let kinds = |order: &str| -> PackResult<Vec<Value>> {
        let answer = ask(
            &[("a.jsonl", file.as_bytes())],
            "errors",
            json!({"order": order}),
        )?;
        Ok(column(&answer["items"], "kind"))
    };
    assert_eq!(kinds("frequent")?, ["Old", "New"]);
    assert_eq!(kinds("newest")?, ["Old", "New"]);
    assert_eq!(kinds("new")?, ["New", "Old"]);
    Ok(())
}

#[test]
fn frames_lead_to_the_lines_of_the_code_graph() -> PackResult<()> {
    let host = || -> PackResult<MemoryHost> {
        Ok(MemoryHost::for_pack::<OtelExplorer>()?.file(
            "files",
            "logs.pb",
            "application/x-protobuf",
            LOGS,
        ))
    };
    let nodes = vec![
        symbol("charge", "charge", "app/payment/charge.py", (30, 60)),
        symbol("post", "post", "app/payment/charge.py", (40, 44)),
        symbol("server", "handle", "app/payment/server.py", (80, 99)),
        symbol("requests", "post", "requests/api.py", (100, 120)),
    ];
    let answer = host()?
        .graph(nodes, Vec::new())
        .run::<OtelExplorer>("errors", json!({}))?
        .output;
    let frames = &answer["items"][0]["frames"];
    // WHY: a smaller symbol is around the line too, but the frame names the function.
    assert_eq!(frames[0]["source"]["node"], "charge");
    assert_eq!(frames[0]["source"]["path"], "app/payment/charge.py");
    assert_eq!(frames[0]["source"]["start_line"], 30);
    assert_eq!(frames[0]["source"]["repo"], "shop");
    assert_eq!(frames[1]["source"]["node"], "server");
    assert_eq!(frames[2]["own"], false);
    assert_eq!(
        frames[2]["source"],
        Value::Null,
        "code of libraries is not looked up"
    );

    let two = vec![
        symbol("one", "charge", "a/charge.py", (30, 60)),
        symbol("two", "charge", "b/charge.py", (30, 60)),
        symbol("elsewhere", "refund", "payment/charge.py", (70, 90)),
    ];
    let answer = host()?
        .graph(two, Vec::new())
        .run::<OtelExplorer>("errors", json!({}))?
        .output;
    assert_eq!(answer["items"][0]["frames"][0]["source"]["uncertain"], true);

    let without = host()?
        .refusing()
        .run::<OtelExplorer>("errors", json!({}))?
        .output;
    assert_eq!(
        len(&without["items"]),
        1,
        "errors are shown without the graph too"
    );
    Ok(())
}

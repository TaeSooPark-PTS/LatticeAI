//! Copies without secrets that other tools read.

use lattice_pack_sdk::{ErrorCode, PackResult};
use serde_json::{json, Value};

use crate::support::{ask, code, inline, run, LOGS, METRICS, SHOP, TRACES};

const ALL: [(&str, &[u8]); 3] = [
    ("traces.pb", TRACES),
    ("logs.pb", LOGS),
    ("metrics.pb", METRICS),
];

#[test]
fn a_copy_says_the_same_as_the_original() -> PackResult<()> {
    let outcome = run(&ALL, "export", json!({"name": "clean"}))?;
    assert_eq!(outcome.files[0].name, "clean.otlp.jsonl");
    assert_eq!(outcome.output["items"], 24 + 10 + 7);
    let copy = inline(&outcome, 0)?;
    assert_eq!(outcome.output["bytes"], copy.len());
    assert!(!copy.contains("4111") && !copy.contains("hunter2") && !copy.contains("plain-secret"));

    for (action, input) in [
        ("traces", json!({})),
        ("waterfall", json!({"picture": false})),
        ("errors", json!({})),
        ("metrics", json!({})),
        (
            "metrics",
            json!({"name": "http.server.requests", "group_by": ["service.name"]}),
        ),
        ("metrics", json!({"name": "http.server.duration"})),
        ("metrics", json!({"name": "rpc.size"})),
        ("metrics", json!({"name": "gc.pause"})),
        ("logs", json!({"facets": ["user.id"]})),
    ] {
        let of = |files: &[(&str, &[u8])]| -> PackResult<Value> {
            let mut answer = ask(files, action, input.clone())?;
            without_places(&mut answer);
            Ok(answer)
        };
        assert_eq!(
            of(&[("copy.jsonl", copy.as_bytes())])?,
            of(&ALL)?,
            "{action} {input}"
        );
    }
    let again = run(&[("copy.jsonl", copy.as_bytes())], "export", json!({}))?;
    assert_eq!(inline(&again, 0)?, copy, "a copy of the copy is the copy");
    assert_eq!(again.output["masked"], json!([]));
    Ok(())
}

/// Takes out where something was read, and how many secrets there were.
fn without_places(value: &mut Value) {
    match value {
        Value::Object(fields) => {
            for name in ["file", "line", "sources", "masked"] {
                fields.remove(name);
            }
            fields.values_mut().for_each(without_places);
        }
        Value::Array(items) => items.iter_mut().for_each(without_places),
        _ => {}
    }
}

#[test]
fn only_what_was_asked_for_is_in_the_copy() -> PackResult<()> {
    let items = |input: Value| -> PackResult<u64> {
        Ok(ask(&ALL, "export", input)?["items"]
            .as_u64()
            .unwrap_or(u64::MAX))
    };
    assert_eq!(items(json!({"signals": ["logs"]}))?, 10);
    assert_eq!(
        items(json!({"trace": "4bf92f3577b34da60000000000000004"}))?,
        6 + 3
    );
    assert_eq!(items(json!({"filter": {"services": ["cart"]}}))?, 8);
    assert_eq!(items(json!({"filter": {"to": 1}}))?, 0);
    let wrong = ask(
        &[("shop.otlp.jsonl", SHOP)],
        "export",
        json!({"signals": ["profiles"]}),
    );
    assert_eq!(code(wrong), Some(ErrorCode::InvalidInput));
    let strange = run(&ALL, "export", json!({"name": "../../etc/con?"}))?;
    assert_eq!(strange.files[0].name, "_.._etc_con_.otlp.jsonl");
    Ok(())
}

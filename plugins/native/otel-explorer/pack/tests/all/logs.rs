//! Logs of all kinds, and the search in them.

use std::io::Write;

use flate2::write::GzEncoder;
use lattice_pack_sdk::{ErrorCode, PackResult};
use serde_json::{json, Value};

use crate::support::{ask, code, column, entry, len, problem, LOGS};

const SERVICE: &[u8] = include_bytes!("../../cases/service.log");

fn search(file: &[u8], input: Value) -> PackResult<Value> {
    ask(&[("a.log", file)], "logs", input)
}

fn messages(answer: &Value) -> Vec<String> {
    column(&answer["items"], "message")
        .iter()
        .filter_map(|message| message.as_str().map(str::to_string))
        .collect()
}

#[test]
fn a_log_of_a_program_becomes_records() -> PackResult<()> {
    let answer = search(SERVICE, json!({"order": "oldest"}))?;
    assert_eq!(answer["records"], 6, "the stack trace belongs to its line");
    assert_eq!(
        column(&answer["items"], "level"),
        ["info", "warn", "error", "info", "error", "info"]
    );
    assert_eq!(column(&answer["items"], "line"), [1, 2, 3, 8, 9, 10]);
    // WHY: the lines have no zone, so the zone of the user counts.
    assert_eq!(answer["items"][0]["time"], "2026-12-31T00:00:01.120Z");
    assert_eq!(answer["items"][4]["attributes"]["order"], 17);
    assert_eq!(answer["items"][5]["message"], "charge done");
    assert_eq!(answer["levels"], json!({"info": 3, "warn": 1, "error": 2}));
    let errors = ask(&[("a.log", SERVICE)], "errors", json!({}))?;
    let failed = entry(&errors["items"], "kind", "java.lang.IllegalStateException");
    assert_eq!(failed["frames"][0]["file"], "com/shop/Cart.java");
    assert_eq!(failed["frames"][2]["own"], false);
    Ok(())
}

#[test]
fn search_finds_text_levels_and_times() -> PackResult<()> {
    let found = |input: Value| -> PackResult<u64> {
        Ok(search(SERVICE, input)?["matching"]
            .as_u64()
            .unwrap_or(u64::MAX))
    };
    assert_eq!(found(json!({"text": "SLOW request"}))?, 2);
    assert_eq!(
        found(json!({"text": "SLOW request", "match_case": true}))?,
        0
    );
    assert_eq!(
        found(json!({"text": "request \\d+ ms.*4[12]$", "regex": true}))?,
        2
    );
    assert_eq!(
        found(json!({"text": "request \\d+ (ms|failed)", "regex": true}))?,
        3
    );
    assert_eq!(
        found(json!({"text": "^request \\d+ ms", "regex": true}))?,
        0
    );
    assert_eq!(
        found(json!({"text": "Checkout.java:18"}))?,
        1,
        "also inside of a stack trace"
    );
    assert_eq!(found(json!({"level": "warn"}))?, 3);
    assert_eq!(found(json!({"filter": {"services": ["payment"]}}))?, 2);
    assert_eq!(
        found(json!({"filter": {"from": "2026-12-31T09:00:03", "to": "2026-12-31T09:00:05"}}))?,
        2
    );
    assert_eq!(
        found(json!({"filter": {"attributes": [{"name": "order", "op": "exists"}]}}))?,
        2
    );
    let broken = search(SERVICE, json!({"text": "(", "regex": true}));
    assert_eq!(code(broken), Some(ErrorCode::InvalidInput));
    let answer = ask(
        &[("logs.pb", LOGS)],
        "logs",
        json!({"trace": "4bf92f3577b34da60000000000000004"}),
    )?;
    assert_eq!(answer["matching"], 3);
    Ok(())
}

#[test]
fn patterns_and_facets_count_what_is_alike() -> PackResult<()> {
    let answer = ask(
        &[("logs.pb", LOGS)],
        "logs",
        json!({"facets": ["user.id", "host.name"], "limit": 0}),
    )?;
    assert_eq!(len(&answer["items"]), 0);
    let first = &answer["patterns"][0];
    assert_eq!(first["shape"], "checkout started for user <n>");
    assert_eq!(first["count"], 4);
    assert_eq!(answer["facets"][0]["records"], 4);
    assert_eq!(answer["facets"][1]["values"][0]["count"], 5);
    let bars: u64 = column(&answer["over_time"]["bars"], "count")
        .iter()
        .filter_map(Value::as_u64)
        .sum();
    assert_eq!(bars, 10);
    Ok(())
}

#[test]
fn rows_are_paged() -> PackResult<()> {
    let file: String = (0..500)
        .map(|n| format!("2027-01-01T00:{:02}:{:02}Z INFO line {n}\n", n / 60, n % 60))
        .collect();
    let answer = search(file.as_bytes(), json!({"skip": 10, "limit": 3}))?;
    assert_eq!(messages(&answer), ["line 489", "line 488", "line 487"]);
    assert_eq!(answer["matching"], 500);
    let answer = search(
        file.as_bytes(),
        json!({"order": "oldest", "skip": 498, "limit": 10}),
    )?;
    assert_eq!(messages(&answer), ["line 498", "line 499"]);
    Ok(())
}

#[test]
fn many_kinds_of_lines_are_understood() -> PackResult<()> {
    for (line, time, level, message) in [
        ("2027-01-01T00:00:05Z ERROR no space", "2027-01-01T00:00:05Z", "error", "no space"),
        ("2027-01-01T09:00:05.25+09:00 [WARN] low", "2027-01-01T00:00:05.250Z", "warn", "low"),
        ("2027/01/01 09:00:05 INFO go", "2027-01-01T00:00:05Z", "info", "go"),
        ("Jan  1 09:00:05 host sshd[17]: Accepted key", "2027-01-01T00:00:05Z", "unknown", "Accepted key"),
        ("<11>1 2027-01-01T00:00:05Z host app 17 - - it broke", "2027-01-01T00:00:05Z", "error", "it broke"),
        ("{\"ts\":1798761605.5,\"level\":\"warning\",\"message\":\"m\"}", "2027-01-01T00:00:05.500Z", "warn", "m"),
        ("{\"timestamp\":\"2027-01-01T00:00:05Z\",\"severity\":\"CRITICAL\",\"msg\":\"m\"}", "2027-01-01T00:00:05Z", "fatal", "m"),
        ("{\"time\":1798761605000,\"level\":50,\"msg\":\"pino\"}", "2027-01-01T00:00:05Z", "error", "pino"),
        ("{\"log\":\"2027-01-01T00:00:05Z ERROR inside\\n\",\"stream\":\"stderr\",\"time\":\"2027-01-01T00:00:06Z\"}", "2027-01-01T00:00:05Z", "error", "inside"),
        ("ts=2027-01-01T00:00:05Z level=error msg=\"two words\" n=1", "2027-01-01T00:00:05Z", "error", "two words"),
        ("127.0.0.1 - - [01/Jan/2027:09:00:05 +0900] \"GET /a HTTP/1.1\" 500 12", "2027-01-01T00:00:05Z", "error", ""),
    ] {
        let answer = search(line.as_bytes(), json!({}))?;
        let row = &answer["items"][0];
        assert_eq!(answer["records"], 1, "{line}");
        assert_eq!(row["time"], time, "{line}: {row}");
        assert_eq!(row["level"], level, "{line}: {row}");
        let shown = row["message"].as_str().unwrap_or_default();
        assert!(shown.contains(message), "{line}: {row}");
    }
    Ok(())
}

#[test]
fn files_come_in_many_encodings() -> PackResult<()> {
    let line = "2027-01-01T00:00:05Z ERROR 결제가 실패했습니다: 주문 17\n";
    let (korean, _, _) = encoding_rs::EUC_KR.encode(line);
    let wide: Vec<u8> = [0xFF, 0xFE]
        .into_iter()
        .chain(line.encode_utf16().flat_map(u16::to_le_bytes))
        .collect();
    let mut packed = GzEncoder::new(Vec::new(), flate2::Compression::default());
    packed.write_all(line.as_bytes()).map_err(problem)?;
    let packed = packed.finish().map_err(problem)?;
    let marked = [b"\xEF\xBB\xBF", line.as_bytes()].concat();
    let twice = [packed.clone(), packed.clone()].concat();
    for (name, bytes, records) in [
        ("utf-8", line.as_bytes(), 1),
        ("cp949", &korean, 1),
        ("utf-16", &wide, 1),
        ("gzip", &packed, 1),
        ("a mark in front", &marked, 1),
        ("two gzip parts", &twice, 2),
    ] {
        let answer = search(bytes, json!({}))?;
        assert_eq!(answer["records"], records, "{name}");
        assert_eq!(answer["items"][0]["level"], "error", "{name}");
        let message = answer["items"][0]["message"].as_str().unwrap_or_default();
        assert!(
            message.ends_with("결제가 실패했습니다: 주문 17"),
            "{name}: {message}"
        );
    }
    Ok(())
}

#[test]
fn damaged_files_are_read_as_far_as_they_go() -> PackResult<()> {
    let line = "2027-01-01T00:00:05Z INFO all is well, number 17\n".repeat(20_000);
    let mut packed = GzEncoder::new(Vec::new(), flate2::Compression::default());
    packed.write_all(line.as_bytes()).map_err(problem)?;
    let packed = packed.finish().map_err(problem)?;
    let answer = search(&packed[..packed.len() / 2], json!({}))?;
    assert_eq!(answer["sources"][0]["cut_off"], true);
    assert!(
        answer["records"].as_u64() > Some(1_000),
        "{}",
        answer["records"]
    );

    let mixed = "{\"level\":\"info\",\"msg\":\"a\"}\n{\"level\":\"info\",\"msg\n{\"level\":\"info\",\"msg\":\"b\"}\n";
    let answer = search(mixed.as_bytes(), json!({}))?;
    let shown = answer.to_string();
    assert!(
        shown.contains("\"a\"") && shown.contains("\"b\""),
        "{shown}"
    );
    assert_eq!(len(&search(b"", json!({}))?["items"]), 0);
    Ok(())
}

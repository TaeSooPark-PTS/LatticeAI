//! No secret comes out of any action, wherever it stands in the files.

use lattice_pack_sdk::PackResult;
use serde_json::{json, Value};

use crate::support::{inline, run, span, spans, text, START};

const ACTIONS: [&str; 6] = ["traces", "waterfall", "errors", "metrics", "logs", "export"];

/// Secrets, put together here so that no scanner takes them for real ones. The second part is
/// what must not come out.
fn secrets() -> Vec<(String, String)> {
    let run = "a8Kd03LmQz71XwPv5RtY9uBn2EcH6gJs4FoT";
    let whole = |parts: &[&str]| {
        let secret = parts.concat();
        (secret.clone(), secret)
    };
    let within = |before: &str, secret: &str, after: &str| {
        (format!("{before}{secret}{after}"), secret.to_string())
    };
    vec![
        whole(&["gh", "p_", &run[..36]]),
        whole(&["github", "_pat_", run, "_", run]),
        whole(&["gl", "pat-", &run[..20]]),
        whole(&["AK", "IA", "Z7Q2M4X8K1B5N3T6"]),
        whole(&["xo", "xb-", "123456789012-", &run[..24]]),
        whole(&["sk", "_live_", &run[..24]]),
        whole(&["sk", "-proj-", run]),
        whole(&["sk", "-ant-api03-", run]),
        whole(&["AI", "za", &run[..35]]),
        whole(&["np", "m_", run]),
        whole(&["h", "f_", &run[..34]]),
        whole(&["S", "G.", &run[..22], ".", run]),
        whole(&[
            "ey",
            "JhbGciOiJIUzI1NiJ9.",
            "ey",
            "JzdWIiOiIxMjM0NTY3ODkwIn0.",
            run,
        ]),
        whole(&["12345678", "90:", &run[..35]]),
        whole(&["900101-", "1234567"]),
        whole(&["4111 1111", " 1111 1111"]),
        whole(&["5500-0000-", "0000-0004"]),
        whole(&["37828224", "6310005"]),
        whole(&[
            "-----BEGIN RSA ",
            "PRIVATE KEY-----\\nMIIEow",
            run,
            "\\n-----END RSA PRIVATE KEY-----",
        ]),
        within("password=", "hunter2xyz", " next"),
        within("DB_PASSWORD: ", "hunter2xyz", ""),
        within("passwd = '", "hunter2 xyz", "' next"),
        within("api_key=", "hunter2xyz", "&page=1"),
        within("Authorization: Bearer ", "hunter2xyz", ""),
        within("Authorization: Basic ", "dXNlcjpodW50ZXIyeHl6", ""),
        within("Cookie: theme=dark; sid=", "hunter2xyz", ""),
        within("postgres://app:", "hunter2xyz", "@db:5432/shop"),
        within("https://a.example/f?X-Amz-Signature=", "hunter2xyz", "&b=1"),
        within("curl -u me --password ", "hunter2xyz", " https://a.example"),
        within("비밀번호: ", "hunter2xyz", ""),
        within("client_secret=", "hunter2xyz", ""),
        within("AccountKey=", "hunter2xyz==", ";EndpointSuffix=core"),
        whole(&["session ", run]),
    ]
}

/// The same text in every place that a file has.
fn carriers(secret: &str) -> Vec<(&'static str, String)> {
    let quoted = json!(secret).to_string();
    let event = json!({
        "name": secret, "timeUnixNano": START.to_string(),
        "attributes": [text("exception.type", secret), text("exception.message", secret),
            text("exception.stacktrace", &format!("E: {secret}\n  File \"/a/{secret}.py\", line 3, in f\n"))],
    });
    let more = json!({
        "attributes": [text("http.url", secret), text(secret, "x"),
            {"key": "list", "value": {"arrayValue": {"values": [{"stringValue": secret}]}}},
            {"key": "more", "value": {"arrayValue": {"values": [{"stringValue": format!("--{secret}")}, {"stringValue": secret}]}}},
            {"key": "map", "value": {"kvlistValue": {"values": [text("inner", secret)]}}}],
        "events": [event],
        "links": [{"traceId": format!("{:032x}", 1), "spanId": format!("{:016x}", 1), "attributes": [text("l", secret)]}],
        "status": {"code": 2, "message": secret},
        "traceState": format!("v={secret}"),
    });
    let point = json!({"asInt": "4", "timeUnixNano": START.to_string(), "attributes": [text("label", secret)],
        "exemplars": [{"asInt": "4", "timeUnixNano": START.to_string(), "filteredAttributes": [text("e", secret)]}]});
    let origin =
        json!({"attributes": [text("service.name", secret), text("process.command_line", secret)]});
    let scope = json!({"name": secret, "version": secret, "attributes": [text("s", secret)]});
    vec![
        ("a line of text", format!("2027-01-01T00:00:00Z ERROR it says {secret}\n")),
        ("a line without a level", format!("{secret}\n")),
        ("a stack trace", format!("2027-01-01T00:00:00Z ERROR x\nValueError: {secret}\n    at f (/a/b.js:3:4)\n")),
        ("a JSON line", format!("{{\"level\":\"error\",\"msg\":{quoted},\"n\":{{\"deep\":[{quoted}]}}}}\n")),
        ("JSON inside of JSON", json!({"level": "error", "msg": json!({"inner": secret}).to_string()}).to_string() + "\n"),
        ("pairs", format!("level=error msg={quoted} other={quoted}\n")),
        ("a span", spans(secret, &[span(1, 1, 0, secret, (0, 5), more)])),
        ("a log record", json!({"resourceLogs": [{"resource": origin, "scopeLogs": [{"scope": scope, "logRecords": [
            {"timeUnixNano": START.to_string(), "severityNumber": 17, "severityText": secret, "eventName": secret,
             "body": {"kvlistValue": {"values": [text("said", secret), {"key": "all", "value": {"arrayValue": {"values": [{"stringValue": secret}]}}}]}},
             "attributes": [text("a", secret)]}]}]}]}).to_string() + "\n"),
        ("a metric", json!({"resourceMetrics": [{"resource": origin, "scopeMetrics": [{"scope": scope, "metrics": [
            {"name": secret, "description": secret, "unit": secret, "gauge": {"dataPoints": [point]}}]}]}]}).to_string() + "\n"),
    ]
}

/// Everything that an action gives back, as text.
fn shown(file: &str, action: &str) -> PackResult<String> {
    let input = match action {
        "logs" => json!({"facets": ["a", "service.name", "msg"]}),
        _ => json!({}),
    };
    let outcome = match run(&[("a.log", file.as_bytes())], action, input) {
        Ok(outcome) => outcome,
        // WHY: a file without spans has no waterfall, and the message is shown too.
        Err(error) => return Ok(format!("{error:?}")),
    };
    let mut all = outcome.output.to_string();
    for place in 0..outcome.files.len() {
        all.push_str(&inline(&outcome, place)?);
    }
    Ok(all)
}

#[test]
fn no_secret_comes_out_of_any_action() -> PackResult<()> {
    let mut leaks = Vec::new();
    let mut runs = 0;
    for (secret, hidden) in secrets() {
        for (carrier, file) in carriers(&secret) {
            for action in ACTIONS {
                runs += 1;
                let answer = shown(&file, action)?;
                let inside_json = json!(hidden).to_string();
                let inside_json = inside_json.trim_matches('"');
                if answer.contains(&hidden) || answer.contains(inside_json) {
                    leaks.push(format!("{action}, {carrier}: {secret}"));
                }
            }
        }
    }
    assert!(
        leaks.is_empty(),
        "{} of {runs}:\n{}",
        leaks.len(),
        leaks.join("\n")
    );
    assert!(runs > 1_700);
    Ok(())
}

#[test]
fn what_is_not_secret_stays() -> PackResult<()> {
    let mut changed = Vec::new();
    for harmless in [
        "GET /api/v1/orders/550e8400-e29b-41d4-a716-446655440000 took 12 ms",
        "commit 9fceb02d0ae598e95dc970b74767f19372d61af8 was built",
        "sha256:e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855",
        "trace 4bf92f3577b34da6a3ce929d0e0e4736 span 00f067aa0ba902b7",
        "max_tokens=4096 input_tokens=17 token_type=bearer",
        "com.example.shop.checkout.PaymentProcessingServiceImpl.processPayment(PaymentProcessingServiceImpl.java:42)",
        "/usr/local/lib/python3.12/site-packages/opentelemetry/sdk/trace/export/__init__.py",
        "keyboard interrupt, primary_key=17 foreign_key=orders_id",
        "order 1234567890123456 at 1798761600000000000",
        "phone 02-1234-5678, version 16.1.0-rc.3+build.20261224",
        "https://shop.example/items?page=2&sort=price",
        "author=kim secretary=lee monkey=1",
        "결제 암호화 모듈이 시작되었습니다",
        "password must have 8 letters",
        "ERR_CONNECTION_REFUSED_BY_THE_OTHER_SIDE_OF_THE_LINE",
        "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0",
        "arn:aws:lambda:ap-northeast-2:123456789012:function:orders-processing-prod",
        "feature-flags/checkout-v2/enable-new-payment-flow-for-everyone",
    ] {
        let file = json!({"level": "info", "msg": harmless}).to_string();
        let answer = run(&[("a.log", file.as_bytes())], "logs", json!({}))?.output;
        if answer["items"][0]["message"] != harmless || answer["masked"] != json!([]) {
            changed.push(format!("{harmless}\n  {}", answer["items"][0]["message"]));
        }
    }
    assert!(changed.is_empty(), "{}", changed.join("\n"));
    Ok(())
}

#[test]
fn a_search_for_a_secret_finds_nothing() -> PackResult<()> {
    let file = b"2027-01-01T00:00:00Z ERROR password=hunter2xyz\n";
    let answer = run(&[("a.log", file)], "logs", json!({"text": "hunter2"}))?.output;
    assert_eq!(answer["matching"], 0);
    assert_eq!(answer["masked"], json!([{"kind": "named", "count": 1}]));
    assert_eq!(answer["items"], Value::Array(Vec::new()));
    Ok(())
}

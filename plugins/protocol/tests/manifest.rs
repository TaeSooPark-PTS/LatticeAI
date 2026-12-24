//! The manifest reader and the JSON Schema file agree, and every rule refuses what it should.

use lattice_plugin_protocol::manifest::{host_matches, Approval, Manifest};
use lattice_plugin_protocol::schema::{check_schema, validate};
use lattice_plugin_protocol::PACK_SCHEMA;
use serde_json::{json, Value};

type TestResult = Result<(), Box<dyn std::error::Error>>;

fn text(en: &str) -> Value {
    json!({"en": en, "ko": "이름"})
}

fn wasm() -> Value {
    json!({
        "schema": "lattice.pack.v1",
        "id": "sheet-formula",
        "version": "1.0.0",
        "kind": "wasm",
        "protocol": {"major": 3, "minor": 0},
        "name": text("Formula"),
        "description": text("Checks formulas."),
        "license": "MIT",
        "capabilities": {
            "graph": true,
            "documents": ["tables"],
            "http": {"methods": ["GET"], "hosts": ["api.example.com", "*.example.org"]},
            "store": {"durability": "authoritative", "max_mib": 8, "encrypted": true},
            "model": true
        },
        "actions": [{
            "name": "check",
            "title": text("Check"),
            "description": text("Checks a sheet."),
            "input": {"type": "object", "properties": {"range": {"type": "string"}}, "required": ["range"], "additionalProperties": false},
            "output": {"type": "object"},
            "inputs": [{"slot": "sheet", "media_types": ["text/csv", "image/*"], "required": true}],
            "effects": []
        }]
    })
}

fn native() -> Value {
    let mut manifest = wasm();
    manifest["kind"] = json!("native");
    manifest["pool"] = json!("data");
    manifest["capabilities"]["native"] = json!({
        "devices": ["serial"], "loopback": true, "streams": ["mqtt", "web_socket"],
        "child_processes": ["python3"], "gpu": false, "inference": ["silero-vad"]
    });
    manifest["effects"] =
        json!([{"kind": "device.open", "grade": "a4", "title": text("Open a serial port")}]);
    manifest["actions"][0]["effects"] = json!(["device.open"]);
    manifest
}

fn parse(value: &Value) -> Result<Manifest, String> {
    let bytes = serde_json::to_vec(value).map_err(|error| error.to_string())?;
    Manifest::parse(&bytes).map_err(|error| error.to_string())
}

fn edited(mut base: Value, pointer: &str, value: Value) -> Value {
    let (parent, key) = pointer.rsplit_once('/').unwrap_or(("", pointer));
    if let Some(map) = base.pointer_mut(parent).and_then(Value::as_object_mut) {
        map.insert(key.to_string(), value);
    }
    base
}

#[test]
fn good_manifests_pass_both_checks() -> TestResult {
    let schema: Value = serde_json::from_str(PACK_SCHEMA)?;
    check_schema(&schema)?;
    for manifest in [wasm(), native()] {
        validate(&schema, &manifest)?;
        let read = parse(&manifest)?;
        let written = serde_json::to_value(&read)?;
        validate(&schema, &written)?;
        assert_eq!(parse(&written)?, read);
    }
    Ok(())
}

#[test]
fn shape_errors_fail_both_checks() -> TestResult {
    let schema: Value = serde_json::from_str(PACK_SCHEMA)?;
    for (pointer, value) in [
        ("/schema", json!("lattice.pack.v2")),
        ("/kind", json!("python")),
        ("/surprise", json!(1)),
        ("/protocol", json!({"major": 2, "minor": 0})),
        ("/capabilities/filesystem", json!(true)),
        (
            "/capabilities/http",
            json!({"methods": ["CONNECT"], "hosts": ["a.example"]}),
        ),
        (
            "/capabilities/store",
            json!({"durability": "forever", "max_mib": 1}),
        ),
        ("/actions", json!([])),
        ("/limits", json!({"memory_mib": 0})),
        (
            "/effects",
            json!([{"kind": "a.b", "grade": "a5", "title": text("x")}]),
        ),
        ("/name", json!({"en": "Only English"})),
        ("/pool", json!("gpu")),
    ] {
        let manifest = edited(wasm(), pointer, value);
        assert!(validate(&schema, &manifest).is_err(), "schema: {pointer}");
        assert!(parse(&manifest).is_err(), "reader: {pointer}");
    }
    Ok(())
}

#[test]
fn rules_beyond_the_shape_are_enforced() {
    let a4 = |kind: &str| json!([{"kind": kind, "grade": "a4", "title": text("x")}]);
    for (base, pointer, value, expected) in [
        (wasm(), "/id", json!("Sheet"), "/id"),
        (wasm(), "/id", json!("a--b"), "/id"),
        (wasm(), "/id", json!("../x"), "/id"),
        (wasm(), "/version", json!("01.0.0"), "/version"),
        (wasm(), "/version", json!("1.0"), "/version"),
        (
            wasm(),
            "/protocol",
            json!({"major": 3, "minor": 9}),
            "/protocol",
        ),
        (wasm(), "/pool", json!("data"), "/pool"),
        (
            wasm(),
            "/capabilities",
            json!({"native": {}}),
            "/capabilities/native",
        ),
        (
            wasm(),
            "/limits",
            json!({"memory_mib": 512}),
            "/limits/memory_mib",
        ),
        (
            wasm(),
            "/limits",
            json!({"timeout_ms": 60_001}),
            "/limits/timeout_ms",
        ),
        (
            wasm(),
            "/capabilities/http/hosts",
            json!([]),
            "/capabilities/http/hosts",
        ),
        (
            wasm(),
            "/capabilities/http/hosts",
            json!(["*"]),
            "/capabilities/http/hosts",
        ),
        (
            wasm(),
            "/capabilities/http/hosts",
            json!(["127.0.0.1"]),
            "/capabilities/http/hosts",
        ),
        (
            wasm(),
            "/capabilities/http/hosts",
            json!(["a.example/x"]),
            "/capabilities/http/hosts",
        ),
        (
            wasm(),
            "/capabilities/http/methods",
            json!(["POST"]),
            "/capabilities/http/methods",
        ),
        (wasm(), "/effects", a4("mail.send"), "/effects/0"),
        (
            wasm(),
            "/actions/0/effects",
            json!(["mail.send"]),
            "/actions/0/effects",
        ),
        (
            wasm(),
            "/actions/0/input",
            json!({"type": "string"}),
            "/actions/0/input/type",
        ),
        (
            wasm(),
            "/actions/0/output",
            json!({"pattern": "x"}),
            "/actions/0/output/pattern",
        ),
        (
            wasm(),
            "/actions/0/inputs",
            json!([{"slot": "a", "media_types": ["csv"]}]),
            "/actions/0/inputs/0/media_types",
        ),
        (native(), "/pool", Value::Null, "/pool"),
        (
            native(),
            "/capabilities/native/child_processes",
            json!(["/bin/sh"]),
            "/capabilities/native/child_processes",
        ),
        (
            edited(native(), "/actions/0/effects", json!([])),
            "/effects",
            json!([]),
            "/capabilities/native/devices",
        ),
    ] {
        let failure = parse(&edited(base, pointer, value.clone())).err();
        let failure = failure.unwrap_or_else(|| format!("{pointer} = {value} was accepted"));
        assert!(
            failure.starts_with(&format!("{expected}: ")),
            "{pointer} = {value}: {failure}"
        );
    }
}

#[test]
fn writing_methods_need_a_confirmed_effect() -> TestResult {
    let mut manifest = edited(wasm(), "/capabilities/http/methods", json!(["GET", "PUT"]));
    manifest["actions"][0]["effects"] = json!(["http.send"]);
    manifest["effects"] = json!([{"kind": "http.send", "grade": "a3", "title": text("x")}]);
    assert!(parse(&manifest).is_err());
    manifest["effects"][0]["grade"] = json!("a4");
    parse(&manifest)?;
    Ok(())
}

#[test]
fn approval_follows_from_what_is_declared() -> TestResult {
    let grade = |value: &Value| -> Result<Approval, String> {
        let manifest = parse(value)?;
        let action = manifest.action("check").ok_or("no action")?;
        Ok(manifest.approval(action))
    };
    assert_eq!(grade(&wasm())?, Approval::A2);
    assert_eq!(grade(&native())?, Approval::A4);
    assert_eq!(
        grade(&edited(wasm(), "/capabilities", json!({"graph": true})))?,
        Approval::A1
    );
    assert_eq!(
        grade(&edited(wasm(), "/capabilities", json!({})))?,
        Approval::A0
    );
    Ok(())
}

#[test]
fn calls_are_checked_before_they_start() -> TestResult {
    let manifest = parse(&wasm())?;
    let input = json!({"range": "A1:B2"});
    let csv = ("sheet", "text/csv; charset=utf-8");
    manifest.check_call("check", &input, [csv])?;
    manifest.check_call("check", &input, [("sheet", "image/png")])?;
    for (action, input, files, expected) in [
        ("other", input.clone(), vec![csv], "/action"),
        ("check", json!({}), vec![csv], "/input/range"),
        ("check", json!([]), vec![csv], "/input"),
        ("check", input.clone(), vec![], "/inputs/sheet"),
        ("check", input.clone(), vec![csv, csv], "/inputs/sheet"),
        (
            "check",
            input.clone(),
            vec![("other", "text/csv")],
            "/inputs",
        ),
        (
            "check",
            input,
            vec![("sheet", "text/html")],
            "/inputs/sheet",
        ),
    ] {
        let failure = manifest.check_call(action, &input, files).err();
        assert_eq!(failure.map(|error| error.path).as_deref(), Some(expected));
    }
    Ok(())
}

#[test]
fn host_patterns_cover_subdomains_only() {
    assert!(host_matches("api.example.com", "API.example.com."));
    assert!(!host_matches("api.example.com", "xapi.example.com"));
    assert!(host_matches("*.example.org", "a.b.example.org"));
    assert!(!host_matches("*.example.org", "example.org"));
    assert!(!host_matches("*.example.org", "evilexample.org"));
    assert!(!host_matches("*.example.org", ".example.org"));
}

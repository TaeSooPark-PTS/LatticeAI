//! The copied contract must stay the one that packs are built against.

use std::collections::BTreeMap;
use std::path::Path;

use serde_json::Value;

#[test]
fn the_contract_is_the_one_of_the_plugins_workspace() -> std::io::Result<()> {
    let here = Path::new(env!("CARGO_MANIFEST_DIR"));
    let source = here.join("../../plugins/protocol");
    if !source.exists() {
        return Ok(());
    }
    for file in [
        "src/types.rs",
        "src/host.rs",
        "src/manifest.rs",
        "src/schema.rs",
        "src/wire.rs",
        "wit/plugin.wit",
        "schema/pack.schema.json",
    ] {
        assert!(
            std::fs::read(source.join(file))? == std::fs::read(here.join(file))?,
            "copy plugins/protocol/{file} to rust/lattice-plugin-api"
        );
    }
    Ok(())
}

/// Everything a schema of an earlier minor version accepts must still be accepted.
fn assert_accepts_as_much(old: &Value, new: &Value, at: &str) {
    match (old, new) {
        (Value::Object(old), Value::Object(new)) => {
            let names = at.ends_with("/properties") || at.ends_with("/$defs");
            for (key, before) in old {
                let here = format!("{at}/{key}");
                let now = new.get(key);
                match if names { "" } else { key.as_str() } {
                    "description" | "$id" | "$schema" => {}
                    "required" => {
                        let known = before.as_array().expect(&here);
                        let now = now.and_then(Value::as_array).cloned().unwrap_or_default();
                        assert!(now.iter().all(|name| known.contains(name)), "{here} grew");
                    }
                    "enum" => {
                        let now = now.and_then(Value::as_array).expect(&here);
                        let known = before.as_array().expect(&here);
                        assert!(
                            known.iter().all(|value| now.contains(value)),
                            "{here} shrank"
                        );
                    }
                    limit if limit.starts_with("max") => {
                        let now = now.map_or(f64::INFINITY, |now| now.as_f64().expect(&here));
                        assert!(now >= before.as_f64().expect(&here), "{here} is tighter");
                    }
                    limit if limit.starts_with("min") => {
                        let now = now.map_or(0.0, |now| now.as_f64().expect(&here));
                        assert!(now <= before.as_f64().expect(&here), "{here} is tighter");
                    }
                    _ => {
                        let now = now.unwrap_or_else(|| panic!("{here} is gone"));
                        assert_accepts_as_much(before, now, &here);
                    }
                }
            }
            if names {
                return;
            }
            for limit in [
                "required",
                "enum",
                "pattern",
                "minLength",
                "maxLength",
                "maxItems",
            ] {
                let added = new.contains_key(limit) && !old.contains_key(limit);
                assert!(!added, "{at} has a new {limit}");
            }
        }
        (Value::Array(old), Value::Array(new)) if at.ends_with("Of") => {
            assert!(new.len() >= old.len(), "{at} lost a case");
            for (index, (old, new)) in old.iter().zip(new).enumerate() {
                assert_accepts_as_much(old, new, &format!("{at}/{index}"));
            }
        }
        _ => assert!(old == new, "{at} was {old} and is {new}"),
    }
}

/// The types and the functions of a WIT file, each under the interface that holds it.
fn declarations(text: &str) -> BTreeMap<String, String> {
    let mut found = BTreeMap::new();
    let mut outer = String::new();
    let mut body: Option<(String, String)> = None;
    for line in text.lines().map(str::trim) {
        if line.is_empty() || line.starts_with("//") {
            continue;
        }
        if let Some((name, mut lines)) = body.take() {
            if line == "}" {
                found.insert(name, lines);
            } else {
                lines.push_str(line);
                body = Some((name, lines));
            }
        } else if let Some(name) = line.strip_suffix(" {") {
            let kind = name.split(' ').next().unwrap_or_default();
            if ["record", "enum", "variant", "flags"].contains(&kind) {
                body = Some((format!("{outer}: {name}"), String::new()));
            } else {
                outer = format!("{outer}/{name}");
            }
        } else if line == "}" {
            outer.truncate(outer.rfind('/').unwrap_or_default());
        } else {
            found.insert(format!("{outer}: {line}"), String::new());
        }
    }
    found
}

#[test]
fn a_pack_built_for_the_released_interface_still_finds_all_of_it() {
    let released = declarations(include_str!("released/plugin-3.0.wit"));
    let current = declarations(include_str!("../wit/plugin.wit"));
    assert!(released.len() > 50, "{}", released.len());
    for (name, body) in &released {
        if name.starts_with(": package ") {
            continue;
        }
        assert_eq!(current.get(name), Some(body), "{name} changed");
    }
}

#[test]
fn a_manifest_that_the_released_schema_accepts_is_still_accepted() {
    let read = |text: &str| -> Value { serde_json::from_str(text).expect("a schema") };
    let released = read(include_str!("released/pack-3.0.schema.json"));
    let current = read(include_str!("../schema/pack.schema.json"));
    assert_accepts_as_much(&released, &current, "");
}

#[test]
fn a_change_that_breaks_packs_is_found() {
    let released = include_str!("released/plugin-3.0.wit");
    let changed = released.replacen("width: f64,", "width: f32,", 1);
    assert_ne!(declarations(released), declarations(&changed));
    let old: Value = serde_json::json!({"properties": {"a": {"maxLength": 4}}, "required": []});
    for new in [
        serde_json::json!({"properties": {"a": {"maxLength": 3}}, "required": []}),
        serde_json::json!({"properties": {"a": {"maxLength": 4}}, "required": ["a"]}),
        serde_json::json!({"properties": {"a": {"maxLength": 4, "pattern": "x"}}, "required": []}),
        serde_json::json!({"properties": {}, "required": []}),
    ] {
        let check = || assert_accepts_as_much(&old, &new, "");
        assert!(std::panic::catch_unwind(check).is_err(), "{new}");
    }
    let wider = serde_json::json!({"properties": {"a": {}, "b": {"minLength": 1}}});
    assert_accepts_as_much(&old, &wider, "");
}

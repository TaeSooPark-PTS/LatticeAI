use serde_json::{Map, Value};

pub fn now_iso() -> String {
    crate::pytime::now_iso()
}

pub fn iso_seconds_for(secs: i64) -> String {
    crate::pytime::iso_seconds_for(secs)
}

pub fn py_dumps(value: &Value, sort_keys: bool) -> String {
    let mut out = String::new();
    write_value(&mut out, value, sort_keys);
    out
}

fn write_value(out: &mut String, value: &Value, sort_keys: bool) {
    match value {
        Value::Null => out.push_str("null"),
        Value::Bool(true) => out.push_str("true"),
        Value::Bool(false) => out.push_str("false"),
        Value::Number(number) => out.push_str(&number.to_string()),
        Value::String(text) => write_py_string(out, text),
        Value::Array(items) => {
            out.push('[');
            for (index, item) in items.iter().enumerate() {
                if index > 0 {
                    out.push_str(", ");
                }
                write_value(out, item, sort_keys);
            }
            out.push(']');
        }
        Value::Object(map) => {
            out.push('{');
            let mut entries: Vec<_> = map.iter().collect();
            if sort_keys {
                entries.sort_by(|left, right| left.0.cmp(right.0));
            }
            for (index, (key, item)) in entries.iter().enumerate() {
                if index > 0 {
                    out.push_str(", ");
                }
                write_py_string(out, key);
                out.push_str(": ");
                write_value(out, item, sort_keys);
            }
            out.push('}');
        }
    }
}

fn write_py_string(out: &mut String, text: &str) {
    out.push('"');
    for ch in text.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
}

pub fn json_hash(value: &Value) -> String {
    let payload = py_dumps(value, true);
    crate::runtime::sha256_text(&payload)
}

pub fn json_hash_prefix(value: &Value, n: usize) -> String {
    json_hash(value).chars().take(n).collect()
}

pub fn safe_slug(raw: &str) -> String {
    let replaced: String = raw
        .trim()
        .chars()
        .map(|ch| {
            if ch.is_alphanumeric() || matches!(ch, '-' | '_' | '.') {
                ch
            } else {
                '-'
            }
        })
        .collect();
    let joined = replaced
        .split('-')
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join("-");
    let value = if joined.is_empty() { "item" } else { &joined };
    value.chars().take(96).collect()
}

pub fn deep_merge(default: &Value, loaded: Option<&Value>) -> Value {
    match (default, loaded) {
        (Value::Object(base), Some(Value::Object(over))) => {
            let mut merged = Map::new();
            for (key, value) in base {
                merged.insert(key.clone(), deep_merge(value, over.get(key)));
            }
            for (key, value) in over {
                if !merged.contains_key(key) {
                    merged.insert(key.clone(), value.clone());
                }
            }
            Value::Object(merged)
        }
        (_, None) | (_, Some(Value::Null)) => default.clone(),
        (_, Some(other)) => other.clone(),
    }
}

/// Applies the same defaults as deep_merge while moving stored arrays and strings intact.
pub fn merge_owned(mut defaults: Value, loaded: Value) -> Value {
    if loaded.is_null() {
        return defaults;
    }
    let Value::Object(base) = &mut defaults else {
        return loaded;
    };
    let Value::Object(over) = loaded else {
        return loaded;
    };
    for (key, value) in over {
        if let Some(previous) = base.get_mut(&key) {
            *previous = merge_owned(previous.take(), value);
        } else {
            base.insert(key, value);
        }
    }
    defaults
}

#[test]
fn owned_merge_keeps_payload_storage_and_the_same_default_order() {
    let defaults = serde_json::json!({"missing":3,"nested":{"x":true,"y":[1]},"review_items":[]});
    let input = serde_json::json!({"nested":{"extra":null,"x":null},"review_items":["abc".repeat(300)],"other":false});
    let expected = deep_merge(&defaults, Some(&input));
    let storage = input["review_items"][0].as_str().unwrap().as_ptr();
    let merged = merge_owned(defaults, input);
    assert_eq!(expected.to_string(), merged.to_string());
    assert_eq!(
        merged["review_items"][0].as_str().unwrap().as_ptr(),
        storage
    );
}

pub fn listify(value: Option<&Value>) -> Vec<Value> {
    match value {
        Some(Value::Array(items)) => items.clone(),
        _ => Vec::new(),
    }
}

pub fn listify_ref(value: Option<&Value>) -> &[Value] {
    match value {
        Some(Value::Array(items)) => items.as_slice(),
        _ => &[],
    }
}

pub fn as_str(value: Option<&Value>) -> &str {
    value.and_then(Value::as_str).unwrap_or_default()
}

pub fn or_empty_object(value: Option<&Value>) -> Value {
    match value {
        Some(Value::Object(map)) if !map.is_empty() => Value::Object(map.clone()),
        Some(Value::Object(_)) => Value::Object(Map::new()),
        _ => Value::Object(Map::new()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn the_dump_uses_pythons_default_separators() {
        let value = json!({"b": 1, "a": [1, 2, {"c": "x"}]});
        assert_eq!(
            py_dumps(&value, true),
            "{\"a\": [1, 2, {\"c\": \"x\"}], \"b\": 1}"
        );
    }

    #[test]
    fn non_ascii_survives_and_control_characters_escape() {
        assert_eq!(py_dumps(&json!("결정"), true), "\"결정\"");
        assert_eq!(
            py_dumps(&json!("a\nb\t\"c\""), true),
            "\"a\\nb\\t\\\"c\\\"\""
        );
        assert_eq!(py_dumps(&json!("\u{1}"), true), "\"\\u0001\"");
    }

    #[test]
    fn the_hash_is_stable_and_the_prefix_is_the_id_shape() {
        let value = json!(["decisions", "content", null, "2026-08-14T00:00:00"]);
        let digest = json_hash(&value);
        assert_eq!(digest.len(), 64);
        assert_eq!(json_hash_prefix(&value, 16), digest[..16]);
    }

    #[test]
    fn the_slug_collapses_runs_and_caps_at_96() {
        assert_eq!(safe_slug("org-Fixture Team"), "org-Fixture-Team");
        assert_eq!(safe_slug("  a // b  "), "a-b");
        assert_eq!(safe_slug(""), "item");
        assert_eq!(safe_slug("///"), "item");
        assert_eq!(safe_slug("org-결정"), "org-결정");
        assert_eq!(safe_slug(&"x".repeat(200)).chars().count(), 96);
        assert_eq!(
            safe_slug("keep.dots_and_underscores"),
            "keep.dots_and_underscores"
        );
    }

    #[test]
    fn the_merge_keeps_defaults_and_appends_extras() {
        let default = json!({"a": 1, "nested": {"x": 1, "y": 2}});
        let loaded = json!({"nested": {"y": 9, "z": 3}, "extra": true});
        assert_eq!(
            deep_merge(&default, Some(&loaded)),
            json!({"a": 1, "nested": {"x": 1, "y": 9, "z": 3}, "extra": true})
        );
        assert_eq!(deep_merge(&json!({"a": 1}), None), json!({"a": 1}));
        assert_eq!(deep_merge(&json!(1), Some(&json!(2))), json!(2));
    }

    #[test]
    fn listify_answers_an_empty_list_for_anything_that_is_not_one() {
        assert_eq!(listify(Some(&json!([1, 2]))), vec![json!(1), json!(2)]);
        assert!(listify(Some(&json!({}))).is_empty());
        assert!(listify(None).is_empty());
        assert_eq!(listify_ref(Some(&json!([1]))).len(), 1);
        assert!(listify_ref(None).is_empty());
    }

    #[test]
    fn the_stamp_reads_the_way_isoformat_does() {
        assert_eq!(iso_seconds_for(0), "1970-01-01T00:00:00");
        assert_eq!(iso_seconds_for(1_786_000_000), "2026-08-06T07:06:40");
        let stamp = now_iso();
        assert_eq!(stamp.len(), 19, "{stamp}");
        assert!(crate::pytext::parse_iso(Some(&stamp)).is_some());
    }

    #[test]
    fn helpers_for_the_or_idioms() {
        assert_eq!(as_str(Some(&json!("x"))), "x");
        assert_eq!(as_str(Some(&json!(1))), "");
        assert_eq!(as_str(None), "");
        assert_eq!(or_empty_object(Some(&json!({"a": 1}))), json!({"a": 1}));
        assert_eq!(or_empty_object(Some(&json!(null))), json!({}));
        assert_eq!(or_empty_object(None), json!({}));
        assert_eq!(or_empty_object(Some(&json!({}))), json!({}));
    }
}

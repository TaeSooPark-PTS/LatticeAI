//! The part of JSON Schema that action inputs, outputs and the manifest may use.
//!
//! A keyword outside this part is refused when the manifest is read, so a rule that nobody would
//! check can never look like one that is checked.

use std::collections::BTreeSet;

use serde_json::{Map, Value};

const ANNOTATIONS: &[&str] = &["title", "description", "default", "examples"];
const MAX_DEPTH: usize = 64;

/// Where a value or schema is wrong, and why.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SchemaError {
    /// JSON pointer.
    pub path: String,
    pub message: String,
}

impl SchemaError {
    fn new(path: &str, message: impl Into<String>) -> Self {
        Self {
            path: if path.is_empty() {
                "/".to_string()
            } else {
                path.to_string()
            },
            message: message.into(),
        }
    }
}

impl std::fmt::Display for SchemaError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.path, self.message)
    }
}

impl std::error::Error for SchemaError {}

/// Checks that a schema uses only supported keywords, each with a sensible value.
pub fn check_schema(schema: &Value) -> Result<(), SchemaError> {
    check_node(schema, "", 0)
}

fn check_node(schema: &Value, path: &str, depth: usize) -> Result<(), SchemaError> {
    if depth > MAX_DEPTH {
        return Err(SchemaError::new(path, "the schema is nested too deeply"));
    }
    let map = schema
        .as_object()
        .ok_or_else(|| SchemaError::new(path, "a schema must be an object"))?;
    for (keyword, value) in map {
        let here = format!("{path}/{keyword}");
        let fine = match keyword.as_str() {
            "type" => type_names(value).is_some_and(|names| {
                !names.is_empty() && names.iter().all(|name| is_type_name(name))
            }),
            "properties" => {
                let Some(properties) = value.as_object() else {
                    return Err(SchemaError::new(&here, "must be an object"));
                };
                for (name, child) in properties {
                    check_node(child, &format!("{here}/{}", escape(name)), depth + 1)?;
                }
                true
            }
            "required" => value
                .as_array()
                .is_some_and(|names| names.iter().all(Value::is_string)),
            "additionalProperties" if value.is_object() => {
                check_node(value, &here, depth + 1)?;
                true
            }
            "additionalProperties" => value.is_boolean(),
            "items" => {
                check_node(value, &here, depth + 1)?;
                true
            }
            "oneOf" | "anyOf" => {
                let Some(options) = value.as_array().filter(|options| !options.is_empty()) else {
                    return Err(SchemaError::new(&here, "must be a list of schemas"));
                };
                for (index, option) in options.iter().enumerate() {
                    check_node(option, &format!("{here}/{index}"), depth + 1)?;
                }
                true
            }
            "enum" => value.as_array().is_some_and(|options| !options.is_empty()),
            "const" => true,
            "minimum" | "maximum" | "exclusiveMinimum" | "exclusiveMaximum" => value.is_number(),
            "minLength" | "maxLength" | "minItems" | "maxItems" => value.is_u64(),
            "$schema" | "$id" if depth == 0 => value.is_string(),
            other if ANNOTATIONS.contains(&other) => true,
            _ => {
                return Err(SchemaError::new(&here, "this keyword is not supported"));
            }
        };
        if !fine {
            return Err(SchemaError::new(&here, "has a value of the wrong kind"));
        }
    }
    Ok(())
}

fn type_names(value: &Value) -> Option<Vec<&str>> {
    match value {
        Value::String(name) => Some(vec![name]),
        Value::Array(names) => names.iter().map(Value::as_str).collect(),
        _ => None,
    }
}

fn is_type_name(name: &str) -> bool {
    matches!(
        name,
        "object" | "array" | "string" | "number" | "integer" | "boolean" | "null"
    )
}

fn has_type(value: &Value, name: &str) -> bool {
    match name {
        "object" => value.is_object(),
        "array" => value.is_array(),
        "string" => value.is_string(),
        "number" => value.is_number(),
        "integer" => {
            value.is_i64()
                || value.is_u64()
                || value.as_f64().is_some_and(|number| number.fract() == 0.0)
        }
        "boolean" => value.is_boolean(),
        "null" => value.is_null(),
        _ => false,
    }
}

fn escape(name: &str) -> String {
    name.replace('~', "~0").replace('/', "~1")
}

/// Checks a value against a schema that [`check_schema`] accepted.
pub fn validate(schema: &Value, value: &Value) -> Result<(), SchemaError> {
    validate_node(schema, value, "", 0)
}

fn validate_node(
    schema: &Value,
    value: &Value,
    path: &str,
    depth: usize,
) -> Result<(), SchemaError> {
    if depth > MAX_DEPTH {
        return Err(SchemaError::new(path, "the value is nested too deeply"));
    }
    let Some(rules) = schema.as_object() else {
        return Err(SchemaError::new(path, "the schema is not an object"));
    };
    if let Some(names) = rules.get("type").and_then(type_names) {
        if !names.iter().any(|name| has_type(value, name)) {
            return Err(SchemaError::new(
                path,
                format!("must be of type {}", names.join(" or ")),
            ));
        }
    }
    if let Some(expected) = rules.get("const") {
        if !same(expected, value) {
            return Err(SchemaError::new(path, format!("must be {expected}")));
        }
    }
    if let Some(options) = rules.get("enum").and_then(Value::as_array) {
        if !options.iter().any(|option| same(option, value)) {
            let listed: Vec<String> = options.iter().map(Value::to_string).collect();
            return Err(SchemaError::new(
                path,
                format!("must be one of {}", listed.join(", ")),
            ));
        }
    }
    if let Some(options) = rules.get("anyOf").and_then(Value::as_array) {
        if !options
            .iter()
            .any(|option| validate_node(option, value, path, depth + 1).is_ok())
        {
            return Err(SchemaError::new(path, "matches none of the allowed forms"));
        }
    }
    if let Some(options) = rules.get("oneOf").and_then(Value::as_array) {
        let matching = options
            .iter()
            .filter(|option| validate_node(option, value, path, depth + 1).is_ok())
            .count();
        if matching != 1 {
            return Err(SchemaError::new(
                path,
                format!("must match exactly one of the allowed forms, but matches {matching}"),
            ));
        }
    }
    match value {
        Value::Object(map) => validate_object(rules, map, path, depth),
        Value::Array(items) => validate_array(rules, items, path, depth),
        Value::String(text) => validate_size(
            rules,
            text.chars().count(),
            path,
            ("minLength", "maxLength", "characters"),
        ),
        Value::Number(_) => validate_number(rules, value.as_f64().unwrap_or(f64::NAN), path),
        _ => Ok(()),
    }
}

fn same(left: &Value, right: &Value) -> bool {
    match (left.as_f64(), right.as_f64()) {
        (Some(a), Some(b)) => a == b,
        _ => left == right,
    }
}

fn validate_object(
    rules: &Map<String, Value>,
    map: &Map<String, Value>,
    path: &str,
    depth: usize,
) -> Result<(), SchemaError> {
    for name in rules
        .get("required")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
    {
        if !map.contains_key(name) {
            return Err(SchemaError::new(
                &format!("{path}/{}", escape(name)),
                "is required",
            ));
        }
    }
    let properties = rules.get("properties").and_then(Value::as_object);
    let known: BTreeSet<&str> = properties
        .into_iter()
        .flat_map(|properties| properties.keys().map(String::as_str))
        .collect();
    for (name, child) in map {
        let here = format!("{path}/{}", escape(name));
        if let Some(rule) = properties.and_then(|properties| properties.get(name)) {
            validate_node(rule, child, &here, depth + 1)?;
            continue;
        }
        match rules.get("additionalProperties") {
            Some(Value::Bool(false)) => {
                let mut names: Vec<&str> = known.iter().copied().collect();
                names.truncate(12);
                return Err(SchemaError::new(
                    &here,
                    format!("is not a known field; known fields: {}", names.join(", ")),
                ));
            }
            Some(rule @ Value::Object(_)) => validate_node(rule, child, &here, depth + 1)?,
            _ => {}
        }
    }
    Ok(())
}

fn validate_array(
    rules: &Map<String, Value>,
    items: &[Value],
    path: &str,
    depth: usize,
) -> Result<(), SchemaError> {
    validate_size(rules, items.len(), path, ("minItems", "maxItems", "items"))?;
    if let Some(rule) = rules.get("items") {
        for (index, item) in items.iter().enumerate() {
            validate_node(rule, item, &format!("{path}/{index}"), depth + 1)?;
        }
    }
    Ok(())
}

fn validate_size(
    rules: &Map<String, Value>,
    size: usize,
    path: &str,
    (minimum, maximum, unit): (&str, &str, &str),
) -> Result<(), SchemaError> {
    let bound = |keyword: &str| rules.get(keyword).and_then(Value::as_u64);
    if let Some(least) = bound(minimum).filter(|least| (size as u64) < *least) {
        return Err(SchemaError::new(
            path,
            format!("needs at least {least} {unit}"),
        ));
    }
    if let Some(most) = bound(maximum).filter(|most| (size as u64) > *most) {
        return Err(SchemaError::new(
            path,
            format!("allows at most {most} {unit}"),
        ));
    }
    Ok(())
}

fn validate_number(rules: &Map<String, Value>, number: f64, path: &str) -> Result<(), SchemaError> {
    let bound = |keyword: &str| rules.get(keyword).and_then(Value::as_f64);
    if let Some(least) = bound("minimum").filter(|least| number < *least) {
        return Err(SchemaError::new(path, format!("must be at least {least}")));
    }
    if let Some(most) = bound("maximum").filter(|most| number > *most) {
        return Err(SchemaError::new(path, format!("must be at most {most}")));
    }
    if let Some(limit) = bound("exclusiveMinimum").filter(|limit| number <= *limit) {
        return Err(SchemaError::new(path, format!("must be above {limit}")));
    }
    if let Some(limit) = bound("exclusiveMaximum").filter(|limit| number >= *limit) {
        return Err(SchemaError::new(path, format!("must be below {limit}")));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn failure(schema: &Value, value: &Value) -> String {
        match validate(schema, value) {
            Ok(()) => "accepted".into(),
            Err(error) => error.to_string(),
        }
    }

    #[test]
    fn unsupported_keywords_are_refused() {
        for schema in [
            json!({"type": "string", "pattern": "^a"}),
            json!({"type": "object", "properties": {"a": {"$ref": "#/x"}}}),
            json!({"items": {"format": "date"}}),
            json!({"type": "text"}),
            json!({"type": []}),
            json!({"enum": []}),
            json!({"minLength": -1}),
            json!(true),
        ] {
            assert!(check_schema(&schema).is_err(), "{schema}");
        }
    }

    #[test]
    fn values_are_checked_with_the_place_of_the_problem() {
        let schema = json!({
            "type": "object",
            "properties": {
                "name": {"type": "string", "minLength": 1, "maxLength": 3},
                "rows": {"type": "array", "maxItems": 2, "items": {"type": "integer", "minimum": 0}},
                "mode": {"enum": ["a", "b"]},
                "rate": {"type": ["number", "null"], "exclusiveMinimum": 0, "maximum": 1}
            },
            "required": ["name"],
            "additionalProperties": false
        });
        assert_eq!(check_schema(&schema), Ok(()));
        assert_eq!(
            validate(
                &schema,
                &json!({"name": "가나다", "rows": [0, 2.0], "mode": "a", "rate": null})
            ),
            Ok(())
        );
        assert_eq!(failure(&schema, &json!({})), "/name: is required");
        assert_eq!(
            failure(&schema, &json!({"name": "가나다라"})),
            "/name: allows at most 3 characters"
        );
        assert_eq!(
            failure(&schema, &json!({"name": "a", "rows": [1, -1]})),
            "/rows/1: must be at least 0"
        );
        assert_eq!(
            failure(&schema, &json!({"name": "a", "rows": [1.5]})),
            "/rows/0: must be of type integer"
        );
        assert_eq!(
            failure(&schema, &json!({"name": "a", "rate": 0})),
            "/rate: must be above 0"
        );
        assert_eq!(
            failure(&schema, &json!({"name": "a", "mode": "c"})),
            "/mode: must be one of \"a\", \"b\""
        );
        assert_eq!(
            failure(&schema, &json!({"name": "a", "x/y": 1})),
            "/x~1y: is not a known field; known fields: mode, name, rate, rows"
        );
    }

    #[test]
    fn choices_need_the_right_number_of_matches() {
        let one = json!({"oneOf": [{"type": "integer"}, {"type": "number", "minimum": 5}]});
        assert_eq!(validate(&one, &json!(1)), Ok(()));
        assert_eq!(validate(&one, &json!(5.5)), Ok(()));
        assert!(validate(&one, &json!(6)).is_err());
        let any = json!({"anyOf": [{"type": "integer"}, {"type": "number", "minimum": 5}]});
        assert_eq!(validate(&any, &json!(6)), Ok(()));
        assert!(validate(&any, &json!("6")).is_err());
    }

    #[test]
    fn free_maps_check_every_value() {
        let schema = json!({"type": "object", "additionalProperties": {"type": "number"}});
        assert_eq!(check_schema(&schema), Ok(()));
        assert_eq!(validate(&schema, &json!({"a": 1, "b": 2.5})), Ok(()));
        assert_eq!(
            failure(&schema, &json!({"a": "1"})),
            "/a: must be of type number"
        );
    }
}

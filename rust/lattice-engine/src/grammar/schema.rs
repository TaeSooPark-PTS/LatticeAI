use std::collections::{BTreeMap, BTreeSet, HashMap};

use serde_json::{Map, Value};

use super::gbnf::GrammarError;

const PRIMITIVES: &[(&str, &str, &[&str])] = &[
    ("space", r#"| " " | "\n" [ \t]{0,20}"#, &[]),
    ("boolean", r#"("true" | "false") space"#, &["space"]),
    ("null", r#""null" space"#, &["space"]),
    (
        "char",
        r#"[^"\\\x7F\x00-\x1F] | [\\] (["\\bfnrt] | "u" [0-9a-fA-F]{4})"#,
        &[],
    ),
    ("string", r#""\"" char* "\"" space"#, &["char", "space"]),
    ("integral-part", r#"[0] | [1-9] [0-9]{0,15}"#, &[]),
    ("decimal-part", r#"[0-9]{1,16}"#, &[]),
    (
        "number",
        r#"("-"? integral-part) ("." decimal-part)? ([eE] [-+]? integral-part)? space"#,
        &["integral-part", "decimal-part", "space"],
    ),
    (
        "integer",
        r#"("-"? integral-part) space"#,
        &["integral-part", "space"],
    ),
    (
        "value",
        "object | array | string | number | boolean | null",
        &["object", "array", "string", "number", "boolean", "null"],
    ),
    (
        "object",
        r#""{" space ( string ":" space value ("," space string ":" space value)* )? "}" space"#,
        &["string", "value", "space"],
    ),
    (
        "array",
        r#""[" space ( value ("," space value)* )? "]" space"#,
        &["value", "space"],
    ),
];

pub fn gbnf_literal(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 2);
    out.push('"');
    for c in text.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 || c as u32 == 0x7F => {
                out.push_str(&format!("\\x{:02X}", c as u32));
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn json_literal(value: &Value) -> String {
    gbnf_literal(&serde_json::to_string(value).unwrap_or_default())
}

fn sanitize(name: &str) -> String {
    let cleaned: String = name
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect();
    let trimmed = cleaned.trim_matches('-');
    if trimmed.is_empty() {
        "rule".to_string()
    } else {
        trimmed.to_string()
    }
}

pub fn json_schema_to_gbnf(schema: &Value) -> Result<String, GrammarError> {
    let mut converter = SchemaConverter {
        root: schema,
        rules: BTreeMap::new(),
        refs: HashMap::new(),
    };
    let expr = converter.visit(schema, "root")?;
    if expr != "root" {
        converter.rules.insert("root".to_string(), expr);
    }
    let mut out = String::new();
    if let Some(root) = converter.rules.get("root") {
        out.push_str(&format!("root ::= {root}\n"));
    }
    for (name, body) in &converter.rules {
        if name != "root" {
            out.push_str(&format!("{name} ::= {body}\n"));
        }
    }
    Ok(out)
}

struct SchemaConverter<'a> {
    root: &'a Value,
    rules: BTreeMap<String, String>,
    refs: HashMap<String, String>,
}

impl<'a> SchemaConverter<'a> {
    fn primitive(&mut self, name: &str) -> String {
        if let Some((_, body, deps)) = PRIMITIVES.iter().find(|(n, _, _)| *n == name) {
            if !self.rules.contains_key(name) {
                self.rules.insert(name.to_string(), (*body).to_string());
                for dep in deps.iter() {
                    self.primitive(dep);
                }
            }
        }
        name.to_string()
    }

    fn add_rule(&mut self, name: &str, body: String) -> String {
        let base = sanitize(name);
        let mut candidate = base.clone();
        let mut counter = 1;
        loop {
            match self.rules.get(&candidate) {
                None => {
                    self.rules.insert(candidate.clone(), body);
                    return candidate;
                }
                Some(existing) if existing.is_empty() || *existing == body => {
                    self.rules.insert(candidate.clone(), body);
                    return candidate;
                }
                Some(_) => {
                    candidate = format!("{base}{counter}");
                    counter += 1;
                }
            }
        }
    }

    fn reserve(&mut self, name: &str) -> String {
        let base = sanitize(name);
        let mut candidate = base.clone();
        let mut counter = 1;
        while self.rules.contains_key(&candidate) {
            candidate = format!("{base}{counter}");
            counter += 1;
        }
        self.rules.insert(candidate.clone(), String::new());
        candidate
    }

    fn resolve_pointer(&self, reference: &str) -> Result<&'a Value, GrammarError> {
        let pointer = reference
            .strip_prefix('#')
            .ok_or_else(|| GrammarError(format!("only local $ref is supported: {reference}")))?;
        if pointer.is_empty() {
            return Ok(self.root);
        }
        self.root
            .pointer(pointer)
            .ok_or_else(|| GrammarError(format!("unresolved $ref {reference}")))
    }

    fn visit_ref(&mut self, reference: &str) -> Result<String, GrammarError> {
        if let Some(name) = self.refs.get(reference) {
            return Ok(name.clone());
        }
        let target = self.resolve_pointer(reference)?;
        let hint = reference.rsplit('/').next().unwrap_or("ref");
        let name = self.reserve(&format!("ref-{hint}"));
        self.refs.insert(reference.to_string(), name.clone());
        let expr = self.visit(target, &name)?;
        if expr != name {
            self.rules.insert(name.clone(), expr);
        }
        Ok(name)
    }

    fn visit(&mut self, schema: &Value, name: &str) -> Result<String, GrammarError> {
        let obj = match schema {
            Value::Bool(true) => return Ok(self.primitive("value")),
            Value::Bool(false) => {
                return Err(GrammarError("schema false matches nothing".into()));
            }
            Value::Object(obj) => obj,
            _ => return Err(GrammarError("schema must be an object or boolean".into())),
        };
        if let Some(reference) = obj.get("$ref").and_then(Value::as_str) {
            return self.visit_ref(reference);
        }
        if let Some(value) = obj.get("const") {
            self.primitive("space");
            return Ok(format!("{} space", json_literal(value)));
        }
        if let Some(values) = obj.get("enum").and_then(Value::as_array) {
            if values.is_empty() {
                return Err(GrammarError("enum must not be empty".into()));
            }
            self.primitive("space");
            let alternatives: Vec<String> = values.iter().map(json_literal).collect();
            return Ok(self.add_rule(name, format!("({}) space", alternatives.join(" | "))));
        }
        for key in ["anyOf", "oneOf"] {
            if let Some(options) = obj.get(key).and_then(Value::as_array) {
                return self.alternatives(options, name);
            }
        }
        if let Some(parts) = obj.get("allOf").and_then(Value::as_array) {
            let merged = self.merge_all_of(parts)?;
            return self.visit(&merged, name);
        }
        match obj.get("type") {
            Some(Value::Array(types)) => {
                let options: Vec<Value> = types
                    .iter()
                    .map(|ty| {
                        let mut single = obj.clone();
                        single.insert("type".into(), ty.clone());
                        Value::Object(single)
                    })
                    .collect();
                self.alternatives(&options, name)
            }
            Some(Value::String(ty)) => self.visit_typed(obj, ty, name),
            Some(_) => Err(GrammarError("type must be a string or array".into())),
            None if obj.contains_key("properties") => self.visit_typed(obj, "object", name),
            None if obj.contains_key("items") || obj.contains_key("prefixItems") => {
                self.visit_typed(obj, "array", name)
            }
            None => Ok(self.primitive("value")),
        }
    }

    fn alternatives(&mut self, options: &[Value], name: &str) -> Result<String, GrammarError> {
        if options.is_empty() {
            return Err(GrammarError("anyOf/oneOf must not be empty".into()));
        }
        let mut exprs = Vec::with_capacity(options.len());
        for (index, option) in options.iter().enumerate() {
            exprs.push(format!(
                "({})",
                self.visit(option, &format!("{name}-{index}"))?
            ));
        }
        Ok(self.add_rule(name, exprs.join(" | ")))
    }

    fn merge_all_of(&self, parts: &[Value]) -> Result<Value, GrammarError> {
        let mut properties = Map::new();
        let mut required: BTreeSet<String> = BTreeSet::new();
        for part in parts {
            let part = match part.get("$ref").and_then(Value::as_str) {
                Some(reference) => self.resolve_pointer(reference)?,
                None => part,
            };
            if let Some(props) = part.get("properties").and_then(Value::as_object) {
                for (key, value) in props {
                    properties.insert(key.clone(), value.clone());
                }
            }
            if let Some(req) = part.get("required").and_then(Value::as_array) {
                required.extend(req.iter().filter_map(Value::as_str).map(str::to_string));
            }
        }
        Ok(serde_json::json!({
            "type": "object",
            "properties": properties,
            "required": required.into_iter().collect::<Vec<_>>(),
        }))
    }

    fn visit_typed(
        &mut self,
        obj: &Map<String, Value>,
        ty: &str,
        name: &str,
    ) -> Result<String, GrammarError> {
        match ty {
            "object" => self.visit_object(obj, name),
            "array" => self.visit_array(obj, name),
            "string" => {
                let min = obj.get("minLength").and_then(Value::as_u64);
                let max = obj.get("maxLength").and_then(Value::as_u64);
                if min.is_none() && max.is_none() {
                    return Ok(self.primitive("string"));
                }
                self.primitive("char");
                self.primitive("space");
                let min = min.unwrap_or(0);
                let bounds = match max {
                    Some(max) => format!("{{{min},{max}}}"),
                    None => format!("{{{min},}}"),
                };
                Ok(self.add_rule(name, format!(r#""\"" char{bounds} "\"" space"#)))
            }
            "integer" => {
                let non_negative = obj
                    .get("minimum")
                    .and_then(Value::as_f64)
                    .is_some_and(|min| min >= 0.0)
                    || obj
                        .get("exclusiveMinimum")
                        .and_then(Value::as_f64)
                        .is_some_and(|min| min >= -1.0);
                if non_negative {
                    self.primitive("integral-part");
                    self.primitive("space");
                    return Ok(self.add_rule(name, "integral-part space".to_string()));
                }
                Ok(self.primitive("integer"))
            }
            "number" => Ok(self.primitive("number")),
            "boolean" => Ok(self.primitive("boolean")),
            "null" => Ok(self.primitive("null")),
            other => Err(GrammarError(format!("unsupported schema type {other}"))),
        }
    }

    fn visit_object(
        &mut self,
        obj: &Map<String, Value>,
        name: &str,
    ) -> Result<String, GrammarError> {
        let properties = obj.get("properties").and_then(Value::as_object);
        let additional = obj.get("additionalProperties");
        if properties.is_none_or(Map::is_empty) && additional.is_none() {
            return Ok(self.primitive("object"));
        }
        self.primitive("space");
        let required: BTreeSet<&str> = obj
            .get("required")
            .and_then(Value::as_array)
            .map(|req| req.iter().filter_map(Value::as_str).collect())
            .unwrap_or_default();
        let mut ordered = Vec::new();
        let mut required_kvs = Vec::new();
        let mut optional_kvs = Vec::new();
        for (key, sub) in properties.into_iter().flatten() {
            let value = self.visit(sub, &format!("{name}-{key}"))?;
            let kv = self.add_rule(
                &format!("{name}-{key}-kv"),
                format!(
                    r#"{} space ":" space {value}"#,
                    json_literal(&Value::String(key.clone()))
                ),
            );
            ordered.push((kv.clone(), required.contains(key.as_str())));
            if required.contains(key.as_str()) {
                required_kvs.push(kv);
            } else {
                optional_kvs.push(kv);
            }
        }
        let mut rest: Option<String> = match additional {
            None | Some(Value::Bool(false)) => None,
            Some(extra) => {
                self.primitive("string");
                let value = self.visit(extra, &format!("{name}-additional"))?;
                let kv = self.add_rule(
                    &format!("{name}-additional-kv"),
                    format!(r#"string ":" space {value}"#),
                );
                Some(self.add_rule(
                    &format!("{name}-additional-kvs"),
                    format!(r#"{kv} ("," space {kv})*"#),
                ))
            }
        };
        for (index, kv) in optional_kvs.iter().enumerate().rev() {
            let body = match &rest {
                Some(next) => format!(r#"{kv} ("," space {next})? | {next}"#),
                None => kv.clone(),
            };
            rest = Some(self.add_rule(&format!("{name}-rest-{index}"), body));
        }
        let mut body = String::from(r#""{" space"#);
        if !required_kvs.is_empty() {
            body.push(' ');
            body.push_str(&required_kvs.join(r#" "," space "#));
        }
        if let Some(rest) = rest {
            if required_kvs.is_empty() {
                body.push_str(&format!(" ({rest})?"));
            } else {
                body.push_str(&format!(r#" ("," space {rest})?"#));
            }
        }
        if let Some(first) = ordered.iter().position(|(_, required)| *required) {
            if first > 0
                || ordered[first..]
                    .windows(2)
                    .any(|pair| !pair[0].1 && pair[1].1)
            {
                let mut alternate = String::new();
                for (index, (kv, mandatory)) in ordered.iter().enumerate() {
                    if index < first {
                        alternate.push_str(&format!(r#" ({kv} "," space)?"#));
                    } else if index == first {
                        alternate.push_str(&format!(" {kv}"));
                    } else if *mandatory {
                        alternate.push_str(&format!(r#" "," space {kv}"#));
                    } else {
                        alternate.push_str(&format!(r#" ("," space {kv})?"#));
                    }
                }
                body = format!(r#"({body} | "{{" space{alternate})"#);
            }
        }
        body.push_str(r#" "}" space"#);
        Ok(self.add_rule(name, body))
    }

    fn visit_array(
        &mut self,
        obj: &Map<String, Value>,
        name: &str,
    ) -> Result<String, GrammarError> {
        self.primitive("space");
        if let Some(prefix) = obj.get("prefixItems").and_then(Value::as_array) {
            let mut items = Vec::with_capacity(prefix.len());
            for (index, item) in prefix.iter().enumerate() {
                items.push(format!(
                    "({})",
                    self.visit(item, &format!("{name}-tuple-{index}"))?
                ));
            }
            let inner = items.join(r#" "," space "#);
            let body = if inner.is_empty() {
                r#""[" space "]" space"#.to_string()
            } else {
                format!(r#""[" space {inner} "]" space"#)
            };
            return Ok(self.add_rule(name, body));
        }
        let item = match obj.get("items") {
            Some(items) => self.visit(items, &format!("{name}-item"))?,
            None => self.primitive("value"),
        };
        let min = obj.get("minItems").and_then(Value::as_u64).unwrap_or(0);
        let max = obj.get("maxItems").and_then(Value::as_u64);
        if max == Some(0) {
            return Ok(self.add_rule(name, r#""[" space "]" space"#.to_string()));
        }
        let lower = min.saturating_sub(1);
        let repeat = match max {
            None if lower == 0 => "*".to_string(),
            None => format!("{{{lower},}}"),
            Some(max) => format!("{{{lower},{}}}", max.saturating_sub(1).max(lower)),
        };
        let inner = format!(r#"({item}) ("," space ({item})){repeat}"#);
        let body = if min == 0 {
            format!(r#""[" space ({inner})? "]" space"#)
        } else {
            format!(r#""[" space {inner} "]" space"#)
        };
        Ok(self.add_rule(name, body))
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::grammar::gbnf::Grammar;
    use crate::grammar::matcher::GrammarMatcher;
    use serde_json::json;

    fn accepts(schema: &Value, text: &str) -> bool {
        let gbnf = json_schema_to_gbnf(schema).expect("convert");
        let grammar = Grammar::parse(&gbnf).unwrap_or_else(|err| panic!("{err}\n{gbnf}"));
        let mut matcher = GrammarMatcher::new(Arc::new(grammar)).expect("matcher");
        matcher.advance_str(text) && matcher.is_complete()
    }

    #[test]
    fn object_schema_enforces_required_optional_and_closed_properties() {
        let schema = json!({
            "type": "object",
            "properties": {
                "age": {"type": "integer", "minimum": 0},
                "name": {"type": "string"},
                "tags": {"type": "array", "items": {"type": "string"}, "maxItems": 2}
            },
            "required": ["name"]
        });
        assert!(accepts(&schema, r#"{"name": "Ada"}"#));
        assert!(accepts(&schema, r#"{"age": 37, "name": "Ada"}"#));
        assert!(accepts(&schema, r#"{"name":"Ada","tags":["x","y"]}"#));
        assert!(!accepts(&schema, r#"{"age": 37}"#));
        assert!(!accepts(&schema, r#"{"name": "Ada", "extra": 1}"#));
        assert!(!accepts(&schema, r#"{"age": -1, "name": "Ada"}"#));
        assert!(!accepts(
            &schema,
            r#"{"name": "Ada", "tags": ["a", "b", "c"]}"#
        ));
    }

    #[test]
    fn enums_consts_any_of_refs_and_nullable_types() {
        let schema = json!({
            "$defs": {"color": {"enum": ["red", "green"]}},
            "type": "object",
            "properties": {
                "color": {"$ref": "#/$defs/color"},
                "kind": {"const": "point"},
                "note": {"type": ["string", "null"]},
                "size": {"anyOf": [{"type": "number"}, {"type": "boolean"}]}
            },
            "required": ["color", "kind", "note", "size"]
        });
        assert!(accepts(
            &schema,
            r#"{"color": "red", "kind": "point", "note": null, "size": 1.5e3}"#
        ));
        assert!(accepts(
            &schema,
            r#"{"color": "green", "kind": "point", "note": "hi", "size": true}"#
        ));
        assert!(!accepts(
            &schema,
            r#"{"color": "blue", "kind": "point", "note": null, "size": 1}"#
        ));
        assert!(!accepts(
            &schema,
            r#"{"color": "red", "kind": "line", "note": null, "size": 1}"#
        ));
    }

    #[test]
    fn recursive_refs_bounded_strings_and_free_form_values() {
        let tree = json!({
            "$ref": "#/$defs/node",
            "$defs": {"node": {
                "type": "object",
                "properties": {"children": {"type": "array", "items": {"$ref": "#/$defs/node"}}},
                "required": ["children"]
            }}
        });
        assert!(accepts(&tree, r#"{"children": [{"children": []}]}"#));
        assert!(!accepts(&tree, r#"{"children": [{}]}"#));
        let code = json!({"type": "string", "minLength": 2, "maxLength": 3});
        assert!(accepts(&code, r#""ab""#));
        assert!(!accepts(&code, r#""a""#));
        assert!(!accepts(&code, r#""abcd""#));
        assert!(accepts(&json!({}), r#"[1, {"a": null}, "x"]"#));
        assert!(accepts(&json!({"type": "object"}), r#"{"any": [true]}"#));
        assert!(json_schema_to_gbnf(&json!(false)).is_err());
        assert!(json_schema_to_gbnf(&json!({"$ref": "https://example.com/s"})).is_err());
    }

    #[test]
    fn literals_escape_quotes_backslashes_and_controls() {
        assert_eq!(gbnf_literal("a\"b\\c\n\u{1}"), r#""a\"b\\c\n\x01""#);
    }
}

use serde_json::Value;

const FENCE: &str = "\u{60}\u{60}\u{60}";
const THINK_OPEN: &str = "<think>";
const THINK_CLOSE: &str = "</think>";

#[derive(Debug, Clone, PartialEq)]
pub struct Repaired {
    pub value: Value,
    pub repairs: Vec<String>,
}

pub fn strip_think_blocks(text: &str) -> (String, bool) {
    if !text.contains(THINK_OPEN) {
        return match text.rfind(THINK_CLOSE) {
            Some(end) => (text[end + THINK_CLOSE.len()..].to_string(), true),
            None => (text.to_string(), false),
        };
    }
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find(THINK_OPEN) {
        out.push_str(&rest[..start]);
        let after = &rest[start + THINK_OPEN.len()..];
        match after.find(THINK_CLOSE) {
            Some(end) => rest = &after[end + THINK_CLOSE.len()..],
            None => {
                rest = "";
                break;
            }
        }
    }
    out.push_str(rest);
    (out, true)
}

fn fenced_block(text: &str) -> Option<&str> {
    let start = text.find(FENCE)?;
    let after = &text[start + FENCE.len()..];
    let first_line_end = after.find('\n').unwrap_or(after.len());
    let first_line = &after[..first_line_end];
    let body = if first_line.contains('{') || first_line.contains('[') {
        after
    } else {
        &after[(first_line_end + 1).min(after.len())..]
    };
    let end = body.find(FENCE).unwrap_or(body.len());
    Some(body[..end].trim())
}

fn balanced_object(text: &str) -> Option<(&str, bool)> {
    let start = text.find('{')?;
    let bytes = text.as_bytes();
    let mut depth = 0usize;
    let mut in_string = false;
    let mut escaped = false;
    for (index, byte) in bytes.iter().enumerate().skip(start) {
        if in_string {
            if escaped {
                escaped = false;
            } else if *byte == b'\\' {
                escaped = true;
            } else if *byte == b'"' {
                in_string = false;
            }
            continue;
        }
        match *byte {
            b'"' => in_string = true,
            b'{' | b'[' => depth += 1,
            b'}' | b']' => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    return Some((&text[start..=index], true));
                }
            }
            _ => {}
        }
    }
    Some((&text[start..], false))
}

fn remove_trailing_commas(text: &str) -> (String, bool) {
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len());
    let mut in_string = false;
    let mut escaped = false;
    let mut changed = false;
    let mut index = 0;
    while index < chars.len() {
        let ch = chars[index];
        if in_string {
            out.push(ch);
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                in_string = false;
            }
            index += 1;
            continue;
        }
        if ch == '"' {
            in_string = true;
        } else if ch == ',' {
            let mut look = index + 1;
            while look < chars.len() && chars[look].is_whitespace() {
                look += 1;
            }
            if look >= chars.len() || chars[look] == '}' || chars[look] == ']' {
                changed = true;
                index += 1;
                continue;
            }
        }
        out.push(ch);
        index += 1;
    }
    (out, changed)
}

fn close_open_brackets(text: &str) -> (String, bool) {
    let mut stack: Vec<char> = Vec::new();
    let mut in_string = false;
    let mut escaped = false;
    for ch in text.chars() {
        if in_string {
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                in_string = false;
            }
            continue;
        }
        match ch {
            '"' => in_string = true,
            '{' => stack.push('}'),
            '[' => stack.push(']'),
            '}' | ']' => {
                stack.pop();
            }
            _ => {}
        }
    }
    if !in_string && stack.is_empty() {
        return (text.to_string(), false);
    }
    let mut out = text.trim_end().to_string();
    if in_string {
        if escaped {
            out.pop();
        }
        out.push('"');
    } else if out.ends_with(':') {
        out.push_str(" null");
    }
    while let Some(closer) = stack.pop() {
        out.push(closer);
    }
    (out, true)
}

fn parse_object(text: &str) -> Option<Value> {
    match serde_json::from_str::<Value>(text) {
        Ok(value) if value.is_object() => Some(value),
        _ => None,
    }
}

pub fn extract_json_object(text: &str) -> Option<Repaired> {
    let mut repairs: Vec<String> = Vec::new();
    let (without_think, stripped) = strip_think_blocks(text);
    if stripped {
        repairs.push("think_strip".to_string());
    }
    let trimmed = without_think.trim();
    if let Some(value) = parse_object(trimmed) {
        return Some(Repaired { value, repairs });
    }
    let mut candidate = trimmed;
    if let Some(inner) = fenced_block(trimmed) {
        if inner.contains('{') {
            candidate = inner;
            repairs.push("fence_extract".to_string());
        }
    }
    let (slice, complete) = balanced_object(candidate)?;
    if slice.len() != candidate.len() {
        repairs.push("object_slice".to_string());
    }
    if let Some(value) = parse_object(slice) {
        return Some(Repaired { value, repairs });
    }
    let (without_commas, changed) = remove_trailing_commas(slice);
    if changed {
        repairs.push("trailing_comma".to_string());
        if let Some(value) = parse_object(&without_commas) {
            return Some(Repaired { value, repairs });
        }
    }
    if !complete {
        let (closed, changed) = close_open_brackets(&without_commas);
        if changed {
            repairs.push("bracket_close".to_string());
            let (cleaned, _) = remove_trailing_commas(&closed);
            if let Some(value) = parse_object(&cleaned) {
                return Some(Repaired { value, repairs });
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn clean_json_needs_no_repair() {
        let repaired = extract_json_object("{\"final\": \"ok\"}").expect("object");
        assert_eq!(repaired.value, json!({"final": "ok"}));
        assert!(repaired.repairs.is_empty());
    }

    #[test]
    fn every_tolerance_is_named() {
        let text = format!(
            "<think>plan</think>Here you go:\n{FENCE}json\n{{\"calls\": [{{\"name\": \"ls\", \"arguments\": {{}},}}],}}\n{FENCE}\nthanks"
        );
        let repaired = extract_json_object(&text).expect("object");
        assert_eq!(repaired.value["calls"][0]["name"], json!("ls"));
        assert_eq!(
            repaired.repairs,
            vec!["think_strip", "fence_extract", "trailing_comma"]
        );
    }

    #[test]
    fn a_truncated_object_is_closed() {
        let repaired = extract_json_object("{\"thoughts\": \"go\", \"final\": \"half an ans")
            .expect("object");
        assert_eq!(repaired.value["final"], json!("half an ans"));
        assert!(repaired.repairs.contains(&"bracket_close".to_string()));
    }

    #[test]
    fn braces_inside_strings_do_not_end_the_object() {
        let repaired =
            extract_json_object("noise {\"final\": \"a } b { c\"} trailing").expect("object");
        assert_eq!(repaired.value["final"], json!("a } b { c"));
        assert_eq!(repaired.repairs, vec!["object_slice"]);
    }

    #[test]
    fn text_without_an_object_is_refused() {
        assert!(extract_json_object("no json here").is_none());
        assert!(extract_json_object("[1, 2, 3]").is_none());
    }

    #[test]
    fn a_dangling_close_tag_drops_the_reasoning() {
        let (text, stripped) = strip_think_blocks("reasoning</think>{\"final\": \"x\"}");
        assert!(stripped);
        assert_eq!(text, "{\"final\": \"x\"}");
    }
}

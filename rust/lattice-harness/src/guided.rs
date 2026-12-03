use lattice_harness_api::ids::ToolCallId;
use lattice_harness_api::model::{ToolCall, ToolSpec};
use lattice_harness_api::{HarnessError, HarnessResult};
use serde_json::{Map, Value};

use crate::repair::strip_think_blocks;

pub const FINISH_CHOICE: usize = 0;
pub const ANSWER_LABEL: &str = "answer";

#[derive(Debug, Clone, PartialEq)]
pub enum GuidedTurn {
    Call {
        call: ToolCall,
        repairs: Vec<String>,
    },
    Final {
        answer: String,
        repairs: Vec<String>,
    },
}

fn model_output(detail: impl Into<String>) -> HarnessError {
    HarnessError::ModelOutput {
        detail: detail.into(),
    }
}

pub fn argument_names(tool: &ToolSpec) -> Vec<String> {
    let mut names: Vec<String> = tool
        .parameters
        .get("properties")
        .and_then(Value::as_object)
        .map(|properties| properties.keys().cloned().collect())
        .unwrap_or_default();
    names.sort();
    names
}

pub fn required_names(tool: &ToolSpec) -> Vec<String> {
    tool.parameters
        .get("required")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}

pub fn menu_text(tools: &[ToolSpec]) -> String {
    let mut out = String::from(
        "Answer with plain lines and no JSON.\n\
         First line: only the number of your choice from this menu.\n\
         0. finish: give the final answer\n",
    );
    for (index, tool) in tools.iter().enumerate() {
        let names = argument_names(tool);
        out.push_str(&format!(
            "{}. {}: {}",
            index + 1,
            tool.name,
            tool.description.trim()
        ));
        if !names.is_empty() {
            out.push_str(&format!(" (lines: {})", names.join(", ")));
        }
        out.push('\n');
    }
    out.push_str(
        "After the number, write one line per argument as `name: value`.\n\
         To finish, reply `0` and then `answer: <your answer>`.\n\
         Never guess an argument you were not given; leave it out instead.\n",
    );
    out
}

fn leading_number(line: &str) -> Option<usize> {
    let trimmed = line.trim().trim_start_matches(['*', '#', '`']).trim();
    let body = match trimmed.split_once(':') {
        Some((label, rest)) if label.trim().eq_ignore_ascii_case("choice") => rest.trim(),
        _ => trimmed,
    };
    let digits: String = body.chars().take_while(char::is_ascii_digit).collect();
    if digits.is_empty() {
        return None;
    }
    let rest = &body[digits.len()..];
    let clean_end = rest
        .chars()
        .next()
        .is_none_or(|ch| ch.is_whitespace() || matches!(ch, '.' | ')' | ':' | '`' | '*'));
    if !clean_end {
        return None;
    }
    digits.parse().ok()
}

fn labelled<'a>(line: &'a str, names: &[String]) -> Option<(String, &'a str)> {
    let (label, value) = line.split_once(':')?;
    let label = label
        .trim()
        .trim_matches(|ch: char| ch == '`' || ch == '*' || ch == '-')
        .trim();
    let known = names.iter().find(|name| name.eq_ignore_ascii_case(label))?;
    Some((known.clone(), value.trim()))
}

fn typed(tool: &ToolSpec, name: &str, raw: &str) -> Value {
    let kind = tool
        .parameters
        .get("properties")
        .and_then(|properties| properties.get(name))
        .and_then(|property| property.get("type"))
        .and_then(Value::as_str)
        .unwrap_or("string");
    let trimmed = raw.trim();
    match kind {
        "integer" => trimmed
            .parse::<i64>()
            .map(Value::from)
            .unwrap_or_else(|_| Value::String(raw.to_string())),
        "number" => trimmed
            .parse::<f64>()
            .ok()
            .and_then(serde_json::Number::from_f64)
            .map(Value::Number)
            .unwrap_or_else(|| Value::String(raw.to_string())),
        "boolean" => match trimmed.to_ascii_lowercase().as_str() {
            "true" | "yes" => Value::Bool(true),
            "false" | "no" => Value::Bool(false),
            _ => Value::String(raw.to_string()),
        },
        _ => Value::String(raw.to_string()),
    }
}

fn collect(lines: &[&str], names: &[String]) -> (Vec<(String, String)>, usize) {
    let mut fields: Vec<(String, String)> = Vec::new();
    let mut ignored = 0usize;
    for line in lines {
        if let Some((name, value)) = labelled(line, names) {
            if let Some(existing) = fields.iter_mut().find(|(known, _)| *known == name) {
                existing.1 = value.to_string();
            } else {
                fields.push((name, value.to_string()));
            }
            continue;
        }
        match fields.last_mut() {
            Some((_, value)) => {
                value.push('\n');
                value.push_str(line);
            }
            None if line.trim().is_empty() => {}
            None => ignored += 1,
        }
    }
    for (_, value) in &mut fields {
        let trimmed = value.trim_end().to_string();
        *value = trimmed;
    }
    (fields, ignored)
}

pub fn parse_guided(text: &str, tools: &[ToolSpec]) -> HarnessResult<GuidedTurn> {
    let (clean, stripped) = strip_think_blocks(text);
    let mut repairs: Vec<String> = Vec::new();
    if stripped {
        repairs.push("think_strip".to_string());
    }
    let mut lines = clean.lines().skip_while(|line| line.trim().is_empty());
    let first = lines
        .next()
        .ok_or_else(|| model_output("the reply is empty"))?;
    let choice = leading_number(first)
        .ok_or_else(|| model_output("the reply does not start with a menu number"))?;
    let rest: Vec<&str> = lines.collect();
    if choice == FINISH_CHOICE {
        let answer_names = vec![ANSWER_LABEL.to_string()];
        let (fields, ignored) = collect(&rest, &answer_names);
        let answer = match fields.into_iter().next() {
            Some((_, value)) => value,
            None => {
                if ignored > 0 {
                    repairs.push("guided_unlabelled_answer".to_string());
                }
                rest.join("\n").trim().to_string()
            }
        };
        if answer.trim().is_empty() {
            return Err(model_output("choice 0 needs an `answer:` line"));
        }
        return Ok(GuidedTurn::Final {
            answer: answer.trim().to_string(),
            repairs,
        });
    }
    let tool = tools
        .get(choice - 1)
        .ok_or_else(|| model_output(format!("menu number {choice} is not offered")))?;
    let names = argument_names(tool);
    let (fields, ignored) = collect(&rest, &names);
    if ignored > 0 {
        repairs.push("guided_ignored_lines".to_string());
    }
    let missing: Vec<String> = required_names(tool)
        .into_iter()
        .filter(|name| {
            !fields
                .iter()
                .any(|(known, value)| known == name && !value.trim().is_empty())
        })
        .collect();
    if !missing.is_empty() {
        return Err(model_output(format!(
            "{} needs the line(s): {}",
            tool.name,
            missing.join(", ")
        )));
    }
    let mut arguments = Map::new();
    for (name, value) in fields {
        let value = typed(tool, &name, &value);
        arguments.insert(name, value);
    }
    Ok(GuidedTurn::Call {
        call: ToolCall {
            id: ToolCallId::new("c0"),
            name: tool.name.clone(),
            arguments: Value::Object(arguments),
        },
        repairs,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn tools() -> Vec<ToolSpec> {
        vec![
            ToolSpec {
                name: "read_file".into(),
                description: "Read a file".into(),
                parameters: json!({
                    "type": "object",
                    "properties": {"path": {"type": "string"}, "limit": {"type": "integer"}},
                    "required": ["path"]
                }),
            },
            ToolSpec {
                name: "write_file".into(),
                description: "Write a file".into(),
                parameters: json!({
                    "type": "object",
                    "properties": {"path": {"type": "string"}, "content": {"type": "string"}},
                    "required": ["path", "content"]
                }),
            },
        ]
    }

    #[test]
    fn the_menu_numbers_tools_and_lists_their_lines() {
        let menu = menu_text(&tools());
        assert!(menu.contains("0. finish"));
        assert!(menu.contains("1. read_file: Read a file (lines: limit, path)"));
        assert!(menu.contains("2. write_file"));
    }

    #[test]
    fn a_number_and_lines_become_a_call_without_any_json_escaping() {
        let turn = parse_guided(
            "2\npath: notes/plan.md\ncontent: line one with \"quotes\"\nline two\n",
            &tools(),
        )
        .expect("call");
        match turn {
            GuidedTurn::Call { call, repairs } => {
                assert_eq!(call.name, "write_file");
                assert_eq!(
                    call.arguments,
                    json!({"path": "notes/plan.md", "content": "line one with \"quotes\"\nline two"})
                );
                assert!(repairs.is_empty());
            }
            other => panic!("unexpected {other:?}"),
        }
        let typed = parse_guided("Choice: 1\npath: a.md\nlimit: 20", &tools()).expect("typed");
        match typed {
            GuidedTurn::Call { call, .. } => assert_eq!(call.arguments["limit"], json!(20)),
            other => panic!("unexpected {other:?}"),
        }
    }

    #[test]
    fn missing_required_lines_are_refused_rather_than_invented() {
        let error = parse_guided("2\npath: a.md", &tools()).expect_err("missing content");
        assert!(error.to_string().contains("content"), "{error}");
        assert!(parse_guided("7\npath: a.md", &tools()).is_err());
        assert!(parse_guided("I think I should read the file", &tools()).is_err());
        assert!(parse_guided("2024 was a good year", &tools()).is_err());
        assert!(parse_guided("", &tools()).is_err());
    }

    #[test]
    fn choice_zero_finishes_with_the_labelled_answer() {
        let done =
            parse_guided("<think>ok</think>0\nanswer: 담당자 미정", &tools()).expect("final");
        assert_eq!(
            done,
            GuidedTurn::Final {
                answer: "담당자 미정".into(),
                repairs: vec!["think_strip".into()],
            }
        );
        let loose = parse_guided("0.\nThe owner is not stated.", &tools()).expect("loose");
        match loose {
            GuidedTurn::Final { answer, repairs } => {
                assert_eq!(answer, "The owner is not stated.");
                assert_eq!(repairs, vec!["guided_unlabelled_answer".to_string()]);
            }
            other => panic!("unexpected {other:?}"),
        }
        assert!(parse_guided("0", &tools()).is_err());
    }
}

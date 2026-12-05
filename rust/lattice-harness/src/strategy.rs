use lattice_harness_api::ids::ToolCallId;
use lattice_harness_api::measurement::{CapabilityMeasurement, CapabilitySignal, RELIABLE_RATE};
use lattice_harness_api::model::{
    Constraint, GenerationRequest, GenerationResponse, GrammarKind, ModelCapabilityProfile,
    ToolCall, ToolCallingMode, ToolSpec,
};
use lattice_harness_api::{HarnessError, HarnessResult};
use serde_json::{json, Map, Value};

use crate::guided::{menu_text, parse_guided, GuidedTurn};
use crate::repair::{extract_json_object, strip_think_blocks};
use lattice_base::runtime::canonical_json;

pub const JSON_PREFILL: &str = "{\"thoughts\": \"";
pub const REACT_STOP: &str = "\nObservation:";

const MODE_ORDER: [ToolCallingMode; 5] = [
    ToolCallingMode::NativeTools,
    ToolCallingMode::ConstrainedDecoding,
    ToolCallingMode::JsonRepair,
    ToolCallingMode::ReAct,
    ToolCallingMode::Guided,
];

#[derive(Debug, Clone, PartialEq)]
pub enum ModelAction {
    ToolCalls(Vec<ToolCall>),
    Final(String),
}

#[derive(Debug, Clone, PartialEq)]
pub struct ParsedTurn {
    pub action: ModelAction,
    pub thoughts: String,
    pub repairs: Vec<String>,
}

pub fn mode_supported(profile: &ModelCapabilityProfile, mode: ToolCallingMode) -> bool {
    match mode {
        ToolCallingMode::NativeTools => profile.native_tool_calling,
        ToolCallingMode::ConstrainedDecoding => {
            profile.supports_grammar(GrammarKind::JsonSchema)
                || profile.supports_grammar(GrammarKind::Gbnf)
        }
        ToolCallingMode::JsonRepair | ToolCallingMode::ReAct | ToolCallingMode::Guided => true,
    }
}

pub fn select_mode(profile: &ModelCapabilityProfile) -> ToolCallingMode {
    if mode_supported(profile, ToolCallingMode::NativeTools) {
        ToolCallingMode::NativeTools
    } else if mode_supported(profile, ToolCallingMode::ConstrainedDecoding) {
        ToolCallingMode::ConstrainedDecoding
    } else if profile.json_mode || profile.measured_json_reliability >= 0.8 {
        ToolCallingMode::JsonRepair
    } else {
        ToolCallingMode::ReAct
    }
}

pub fn select_mode_measured(
    profile: &ModelCapabilityProfile,
    measurement: Option<&CapabilityMeasurement>,
    now_ms: u64,
) -> ToolCallingMode {
    let structured = select_mode(profile);
    let Some(measurement) = measurement else {
        return structured;
    };
    if matches!(
        structured,
        ToolCallingMode::NativeTools | ToolCallingMode::ConstrainedDecoding
    ) {
        return structured;
    }
    let json = measurement
        .measured(CapabilitySignal::ActionJson, now_ms)
        .usable_rate();
    let choice = measurement
        .measured(CapabilitySignal::NumberedChoice, now_ms)
        .usable_rate();
    match (json, choice) {
        (Some(json), _) if json >= RELIABLE_RATE => ToolCallingMode::JsonRepair,
        (Some(json), Some(choice)) if choice >= RELIABLE_RATE && choice > json => {
            ToolCallingMode::Guided
        }
        _ => structured,
    }
}

pub fn next_mode(
    profile: &ModelCapabilityProfile,
    current: ToolCallingMode,
) -> Option<ToolCallingMode> {
    let position = MODE_ORDER.iter().position(|mode| *mode == current)?;
    MODE_ORDER[position + 1..]
        .iter()
        .copied()
        .find(|mode| mode_supported(profile, *mode))
}

fn sorted_tools(tools: &[ToolSpec]) -> Vec<ToolSpec> {
    let mut sorted = tools.to_vec();
    sorted.sort_by(|left, right| left.name.cmp(&right.name));
    sorted
}

fn tool_listing(tools: &[ToolSpec]) -> String {
    let mut out = String::new();
    for tool in sorted_tools(tools) {
        out.push_str("- ");
        out.push_str(&tool.name);
        out.push_str(": ");
        out.push_str(tool.description.trim());
        out.push_str("\n  parameters: ");
        out.push_str(&canonical_json(&tool.parameters));
        out.push('\n');
    }
    out
}

pub fn protocol_text(mode: ToolCallingMode, tools: &[ToolSpec]) -> String {
    match mode {
        ToolCallingMode::NativeTools => String::new(),
        ToolCallingMode::ConstrainedDecoding | ToolCallingMode::JsonRepair => format!(
            "Reply with exactly one JSON object and nothing else:\n\
             {{\"thoughts\": \"<short reasoning>\", \"calls\": [{{\"name\": \"<tool>\", \"arguments\": {{}}}}], \"final\": \"\"}}\n\
             List tool calls in \"calls\"; independent calls may be listed together.\n\
             When the task is complete, leave \"calls\" empty and put the answer in \"final\".\n\
             Available tools:\n{}",
            tool_listing(tools)
        ),
        ToolCallingMode::ReAct => format!(
            "Work in steps. To use a tool reply exactly:\n\
             Thought: <reasoning>\n\
             Action: <tool name>\n\
             Action Input: <JSON arguments>\n\
             Then stop and wait for an Observation.\n\
             When the task is complete reply:\n\
             Thought: <reasoning>\n\
             Final Answer: <answer>\n\
             Available tools:\n{}",
            tool_listing(tools)
        ),
        ToolCallingMode::Guided => menu_text(&sorted_tools(tools)),
    }
}

pub fn action_schema(tools: &[ToolSpec]) -> Value {
    let names: Vec<Value> = sorted_tools(tools)
        .into_iter()
        .map(|tool| Value::String(tool.name))
        .collect();
    let name_schema = if names.is_empty() {
        json!({"type": "string"})
    } else {
        json!({"type": "string", "enum": names})
    };
    json!({
        "type": "object",
        "additionalProperties": false,
        "required": ["thoughts", "calls", "final"],
        "properties": {
            "thoughts": {"type": "string"},
            "calls": {
                "type": "array",
                "items": {
                    "type": "object",
                    "additionalProperties": false,
                    "required": ["name", "arguments"],
                    "properties": {
                        "name": name_schema,
                        "arguments": {"type": "object"}
                    }
                }
            },
            "final": {"type": "string"}
        }
    })
}

fn grammar_safe(name: &str) -> String {
    name.chars()
        .filter(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '_' | '.' | '-'))
        .collect()
}

pub fn action_gbnf(tools: &[ToolSpec]) -> String {
    let names: Vec<String> = sorted_tools(tools)
        .iter()
        .map(|tool| grammar_safe(&tool.name))
        .filter(|name| !name.is_empty())
        .map(|name| format!("\"\\\"{name}\\\"\""))
        .collect();
    let name_rule = if names.is_empty() {
        "name ::= string".to_string()
    } else {
        format!("name ::= {}", names.join(" | "))
    };
    let mut grammar = String::new();
    grammar.push_str(
        r#"root ::= "{" ws "\"thoughts\"" ws ":" ws string ws "," ws "\"calls\"" ws ":" ws calls ws "," ws "\"final\"" ws ":" ws string ws "}"
calls ::= "[" ws ( call ( ws "," ws call )* )? ws "]"
call ::= "{" ws "\"name\"" ws ":" ws name ws "," ws "\"arguments\"" ws ":" ws object ws "}"
object ::= "{" ws ( pair ( ws "," ws pair )* )? ws "}"
pair ::= string ws ":" ws value
array ::= "[" ws ( value ( ws "," ws value )* )? ws "]"
value ::= object | array | string | number | "true" | "false" | "null"
string ::= "\"" ( [^"\\\x7F\x00-\x1F] | "\\" ( ["\\/bfnrt] | "u" [0-9a-fA-F] [0-9a-fA-F] [0-9a-fA-F] [0-9a-fA-F] ) )* "\""
number ::= "-"? ( "0" | [1-9] [0-9]* ) ( "." [0-9]+ )? ( [eE] [-+]? [0-9]+ )?
ws ::= [ \t\n]*
"#,
    );
    grammar.push_str(&name_rule);
    grammar.push('\n');
    grammar
}

pub fn prepare(
    mode: ToolCallingMode,
    profile: &ModelCapabilityProfile,
    mut request: GenerationRequest,
    tools: &[ToolSpec],
) -> GenerationRequest {
    match mode {
        ToolCallingMode::NativeTools => {
            request.tools = sorted_tools(tools);
        }
        ToolCallingMode::ConstrainedDecoding => {
            request.constraint = if profile.supports_grammar(GrammarKind::JsonSchema) {
                Constraint::JsonSchema {
                    schema: action_schema(tools),
                }
            } else {
                Constraint::Gbnf {
                    grammar: action_gbnf(tools),
                }
            };
        }
        ToolCallingMode::JsonRepair => {
            if profile.supports_prefill {
                request.prefill = JSON_PREFILL.to_string();
            }
        }
        ToolCallingMode::ReAct => {
            if !request.sampling.stop.iter().any(|stop| stop == REACT_STOP) {
                request.sampling.stop.push(REACT_STOP.to_string());
            }
        }
        ToolCallingMode::Guided => {}
    }
    request
}

fn model_output(detail: impl Into<String>) -> HarnessError {
    HarnessError::ModelOutput {
        detail: detail.into(),
    }
}

fn call_from_value(value: &Value, index: usize) -> Option<ToolCall> {
    let object = value.as_object()?;
    let name = object
        .get("name")
        .or_else(|| object.get("tool"))
        .and_then(Value::as_str)?
        .trim();
    if name.is_empty() {
        return None;
    }
    let raw = object
        .get("arguments")
        .or_else(|| object.get("args"))
        .or_else(|| object.get("input"))
        .cloned()
        .unwrap_or(Value::Null);
    let arguments = match raw {
        Value::Object(_) => raw,
        Value::Null => Value::Object(Map::new()),
        Value::String(text) => match serde_json::from_str::<Value>(&text) {
            Ok(parsed) if parsed.is_object() => parsed,
            _ => json!({ "input": text }),
        },
        other => json!({ "input": other }),
    };
    Some(ToolCall {
        id: ToolCallId::new(format!("c{index}")),
        name: name.to_string(),
        arguments,
    })
}

pub fn parse_json_turn(text: &str) -> HarnessResult<ParsedTurn> {
    let repaired =
        extract_json_object(text).ok_or_else(|| model_output("no JSON object in the reply"))?;
    let mut repairs = repaired.repairs;
    let value = repaired.value;
    let object = value
        .as_object()
        .ok_or_else(|| model_output("the reply is not a JSON object"))?;
    let thoughts = object
        .get("thoughts")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let mut calls: Vec<ToolCall> = Vec::new();
    match object.get("calls") {
        Some(Value::Array(items)) => {
            for item in items {
                let call = call_from_value(item, calls.len())
                    .ok_or_else(|| model_output("a call is missing its tool name"))?;
                calls.push(call);
            }
        }
        Some(Value::Null) | None => {
            if let Some(call) = call_from_value(&value, 0) {
                repairs.push("alias_shape".to_string());
                calls.push(call);
            }
        }
        Some(_) => return Err(model_output("\"calls\" is not an array")),
    }
    if !calls.is_empty() {
        return Ok(ParsedTurn {
            action: ModelAction::ToolCalls(calls),
            thoughts,
            repairs,
        });
    }
    let answer = object
        .get("final")
        .or_else(|| object.get("answer"))
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim();
    if answer.is_empty() {
        return Err(model_output(
            "the reply has neither calls nor a final answer",
        ));
    }
    Ok(ParsedTurn {
        action: ModelAction::Final(answer.to_string()),
        thoughts,
        repairs,
    })
}

pub fn parse_react(text: &str) -> HarnessResult<ParsedTurn> {
    const ACTION: &str = "Action:";
    const INPUT: &str = "Action Input:";
    const FINAL: &str = "Final Answer:";
    let (clean, stripped) = strip_think_blocks(text);
    let mut repairs: Vec<String> = Vec::new();
    if stripped {
        repairs.push("think_strip".to_string());
    }
    let action_at = clean.rfind(ACTION);
    let final_at = clean.rfind(FINAL);
    let use_action = match (action_at, final_at) {
        (Some(action), Some(done)) => action > done,
        (Some(_), None) => true,
        (None, _) => false,
    };
    if !use_action {
        let Some(position) = final_at else {
            return Err(model_output(
                "the reply has neither an Action line nor a Final Answer line",
            ));
        };
        let answer = clean[position + FINAL.len()..].trim().to_string();
        if answer.is_empty() {
            return Err(model_output("the reply is empty"));
        }
        let thoughts = final_at
            .map(|position| clean[..position].trim().to_string())
            .unwrap_or_default();
        return Ok(ParsedTurn {
            action: ModelAction::Final(answer),
            thoughts,
            repairs,
        });
    }
    let action = action_at.unwrap_or(0);
    let after = &clean[action + ACTION.len()..];
    let line_end = after.find('\n').unwrap_or(after.len());
    let name = after[..line_end]
        .trim()
        .trim_matches(|ch: char| matches!(ch, '\u{60}' | '"' | '\'' | '*'))
        .trim();
    if name.is_empty() {
        return Err(model_output("the Action line names no tool"));
    }
    let rest = &after[line_end..];
    let arguments = match rest.find(INPUT) {
        Some(position) => {
            let raw = rest[position + INPUT.len()..].trim();
            let raw = raw.split(REACT_STOP).next().unwrap_or(raw).trim();
            match extract_json_object(raw) {
                Some(repaired) => {
                    repairs.extend(repaired.repairs);
                    repaired.value
                }
                None => {
                    repairs.push("react_raw_input".to_string());
                    json!({ "input": raw })
                }
            }
        }
        None => Value::Object(Map::new()),
    };
    Ok(ParsedTurn {
        action: ModelAction::ToolCalls(vec![ToolCall {
            id: ToolCallId::new("c0"),
            name: name.to_string(),
            arguments,
        }]),
        thoughts: clean[..action].trim().to_string(),
        repairs,
    })
}

pub fn parse(
    mode: ToolCallingMode,
    response: &GenerationResponse,
    tools: &[ToolSpec],
) -> HarnessResult<ParsedTurn> {
    match mode {
        ToolCallingMode::NativeTools => {
            if !response.tool_calls.is_empty() {
                return Ok(ParsedTurn {
                    action: ModelAction::ToolCalls(response.tool_calls.clone()),
                    thoughts: response.text.trim().to_string(),
                    repairs: Vec::new(),
                });
            }
            let looks_structured = response.text.contains("\"calls\"")
                || (response.text.contains("\"name\"") && response.text.contains("\"arguments\""));
            if looks_structured {
                if let Ok(mut turn) = parse_json_turn(&response.text) {
                    if matches!(turn.action, ModelAction::ToolCalls(_)) {
                        turn.repairs.push("native_text_fallback".to_string());
                        return Ok(turn);
                    }
                }
            }
            let (clean, stripped) = strip_think_blocks(&response.text);
            let answer = clean.trim();
            if answer.is_empty() {
                return Err(model_output("the reply is empty"));
            }
            Ok(ParsedTurn {
                action: ModelAction::Final(answer.to_string()),
                thoughts: String::new(),
                repairs: if stripped {
                    vec!["think_strip".to_string()]
                } else {
                    Vec::new()
                },
            })
        }
        ToolCallingMode::ConstrainedDecoding | ToolCallingMode::JsonRepair => {
            parse_json_turn(&response.text)
        }
        ToolCallingMode::ReAct => parse_react(&response.text),
        ToolCallingMode::Guided => match parse_guided(&response.text, &sorted_tools(tools))? {
            GuidedTurn::Call { call, repairs } => Ok(ParsedTurn {
                action: ModelAction::ToolCalls(vec![call]),
                thoughts: String::new(),
                repairs,
            }),
            GuidedTurn::Final { answer, repairs } => Ok(ParsedTurn {
                action: ModelAction::Final(answer),
                thoughts: String::new(),
                repairs,
            }),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mock::mock_profile;
    use lattice_harness_api::ids::ModelId;
    use lattice_harness_api::model::{ModelTier, StopReason, TokenUsage};

    fn response(text: &str) -> GenerationResponse {
        GenerationResponse {
            model: ModelId::new("m"),
            text: text.to_string(),
            tool_calls: Vec::new(),
            stop_reason: StopReason::EndTurn,
            usage: TokenUsage::default(),
            latency_ms: 1,
        }
    }

    fn tools() -> Vec<ToolSpec> {
        vec![
            ToolSpec {
                name: "write_file".into(),
                description: "Write a file".into(),
                parameters: json!({"type": "object"}),
            },
            ToolSpec {
                name: "read_file".into(),
                description: "Read a file".into(),
                parameters: json!({"type": "object"}),
            },
        ]
    }

    #[test]
    fn the_mode_follows_the_profile_not_the_name() {
        let mut profile = mock_profile("anything", ModelTier::Slm);
        assert_eq!(select_mode(&profile), ToolCallingMode::NativeTools);
        profile.native_tool_calling = false;
        profile.grammars = vec![GrammarKind::Gbnf];
        assert_eq!(select_mode(&profile), ToolCallingMode::ConstrainedDecoding);
        profile.grammars.clear();
        profile.measured_json_reliability = 0.9;
        assert_eq!(select_mode(&profile), ToolCallingMode::JsonRepair);
        profile.measured_json_reliability = 0.2;
        assert_eq!(select_mode(&profile), ToolCallingMode::ReAct);
    }

    #[test]
    fn the_cascade_skips_unsupported_modes() {
        let mut profile = mock_profile("m", ModelTier::Slm);
        profile.grammars.clear();
        assert_eq!(
            next_mode(&profile, ToolCallingMode::NativeTools),
            Some(ToolCallingMode::JsonRepair)
        );
        assert_eq!(
            next_mode(&profile, ToolCallingMode::JsonRepair),
            Some(ToolCallingMode::ReAct)
        );
        assert_eq!(
            next_mode(&profile, ToolCallingMode::ReAct),
            Some(ToolCallingMode::Guided)
        );
        assert_eq!(next_mode(&profile, ToolCallingMode::Guided), None);
    }

    #[test]
    fn preparation_sets_only_what_the_mode_needs() {
        let mut profile = mock_profile("m", ModelTier::Slm);
        let base = GenerationRequest::new(ModelId::new("m"), Vec::new());
        let native = prepare(
            ToolCallingMode::NativeTools,
            &profile,
            base.clone(),
            &tools(),
        );
        assert_eq!(native.tools[0].name, "read_file");
        assert_eq!(native.constraint, Constraint::None);
        profile.grammars = vec![GrammarKind::Gbnf];
        let constrained = prepare(
            ToolCallingMode::ConstrainedDecoding,
            &profile,
            base.clone(),
            &tools(),
        );
        match constrained.constraint {
            Constraint::Gbnf { grammar } => {
                assert!(grammar.contains("name ::= \"\\\"read_file\\\"\" | \"\\\"write_file\\\"\""));
            }
            other => panic!("unexpected constraint {other:?}"),
        }
        let react = prepare(ToolCallingMode::ReAct, &profile, base, &tools());
        assert_eq!(react.sampling.stop, vec![REACT_STOP.to_string()]);
        assert!(react.tools.is_empty());
    }

    #[test]
    fn json_turns_parse_calls_aliases_and_finals() {
        let turn = parse(
            ToolCallingMode::JsonRepair,
            &response("{\"thoughts\": \"look\", \"calls\": [{\"name\": \"read_file\", \"arguments\": {\"path\": \"a\"}}], \"final\": \"\"}"),
            &tools(),
        )
        .expect("calls");
        match turn.action {
            ModelAction::ToolCalls(calls) => {
                assert_eq!(calls[0].name, "read_file");
                assert_eq!(calls[0].arguments, json!({"path": "a"}));
            }
            other => panic!("unexpected action {other:?}"),
        }
        let alias =
            parse_json_turn("{\"tool\": \"read_file\", \"args\": \"{\\\"path\\\": \\\"b\\\"}\"}")
                .expect("alias");
        assert_eq!(alias.repairs, vec!["alias_shape"]);
        let done = parse_json_turn("{\"thoughts\": \"\", \"calls\": [], \"final\": \"42\"}")
            .expect("final");
        assert_eq!(done.action, ModelAction::Final("42".into()));
        assert!(parse_json_turn("{\"thoughts\": \"hm\", \"calls\": [], \"final\": \"\"}").is_err());
    }

    #[test]
    fn react_turns_parse_actions_and_finals() {
        let turn = parse_react(
            "Thought: need the file\nAction: read_file\nAction Input: {\"path\": \"a\"}",
        )
        .expect("action");
        assert_eq!(turn.thoughts, "Thought: need the file");
        match turn.action {
            ModelAction::ToolCalls(calls) => assert_eq!(calls[0].arguments, json!({"path": "a"})),
            other => panic!("unexpected action {other:?}"),
        }
        let done = parse_react("Thought: done\nFinal Answer: it works").expect("final");
        assert_eq!(done.action, ModelAction::Final("it works".into()));
        let raw = parse_react("Action: search\nAction Input: rust traits").expect("raw");
        assert_eq!(raw.repairs, vec!["react_raw_input"]);
    }

    #[test]
    fn native_mode_recovers_a_textual_call_and_names_the_repair() {
        let turn = parse(
            ToolCallingMode::NativeTools,
            &response("{\"calls\": [{\"name\": \"read_file\", \"arguments\": {}}]}"),
            &tools(),
        )
        .expect("fallback");
        assert_eq!(turn.repairs, vec!["native_text_fallback"]);
        assert!(parse(ToolCallingMode::NativeTools, &response("   "), &tools()).is_err());
    }

    #[test]
    fn react_chatter_without_a_label_is_a_format_error_not_a_final_answer() {
        let error = parse_react("Sure! The owner is probably Kim.").expect_err("unlabelled");
        assert!(error.to_string().contains("Final Answer"), "{error}");
        assert!(parse(
            ToolCallingMode::ReAct,
            &response("I will look at the file now."),
            &tools()
        )
        .is_err());
    }

    #[test]
    fn guided_turns_use_the_sorted_menu_numbers() {
        let protocol = protocol_text(ToolCallingMode::Guided, &tools());
        assert!(protocol.contains("1. read_file"), "{protocol}");
        assert!(protocol.contains("2. write_file"), "{protocol}");
        let turn = parse(ToolCallingMode::Guided, &response("1"), &tools()).expect("read");
        match turn.action {
            ModelAction::ToolCalls(calls) => assert_eq!(calls[0].name, "read_file"),
            other => panic!("unexpected action {other:?}"),
        }
        let done = parse(
            ToolCallingMode::Guided,
            &response("0\nanswer: 미정"),
            &tools(),
        )
        .expect("final");
        assert_eq!(done.action, ModelAction::Final("미정".into()));
    }

    #[test]
    fn measured_choice_reliability_selects_guided_only_when_json_is_weak() {
        use lattice_harness_api::measurement::{MeasurementKey, Observation};
        let mut profile = mock_profile("m", ModelTier::Slm);
        profile.native_tool_calling = false;
        profile.grammars.clear();
        profile.measured_json_reliability = 0.2;
        let key = MeasurementKey {
            artifact: "sha256:x".into(),
            backend: "mock".into(),
            template: "t".into(),
            context_tokens: 4096,
            probe_version: "1".into(),
        };
        assert_eq!(
            select_mode_measured(&profile, None, 0),
            ToolCallingMode::ReAct
        );
        let mut measurement = CapabilityMeasurement::new(key);
        assert_eq!(
            select_mode_measured(&profile, Some(&measurement), 0),
            ToolCallingMode::ReAct
        );
        measurement.record(CapabilitySignal::ActionJson, Observation::new(3, 0, 1, 0));
        measurement.record(
            CapabilitySignal::NumberedChoice,
            Observation::new(3, 3, 0, 0),
        );
        assert_eq!(
            select_mode_measured(&profile, Some(&measurement), 0),
            ToolCallingMode::Guided
        );
        measurement.record(CapabilitySignal::ActionJson, Observation::new(3, 3, 0, 0));
        assert_eq!(
            select_mode_measured(&profile, Some(&measurement), 0),
            ToolCallingMode::JsonRepair
        );
        profile.native_tool_calling = true;
        assert_eq!(
            select_mode_measured(&profile, Some(&measurement), 0),
            ToolCallingMode::NativeTools
        );
    }
}

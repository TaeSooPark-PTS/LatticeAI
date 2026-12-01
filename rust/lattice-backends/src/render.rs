use lattice_harness_api::model::{ChatMessage, ContentPart, ModelCapabilityProfile, Role};

pub fn action_text(name: &str, arguments: &serde_json::Value) -> String {
    format!("Action: {name}\nAction Input: {arguments}")
}

pub fn observation_text(content: &str, is_error: bool) -> String {
    if is_error {
        format!("Observation: [error] {content}")
    } else {
        format!("Observation: {content}")
    }
}

pub fn textualize_tools(messages: &[ChatMessage]) -> Vec<ChatMessage> {
    messages
        .iter()
        .map(|message| {
            let parts = message
                .parts
                .iter()
                .map(|part| match part {
                    ContentPart::ToolCall { call } => ContentPart::Text {
                        text: action_text(&call.name, &call.arguments),
                    },
                    ContentPart::ToolResult {
                        content, is_error, ..
                    } => ContentPart::Text {
                        text: observation_text(content, *is_error),
                    },
                    other => other.clone(),
                })
                .collect();
            let role = if message.role == Role::Tool {
                Role::User
            } else {
                message.role
            };
            ChatMessage {
                role,
                parts,
                cache_breakpoint: message.cache_breakpoint,
                name: if role == message.role {
                    message.name.clone()
                } else {
                    None
                },
            }
        })
        .collect()
}

pub fn coalesce(messages: Vec<ChatMessage>) -> Vec<ChatMessage> {
    let mut out: Vec<ChatMessage> = Vec::with_capacity(messages.len());
    for message in messages {
        if message.parts.is_empty() {
            continue;
        }
        match out.last_mut() {
            Some(last) if last.role == message.role => {
                last.parts.extend(message.parts);
                last.cache_breakpoint = last.cache_breakpoint || message.cache_breakpoint;
                if last.name != message.name {
                    last.name = None;
                }
            }
            _ => out.push(message),
        }
    }
    out
}

pub fn prepare_messages(
    profile: &ModelCapabilityProfile,
    messages: &[ChatMessage],
) -> Vec<ChatMessage> {
    if profile.tool_role {
        coalesce(messages.to_vec())
    } else {
        coalesce(textualize_tools(messages))
    }
}

pub fn text_of(message: &ChatMessage) -> String {
    let mut out = String::new();
    for part in &message.parts {
        let piece = match part {
            ContentPart::Text { text } => text.clone(),
            ContentPart::ToolCall { call } => action_text(&call.name, &call.arguments),
            ContentPart::ToolResult {
                content, is_error, ..
            } => observation_text(content, *is_error),
            ContentPart::Image { .. } => continue,
        };
        if !out.is_empty() {
            out.push_str("\n\n");
        }
        out.push_str(&piece);
    }
    out
}

pub fn with_prefill(mut messages: Vec<ChatMessage>, prefill: &str) -> Vec<ChatMessage> {
    if !prefill.is_empty() {
        messages.push(ChatMessage::text(Role::Assistant, prefill));
        messages = coalesce(messages);
    }
    messages
}

pub fn role_name(role: Role) -> &'static str {
    match role {
        Role::System => "system",
        Role::User => "user",
        Role::Assistant => "assistant",
        Role::Tool => "tool",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lattice_harness_api::ids::ToolCallId;
    use lattice_harness_api::model::ToolCall;
    use serde_json::json;

    fn call_message() -> ChatMessage {
        ChatMessage {
            role: Role::Assistant,
            parts: vec![ContentPart::ToolCall {
                call: ToolCall {
                    id: ToolCallId::new("c1"),
                    name: "read_file".to_string(),
                    arguments: json!({"path": "a.md"}),
                },
            }],
            cache_breakpoint: false,
            name: None,
        }
    }

    #[test]
    fn adjacent_same_role_messages_merge_and_keep_breakpoints() {
        let mut first = ChatMessage::text(Role::System, "one");
        first.cache_breakpoint = true;
        let merged = coalesce(vec![
            first,
            ChatMessage::text(Role::System, "two"),
            ChatMessage::text(Role::User, "three"),
            ChatMessage::text(Role::User, "four"),
        ]);
        assert_eq!(merged.len(), 2);
        assert!(merged[0].cache_breakpoint);
        assert_eq!(text_of(&merged[0]), "one\n\ntwo");
        assert_eq!(merged[1].parts.len(), 2);
    }

    #[test]
    fn tool_parts_become_action_and_observation_text_without_a_tool_role() {
        let messages = vec![
            ChatMessage::text(Role::User, "go"),
            call_message(),
            ChatMessage::tool_result(ToolCallId::new("c1"), "hello", false),
            ChatMessage::text(Role::User, "continue"),
        ];
        let textual = coalesce(textualize_tools(&messages));
        assert_eq!(textual.len(), 3);
        assert_eq!(textual[1].role, Role::Assistant);
        assert!(text_of(&textual[1]).starts_with("Action: read_file\nAction Input: {"));
        assert_eq!(textual[2].role, Role::User);
        assert_eq!(text_of(&textual[2]), "Observation: hello\n\ncontinue");
    }

    #[test]
    fn prefill_appends_or_extends_an_assistant_turn() {
        let messages = with_prefill(vec![ChatMessage::text(Role::User, "q")], "{");
        assert_eq!(messages.last().map(|m| m.role), Some(Role::Assistant));
        assert_eq!(with_prefill(messages.clone(), "").len(), messages.len());
    }
}
